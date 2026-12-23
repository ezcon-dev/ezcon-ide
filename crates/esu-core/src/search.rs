//! Tìm trong toàn dự án, song song, có trần kết quả.
use anyhow::Result;
use regex::RegexBuilder;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const MAX_FILE: u64 = 4 << 20;
pub const MAX_HITS: usize = 5000;

#[derive(Clone, Debug, Default)]
pub struct Query {
    pub text: String,
    pub regex: bool,
    pub case: bool,
    pub word: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// Đếm từ 0.
    pub line: u32,
    /// Vị trí byte của kết quả trong file.
    pub offset: usize,
    pub text: String,
    /// Đoạn khớp trong `text`.
    pub range: std::ops::Range<usize>,
}

#[derive(Debug, Default)]
pub struct Results {
    pub files: Vec<(PathBuf, Vec<Hit>)>,
    pub total: usize,
    pub truncated: bool,
}

pub fn pattern(q: &Query) -> Result<regex::Regex> {
    let mut p = if q.regex { q.text.clone() } else { regex::escape(&q.text) };
    if q.word {
        p = format!(r"\b(?:{p})\b");
    }
    Ok(RegexBuilder::new(&p).case_insensitive(!q.case).multi_line(true).size_limit(8 << 20).build()?)
}

fn hits(text: &str, re: &regex::Regex, left: usize) -> Vec<Hit> {
    let mut out = vec![];
    let (mut line, mut seen) = (0u32, 0usize);
    for m in re.find_iter(text).filter(|m| !m.is_empty()).take(left) {
        line += text[seen..m.start()].matches('\n').count() as u32;
        seen = m.start();
        let start = text[..m.start()].rfind('\n').map_or(0, |i| i + 1);
        let end = text[m.start()..].find('\n').map_or(text.len(), |i| m.start() + i);
        // Dòng dài (file nén) chỉ lấy đoạn quanh kết quả.
        let from = text.floor_char_boundary(start.max(m.start().saturating_sub(80)));
        let to = text.floor_char_boundary(end.min(from + 300)).max(from);
        let r = m.start() - from..m.end().min(to).max(m.start()) - from;
        out.push(Hit { line, offset: m.start(), text: text[from..to].into(), range: r });
    }
    out
}

pub fn run(root: &Path, q: &Query, cancel: &AtomicBool) -> Result<Results> {
    if q.text.is_empty() {
        return Ok(Results::default());
    }
    let re = pattern(q)?;
    let files = crate::files::walk(root, 200_000);
    let (next, total) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let found = Mutex::new(vec![]);
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                while let Some(rel) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let used = total.load(Ordering::Relaxed);
                    if cancel.load(Ordering::Relaxed) || used >= MAX_HITS {
                        return;
                    }
                    let path = root.join(rel);
                    if path.metadata().is_ok_and(|m| m.len() > MAX_FILE) {
                        continue;
                    }
                    let Ok(text) = std::fs::read_to_string(&path) else { continue };
                    let h = hits(&text, &re, MAX_HITS - used);
                    if !h.is_empty() {
                        total.fetch_add(h.len(), Ordering::Relaxed);
                        found.lock().unwrap().push((rel.clone(), h));
                    }
                }
            });
        }
    });
    let mut files = found.into_inner().unwrap();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let total = files.iter().map(|f| f.1.len()).sum();
    Ok(Results { files, total, truncated: total >= MAX_HITS })
}

/// Xếp hạng cho Quick Open và Command Palette. `None` là không khớp.
pub fn fuzzy(query: &str, text: &str) -> Option<i32> {
    let name = text.rfind('/').map_or(0, |i| i + 1);
    let mut score = -(text.len() as i32) / 8;
    let mut chars = text.char_indices().peekable();
    let mut last: Option<usize> = None;
    let mut prev = '/';
    for q in query.chars().filter(|c| !c.is_whitespace()).flat_map(char::to_lowercase) {
        loop {
            let (i, c) = chars.next()?;
            let start = matches!(prev, '/' | '_' | '-' | '.' | ' ') || (prev.is_lowercase() && c.is_uppercase());
            prev = c;
            if c.to_lowercase().next() == Some(q) {
                score += 1 + if start { 8 } else { 0 } + if i >= name { 4 } else { 0 };
                if last.is_some_and(|l| l + 1 == i) {
                    score += 6;
                }
                last = Some(i + c.len_utf8() - 1);
                break;
            }
        }
    }
    // Trùng nguyên tên file luôn đứng đầu.
    if text[name..].to_lowercase().starts_with(&query.to_lowercase()) {
        score += 40;
    }
    Some(score)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_with_options() {
        let d = std::env::temp_dir().join(format!("esu-search-{}", std::process::id()));
        std::fs::create_dir_all(d.join("node_modules")).unwrap();
        std::fs::write(d.join("a.txt"), "một\nFoo food\n đường foo\n").unwrap();
        std::fs::write(d.join("node_modules/b.txt"), "foo").unwrap();
        let go = |q: Query| run(&d, &q, &AtomicBool::new(false)).unwrap();
        let q = |t: &str| Query { text: t.into(), ..Default::default() };
        let r = go(q("foo"));
        assert_eq!((r.files.len(), r.total), (1, 3));
        let last = &r.files[0].1[2];
        assert_eq!((last.line, &last.text[last.range.clone()]), (2, "foo"));
        assert_eq!(go(Query { case: true, ..q("foo") }).total, 2);
        assert_eq!(go(Query { word: true, ..q("foo") }).total, 2);
        assert_eq!(go(Query { regex: true, ..q("^F.o") }).total, 1);
        assert!(run(&d, &Query { regex: true, ..q("(") }, &AtomicBool::new(false)).is_err());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn long_lines_are_cut_safely() {
        let t = format!("{}kim{}", "ư".repeat(500), "ơ".repeat(500));
        let h = &hits(&t, &pattern(&Query { text: "kim".into(), ..Default::default() }).unwrap(), 9)[0];
        assert!(h.text.len() <= 300);
        assert_eq!(&h.text[h.range.clone()], "kim");
    }

    #[test]
    fn ranks_file_names_first() {
        let s = |t| fuzzy("main", t).unwrap();
        assert!(s("src/main.rs") > s("maintain/other/file.rs"));
        assert!(fuzzy("esapp", "crates/esu-app/src").is_some());
        assert_eq!(fuzzy("xyz", "src/main.rs"), None);
    }
}
