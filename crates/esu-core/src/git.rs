//! Git qua chương trình `git` của máy. Mọi lệnh đọc đều chạy với
//! `--no-optional-locks` để không tranh khoá với terminal của người dùng.
use anyhow::{Context, Result, bail};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    pub files: Vec<Change>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: PathBuf,
    /// Trạng thái trong index và trong thư mục làm việc: `.`, `M`, `A`, `D`, `R`, `?`, `U`.
    pub index: char,
    pub work: char,
}

impl Change {
    pub fn staged(&self) -> bool {
        !matches!(self.index, '.' | '?' | 'U')
    }
    pub fn unstaged(&self) -> bool {
        self.work != '.'
    }
}

fn git(root: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("--no-optional-locks").args(["-c", "core.quotepath=off"]).arg("-C").arg(root);
    c.env("GIT_TERMINAL_PROMPT", "0").env("LC_ALL", "C").stdin(Stdio::null());
    c
}

fn run(cmd: &mut Command) -> Result<Vec<u8>> {
    let out = cmd.output().context("Không chạy được git")?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(out.stdout)
}

pub fn status(root: &Path) -> Result<Status> {
    let out = run(git(root).args(["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=normal"]))?;
    Ok(parse_status(&String::from_utf8_lossy(&out)))
}

fn parse_status(text: &str) -> Status {
    let mut s = Status::default();
    let mut it = text.split('\0');
    while let Some(line) = it.next() {
        let mut xy = |line: &str, fields: usize| {
            let mut c = line[2..].chars();
            let (index, work) = (c.next().unwrap_or('.'), c.next().unwrap_or('.'));
            if let Some(p) = line.splitn(fields, ' ').last() {
                s.files.push(Change { path: p.into(), index, work });
            }
        };
        match line.as_bytes().first() {
            Some(b'1') => xy(line, 9),
            Some(b'2') => {
                xy(line, 10);
                it.next(); // tên cũ của file đổi tên
            }
            Some(b'u') => {
                if let Some(p) = line.splitn(11, ' ').last() {
                    s.files.push(Change { path: p.into(), index: 'U', work: 'U' });
                }
            }
            Some(b'?') => s.files.push(Change { path: line[2..].into(), index: '?', work: '?' }),
            Some(b'#') => {
                if let Some(b) = line.strip_prefix("# branch.head ") {
                    s.branch = b.into();
                } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
                    let mut n = ab.split(' ').map(|v| v[1..].parse().unwrap_or(0));
                    s.ahead = n.next().unwrap_or(0);
                    s.behind = n.next().unwrap_or(0);
                }
            }
            _ => {}
        }
    }
    s
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub header: String,
    /// Mỗi dòng còn nguyên ký tự đầu: ` `, `+`, `-` hoặc `\`.
    pub lines: Vec<String>,
    /// Phần đầu của file diff, cần để áp riêng đoạn này.
    file_header: String,
}

impl Hunk {
    fn patch(&self) -> String {
        format!("{}{}\n{}\n", self.file_header, self.header, self.lines.join("\n"))
    }
}

/// Các đoạn thay đổi của một file. `staged`: so index với HEAD, ngược lại so
/// thư mục làm việc với index.
pub fn diff(root: &Path, path: &Path, staged: bool) -> Result<Vec<Hunk>> {
    let mut c = git(root);
    c.args(["diff", "--no-color", "--no-ext-diff", "--no-textconv", "-U3"]);
    if staged {
        c.arg("--cached");
    }
    let out = run(c.arg("--").arg(path))?;
    Ok(parse_diff(&String::from_utf8_lossy(&out)))
}

fn parse_diff(text: &str) -> Vec<Hunk> {
    let mut head = String::new();
    let mut out: Vec<Hunk> = vec![];
    for line in text.lines() {
        if line.starts_with("@@") {
            out.push(Hunk { header: line.into(), lines: vec![], file_header: head.clone() });
        } else if let Some(h) = out.last_mut() {
            h.lines.push(line.into());
        } else {
            head.push_str(line);
            head.push('\n');
        }
    }
    out
}

