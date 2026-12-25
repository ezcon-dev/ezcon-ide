//! Những gì dự án đã có để gợi ý prompt cho đúng: câu từng gửi, ghi chú của dự án, tên file, commit.
//! Câu của từng người nằm ở `.esu/local/`, git không thấy; `.esu/context.md` là phần cả nhóm dùng chung.
use crate::account::Profile;
use crate::{files, git, mcp, sessions};
use anyhow::{Result, bail};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SHARED: &str = ".esu/context.md";
const LOG_MAX: u64 = 512 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Câu đã gửi cho Claude.
    Sent,
    /// Gợi ý người dùng bấm bỏ.
    Skipped,
}

struct Note {
    text: String,
    words: HashSet<String>,
}

impl Note {
    fn new(text: &str, max: usize) -> Self {
        let text: String = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect();
        Self { words: words(&text), text }
    }
}

#[derive(Default)]
pub struct Recall {
    /// Mới nhất trước.
    sent: Vec<Note>,
    skipped: Vec<String>,
    docs: Vec<Note>,
    commits: Vec<Note>,
    files: Vec<Note>,
    shared: String,
    seen: HashMap<String, usize>,
}

/// Phần liên quan tới một câu đang gõ.
#[derive(Debug, Default, PartialEq)]
pub struct Found {
    pub shared: String,
    pub sent: Vec<String>,
    pub docs: Vec<String>,
    pub commits: Vec<String>,
    pub files: Vec<String>,
    pub skipped: Vec<String>,
}

impl Found {
    pub fn is_empty(&self) -> bool {
        self.shared.is_empty() && self.sent.is_empty() && self.docs.is_empty()
    }
}

/// Chữ thường, bỏ dấu tiếng Việt, để "sua loi" khớp với "sửa lỗi".
fn fold(c: char) -> char {
    match c.to_lowercase().next().unwrap_or(c) {
        'à'..='ã' | 'ă' | '\u{1ea0}'..='\u{1eb7}' => 'a',
        'è'..='ê' | '\u{1eb8}'..='\u{1ec7}' => 'e',
        'ì' | 'í' | 'ĩ' | '\u{1ec8}'..='\u{1ecb}' => 'i',
        'ò'..='õ' | 'ơ' | '\u{1ecc}'..='\u{1ee3}' => 'o',
        'ù' | 'ú' | 'ũ' | 'ư' | '\u{1ee4}'..='\u{1ef1}' => 'u',
        'ý' | '\u{1ef2}'..='\u{1ef9}' => 'y',
        'đ' => 'd',
        c => c,
    }
}

fn words(s: &str) -> HashSet<String> {
    let s: String = s.chars().map(fold).collect();
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().nth(1).is_some()).map(Into::into).collect()
}

/// Có vẻ chứa khoá hay mật khẩu: không lưu, không gửi lại.
pub fn risky(s: &str) -> bool {
    let low: String = s.chars().map(fold).collect();
    let named = ["password", "passwd", "mat khau", "api key", "apikey", "secret", "token"].iter().any(|k| {
        low.match_indices(k).any(|(i, _)| low[i + k.len()..].trim_start().starts_with([':', '=']) || low[i + k.len()..].trim_start().starts_with("la "))
    });
    named || low.contains("-----begin") || s.split(|c: char| c.is_whitespace() || "=:\"'`,;()<>".contains(c)).any(|w| {
        ["sk-", "ghp_", "gho_", "github_pat_", "xox", "AKIA", "AIza", "eyJ"].iter().any(|p| w.starts_with(p) && w.len() > 12)
            || w.len() >= 24 && w.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_+".contains(&b)) && w.bytes().any(|b| b.is_ascii_digit()) && w.bytes().filter(u8::is_ascii_alphabetic).count() > 4
    })
}

/// Đường dẫn một file riêng của máy này trong `.esu/local/`, tạo thư mục nếu chưa có.
pub(crate) fn local(root: &Path, name: &str) -> Result<PathBuf> {
    // Kho tải về có thể đặt sẵn liên kết trỏ ra ngoài dự án.
    let dir = root.join(".esu/local");
    let (file, ignore) = (dir.join(name), dir.join(".gitignore"));
    for p in [&root.join(".esu"), &dir, &file, &ignore] {
        if p.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
            bail!("{} là liên kết", p.display());
        }
    }
    std::fs::create_dir_all(&dir)?;
    // `*` che cả chính nó, nên git của dự án không thấy gì mới.
    if !ignore.exists() {
        std::fs::write(&ignore, "*\n")?;
    }
    Ok(file)
}

fn log(root: &Path) -> PathBuf {
    root.join(".esu/local/prompts.jsonl")
}

