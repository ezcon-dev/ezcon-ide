//! Tiến độ dự án: nhịp commit và việc còn ghi chú trong mã nguồn.
use crate::git;
use crate::search::{self, Query};
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub author: String,
    /// Giây Unix.
    pub time: i64,
    pub subject: String,
}

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub commits: Vec<Commit>,
    /// Số commit mỗi ngày trong 14 ngày, cũ trước.
    pub daily: [u32; 14],
    pub todos: Vec<(PathBuf, u32, String)>,
}

pub fn log(root: &Path, limit: usize) -> Result<Vec<Commit>> {
    let out = crate::os::command("git").arg("--no-optional-locks").arg("-C").arg(root)
        .args(["log", "-z", "--format=%h%x1f%an%x1f%at%x1f%s", &format!("-{limit}")]).output()?;
    // Repo chưa có commit nào không phải là lỗi.
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text.split('\0').filter_map(|l| {
        let mut p = l.trim_start().split('\x1f');
        Some(Commit { hash: p.next()?.into(), author: p.next()?.into(), time: p.next()?.parse().ok()?, subject: p.next()?.into() })
    }).collect())
}

pub fn collect(root: &Path, now: i64) -> Result<Progress> {
    let mut commits = vec![];
    for d in git::find(root) {
        commits.extend(log(&root.join(d), 500)?);
    }
    commits.sort_by_key(|c| std::cmp::Reverse(c.time));
    let mut p = Progress { commits, ..Default::default() };
    for c in &p.commits {
        let ago = (now - c.time) / 86400;
        if (0..14).contains(&ago) {
            p.daily[13 - ago as usize] += 1;
        }
    }
    p.commits.truncate(30);
    let q = Query { text: r"\b(TODO|FIXME|HACK)\b[:( ].*".into(), regex: true, case: true, word: false };
    let r = search::run(root, &q, &AtomicBool::new(false))?;
    p.todos = r.files.into_iter().flat_map(|(f, h)| h.into_iter().map(move |h| (f.clone(), h.line, h.text.trim().to_string()))).take(500).collect();
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn counts_commits_and_todos() {
        let d = std::env::temp_dir().join(format!("esu-progress-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let git = |a: &[&str]| assert!(Command::new("git").arg("-C").arg(&d).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(a).output().unwrap().status.success());
        git(&["init", "-q"]);
        assert!(collect(&d, 0).unwrap().commits.is_empty());
        std::fs::write(d.join("a.rs"), "// TODO: xong việc này\nlet todo = 1;\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "một"]);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
        let p = collect(&d, now).unwrap();
        assert_eq!((p.commits[0].subject.as_str(), p.daily[13], p.todos.len()), ("một", 1, 1));
        std::fs::remove_dir_all(d).unwrap();
    }
}