fn apply(root: &Path, hunk: &Hunk, args: &[&str]) -> Result<()> {
    let mut child = git(root)
        .arg("apply")
        .args(args)
        .args(["--whitespace=nowarn", "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    child.stdin.take().context("stdin")?.write_all(hunk.patch().as_bytes())?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(())
}

pub fn stage_hunk(root: &Path, h: &Hunk) -> Result<()> {
    apply(root, h, &["--cached"])
}
pub fn unstage_hunk(root: &Path, h: &Hunk) -> Result<()> {
    apply(root, h, &["--cached", "--reverse"])
}
/// Bỏ đoạn này khỏi thư mục làm việc. Mất thay đổi: giao diện phải hỏi trước.
pub fn discard_hunk(root: &Path, h: &Hunk) -> Result<()> {
    apply(root, h, &["--reverse"])
}

pub fn stage(root: &Path, path: &Path) -> Result<()> {
    run(git(root).args(["add", "-A", "--"]).arg(path)).map(drop)
}

pub fn unstage(root: &Path, path: &Path) -> Result<()> {
    let has_head = git(root).args(["rev-parse", "-q", "--verify", "HEAD"]).output()?.status.success();
    let mut c = git(root);
    if has_head {
        c.args(["reset", "-q", "HEAD", "--"]);
    } else {
        c.args(["rm", "-q", "--cached", "--"]);
    }
    run(c.arg(path)).map(drop)
}

/// Nhánh cục bộ, mới dùng trước.
pub fn branches(root: &Path) -> Result<Vec<String>> {
    let out = run(git(root).args(["branch", "--format=%(refname:short)", "--sort=-committerdate"]))?;
    Ok(String::from_utf8_lossy(&out).lines().map(str::to_string).collect())
}

/// Git tự từ chối nếu việc chuyển làm mất thay đổi chưa commit.
pub fn switch(root: &Path, branch: &str) -> Result<()> {
    run(git(root).args(["switch", "--no-guess", "--", branch])).map(drop)
}

pub fn commit(root: &Path, message: &str) -> Result<()> {
    if message.trim().is_empty() {
        bail!("Chưa có nội dung commit");
    }
    run(git(root).args(["commit", "-q", "-m", message])).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> PathBuf {
        let d = crate::files::test_dir("git");
        for a in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
            &["config", "commit.gpgsign", "false"],
        ] {
            run(git(&d).args(a)).unwrap();
        }
        d
    }

    #[test]
    fn stage_one_hunk_then_commit() {
        let d = repo();
        let base: Vec<String> = (1..=30).map(|n| format!("dòng {n}")).collect();
        let f = d.join("tệp có dấu.txt");
        std::fs::write(&f, base.join("\n") + "\n").unwrap();
        let rel = Path::new("tệp có dấu.txt");
        assert_eq!(status(&d).unwrap().files[0], Change { path: rel.into(), index: '?', work: '?' });
        stage(&d, rel).unwrap();
        unstage(&d, rel).unwrap();
        assert_eq!(status(&d).unwrap().files[0].index, '?');
        stage(&d, rel).unwrap();
        commit(&d, "đầu").unwrap();

        let mut new = base.clone();
        new[1] = "sửa A".into();
        new[27] = "sửa B".into();
        std::fs::write(&f, new.join("\n") + "\n").unwrap();
        let hunks = diff(&d, rel, false).unwrap();
        assert_eq!(hunks.len(), 2);
        stage_hunk(&d, &hunks[1]).unwrap();
        let s = status(&d).unwrap();
        assert_eq!((s.branch.as_str(), s.files[0].index, s.files[0].work), ("main", 'M', 'M'));
        let staged = diff(&d, rel, true).unwrap();
        assert!(staged[0].lines.contains(&"+sửa B".to_string()));
        discard_hunk(&d, &diff(&d, rel, false).unwrap()[0]).unwrap();
        assert!(std::fs::read_to_string(&f).unwrap().contains("dòng 2\n"));
        commit(&d, "chỉ B").unwrap();
        assert_eq!(status(&d).unwrap().files, []);
        assert!(commit(&d, " ").is_err());
    }

    #[test]
    fn last_line_without_newline() {
        let d = repo();
        std::fs::write(d.join("a"), "1").unwrap();
        stage(&d, Path::new("a")).unwrap();
        commit(&d, "x").unwrap();
        std::fs::write(d.join("a"), "2").unwrap();
        let h = diff(&d, Path::new("a"), false).unwrap();
        stage_hunk(&d, &h[0]).unwrap();
        assert!(!status(&d).unwrap().files[0].unstaged());
    }

    #[test]
    fn rename_and_ahead() {
        let s = parse_status("# branch.head x\0# branch.ab +3 -1\x002 R. N... 100644 100644 100644 a b R100 mới tên\0cũ\0? z\0");
        assert_eq!((s.ahead, s.behind, s.files.len()), (3, 1, 2));
        assert_eq!(s.files[0].path, Path::new("mới tên"));
    }
}