/// Ghi thêm một câu vào `.esu/local/`, tạo thư mục nếu chưa có.
pub fn record(root: &Path, kind: Kind, text: &str) -> Result<()> {
    if risky(text) {
        return Ok(());
    }
    let file = local(root, "prompts.jsonl")?;
    if file.metadata().is_ok_and(|m| m.len() > LOG_MAX) {
        let all = std::fs::read_to_string(&file)?;
        let lines: Vec<_> = all.lines().collect();
        files::save(&file, &(lines[lines.len() / 2..].join("\n") + "\n"), None)?;
    }
    let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let text: String = text.chars().take(2000).collect();
    let line = json!({"at": at, "kind": if kind == Kind::Sent { "sent" } else { "skipped" }, "text": text});
    writeln!(std::fs::OpenOptions::new().create(true).append(true).open(&file)?, "{line}")?;
    Ok(())
}

impl Recall {
    /// Đọc mọi nguồn có sẵn. Chạy ở luồng nền.
    pub fn load(p: &Profile, root: &Path) -> Self {
        let mut r = Self::default();
        let mut sent: Vec<(u64, String)> = sessions::asked(p, root, 30);
        for v in std::fs::read_to_string(log(root)).unwrap_or_default().lines().filter_map(|l| serde_json::from_str::<Value>(l).ok()) {
            let Some(text) = v["text"].as_str() else { continue };
            if v["kind"] == "skipped" { r.skipped.push(text.into()) } else { sent.push((v["at"].as_u64().unwrap_or(0), text.into())) }
        }
        r.skipped.reverse();
        sent.sort_by_key(|x| std::cmp::Reverse(x.0));
        let mut once = HashSet::new();
        r.sent = sent.into_iter().filter(|(_, t)| useful(t) && !risky(t)).map(|x| Note::new(&x.1, 240)).filter(|n| once.insert(n.text.clone())).take(600).collect();
        let read = |f: &str| std::fs::read_to_string(root.join(f)).unwrap_or_default();
        let shared = read(SHARED);
        r.shared = shared.trim().chars().take(900).collect();
        r.docs = [shared, read("CLAUDE.md"), read("AGENTS.md"), read("README.md")].iter().flat_map(|s| s.split("\n\n")).filter(|s| s.trim().len() > 20 && !risky(s)).map(|s| Note::new(s, 300)).take(300).collect();
        r.commits = git::subjects(root, 80).iter().map(|s| Note::new(s, 120)).collect();
        r.files = files::walk(root, 20_000).iter().filter(|f| !mcp::secret(f) && !f.starts_with(".esu")).map(|f| Note::new(&f.to_string_lossy(), 200)).collect();
        for n in r.sent.iter().chain(&r.docs).chain(&r.commits).chain(&r.files) {
            for w in &n.words { *r.seen.entry(w.clone()).or_default() += 1 }
        }
        r
    }

    pub fn add(&mut self, kind: Kind, text: &str) {
        match kind {
            _ if risky(text) => {}
            Kind::Skipped => self.skipped.insert(0, text.into()),
            Kind::Sent if useful(text) => {
                let n = Note::new(text, 240);
                self.sent.retain(|x| x.text != n.text);
                for w in &n.words { *self.seen.entry(w.clone()).or_default() += 1 }
                self.sent.insert(0, n);
            }
            Kind::Sent => {}
        }
    }

    /// Gợi ý này đã từng bị bỏ.
    pub fn refused(&self, text: &str) -> bool {
        let w = words(text);
        self.skipped.iter().any(|s| words(s) == w)
    }

    pub fn find(&self, draft: &str) -> Found {
        let tail: Vec<_> = draft.split_whitespace().rev().take(40).collect();
        let ask = words(&tail.join(" "));
        let total = (self.sent.len() + self.docs.len() + self.commits.len() + self.files.len()) as f32;
        // Từ càng hiếm trong dự án càng nói đúng việc đang làm.
        let weight = |w: &String| self.seen.get(w).map_or(0., |n| (1. + total / *n as f32).ln());
        let pick = |from: &[Note], n: usize| {
            let len = from.len() as f32;
            let mut v: Vec<(f32, &Note)> = from.iter().enumerate().filter_map(|(i, x)| {
                let hit: Vec<_> = ask.iter().filter(|w| x.words.contains(*w)).collect();
                let rare = hit.iter().any(|w| self.seen.get(*w).is_some_and(|n| *n <= 3));
                let score = hit.iter().map(|w| weight(w)).sum::<f32>() / (2. + x.words.len() as f32).ln() * (1.3 - 0.3 * i as f32 / len);
                (hit.len() > 1 || rare).then_some((score, x))
            }).collect();
            v.sort_by(|a, b| b.0.total_cmp(&a.0));
            v.into_iter().take(n).map(|x| x.1.text.clone()).collect::<Vec<_>>()
        };
        let mut sent = pick(&self.sent, 4);
        // Không câu nào khớp thì vẫn cho thấy cách người này viết.
        for n in self.sent.iter().take(2) {
            if sent.len() < 2 && !sent.contains(&n.text) { sent.push(n.text.clone()) }
        }
        let docs = pick(&self.docs, 3).into_iter().filter(|d| !self.shared.contains(d.as_str())).collect();
        Found { shared: self.shared.clone(), sent, docs, commits: pick(&self.commits, 3), files: pick(&self.files, 6), skipped: self.skipped.iter().take(5).cloned().collect() }
    }
}

fn useful(t: &str) -> bool {
    !t.starts_with(['/', '[']) && t.split_whitespace().nth(2).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lab(name: &str) -> (PathBuf, Profile) {
        let d = files::test_dir(name);
        let p = Profile { name: "t".into(), config_dir: d.join("cfg") };
        let root = d.join("proj");
        std::fs::create_dir_all(&root).unwrap();
        (root, p)
    }

    #[test]
    fn finds_what_matches_without_accents() {
        let (root, p) = lab("recall");
        for t in ["Sửa lỗi nút Lưu khi file chưa có tên, rồi thêm test", "Bổ sung bản dịch tiếng Nhật cho trang cài đặt", "ok làm đi"] { record(&root, Kind::Sent, t).unwrap() }
        record(&root, Kind::Skipped, " và viết lại bằng Go").unwrap();
        std::fs::write(root.join("save_button.rs"), "").unwrap();
        std::fs::write(root.join(".env"), "").unwrap();
        std::fs::write(root.join("CLAUDE.md"), "# Quy ước\n\nMọi nút phải có nhãn cho trình đọc màn hình.\n\nBản dịch nằm ở en.json, thêm vào cuối.").unwrap();
        let r = Recall::load(&p, &root);
        let f = r.find("sua loi nut luu");
        assert!(f.sent[0].starts_with("Sửa lỗi nút Lưu"), "{f:?}");
        assert_eq!(f.skipped, [" và viết lại bằng Go"]);
        assert!(r.refused("và viết lại bằng Go.") && !r.refused("và thêm test"));
        assert!(r.find("thêm bản dịch").docs[0].contains("en.json"));
        assert_eq!(r.find("đổi save button").files, ["save_button.rs"]);
        assert!(r.files.iter().all(|f| !f.text.contains(".e")), "không đưa file bí mật hay .esu");
    }

    #[test]
    fn folds_every_vietnamese_letter() {
        let all = "àáảãạăằắẳẵặâầấẩẫậ èéẻẽẹêềếểễệ ìíỉĩị òóỏõọôồốổỗộơờớởỡợ ùúủũụưừứửữự ỳýỷỹỵ đ ĐỔI";
        assert_eq!(all.chars().map(fold).collect::<String>(), format!("{} {} iiiii {} {} yyyyy d doi", "a".repeat(17), "e".repeat(11), "o".repeat(17), "u".repeat(11)));
    }

    #[test]
    fn new_project_has_nothing() {
        let (root, p) = lab("recall-new");
        assert!(Recall::load(&p, &root).find("sửa lỗi gì đó").is_empty());
    }

    #[test]
    fn keeps_secrets_out() {
        let (root, _) = lab("recall-secret");
        for t in ["dùng khoá sk-ant-abc123def456", "mật khẩu là hunter2 nhé", "token=abc", "đăng nhập bằng a8F3kd92JfkeL20fkaLs93kd"] {
            assert!(risky(t), "{t}");
            record(&root, Kind::Sent, t).unwrap();
        }
        assert!(!root.join(".esu").exists());
        for t in ["đổi mật khẩu trong trang cài đặt", "sửa crates/esu-app/src/chat_view.rs", "sửa hàm reads_history_from_the_disk"] { assert!(!risky(t), "{t}") }
    }

    #[test]
    fn git_does_not_see_the_local_folder() {
        let (root, _) = lab("recall-git");
        git::run(git::git(&root).args(["init", "-q"])).unwrap();
        record(&root, Kind::Sent, "thêm test cho phần này").unwrap();
        assert!(git::status(&root).unwrap().files.is_empty());
        std::fs::write(root.join(SHARED), "x").unwrap();
        assert_eq!(git::status(&root).unwrap().files.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links() {
        let (root, _) = lab("recall-link");
        let out = root.with_file_name("out");
        std::fs::create_dir_all(&out).unwrap();
        std::os::unix::fs::symlink(&out, root.join(".esu")).unwrap();
        assert!(record(&root, Kind::Sent, "thêm test cho phần này").is_err());
        assert!(out.read_dir().unwrap().next().is_none());
    }
}
