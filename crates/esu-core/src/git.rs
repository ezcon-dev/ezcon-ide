//! Git qua chương trình `git` của máy. Mọi lệnh đọc đều chạy với
//! `--no-optional-locks` để không tranh khoá với terminal của người dùng.
use anyhow::{Context, Result, bail};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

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

pub(crate) fn git(root: &Path) -> Command {
    let mut c = crate::os::command("git");
    c.arg("--no-optional-locks").args(["-c", "core.quotepath=off"]).arg("-C").arg(root);
    c.env("GIT_TERMINAL_PROMPT", "0").env("LC_ALL", "C").stdin(Stdio::null());
    c
}

pub(crate) fn run(cmd: &mut Command) -> Result<Vec<u8>> {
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

/// Dòng đầu của các commit gần nhất; trống khi không phải kho git.
pub fn subjects(root: &Path, limit: usize) -> Vec<String> {
    let out = run(git(root).args(["log", "--no-merges", "--format=%s", "-n"]).arg(limit.to_string())).unwrap_or_default();
    String::from_utf8_lossy(&out).lines().map(Into::into).collect()
}

/// Thư mục gốc của kho chứa `root`; với worktree là kho chính. `None` khi không nằm trong kho nào.
pub fn main_root(root: &Path) -> Option<PathBuf> {
    let out = run(git(root).args(["rev-parse", "--path-format=absolute", "--git-common-dir", "--show-toplevel"])).ok()?;
    let text = String::from_utf8(out).ok()?;
    let (common, top) = text.trim_end().split_once('\n')?;
    // Submodule để `.git` ở kho cha, nên lấy thư mục làm việc của chính nó.
    let at = PathBuf::from(common.strip_suffix("/.git").unwrap_or(top));
    // Giữ cách viết của người dùng khi vẫn là một chỗ, vì tên thư mục của Claude tính theo từng chữ.
    let is = |p: &Path| matches!((p.canonicalize(), at.canonicalize()), (Ok(a), Ok(b)) if a == b);
    Some(if is(root) { root.into() } else { at })
}

/// Dấu vân tay của mọi kho trong dự án: khác lần trước là có người hoặc công cụ vừa sửa file, commit hay đổi nhánh.
/// `None` khi có kho không đọc được, để không báo nhầm.
pub fn print(root: &Path) -> Option<u64> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    for dir in find(root) {
        let at = root.join(&dir);
        let s = status(&at).ok()?;
        (dir, s.branch, s.ahead).hash(&mut h);
        for f in s.files {
            // File đã sửa từ trước mà sửa tiếp thì trạng thái git không đổi, chỉ giờ sửa đổi.
            let time = std::fs::metadata(at.join(&f.path)).and_then(|m| m.modified()).ok();
            (f.path, f.index, f.work, time).hash(&mut h);
        }
    }
    Some(h.finish())
}

/// Một kho trong dự án. `dir` tính từ thư mục dự án, trống là chính thư mục đó.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repo {
    pub dir: PathBuf,
    pub status: Status,
}

/// Tìm kho git ở thư mục dự án và tối đa ba cấp con. `.git` có thể là file: submodule và worktree.
/// Bỏ qua thư mục ẩn (công cụ hay để worktree tạm ở đó) và không tìm tiếp bên trong kho con.
pub fn find(root: &Path) -> Vec<PathBuf> {
    fn walk(root: &Path, rel: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let mut dirs: Vec<_> = std::fs::read_dir(root.join(rel)).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name()).filter(|n| n.to_str().is_none_or(|n| !n.starts_with('.') && !crate::files::HEAVY.contains(&n))).collect();
        dirs.sort();
        for d in dirs {
            let rel = rel.join(d);
            if out.len() >= 100 { return }
            if root.join(&rel).join(".git").exists() { out.push(rel) } else if depth > 1 { walk(root, &rel, depth - 1, out) }
        }
    }
    // Dự án cũng có thể là một thư mục nằm trong kho lớn hơn.
    let mut out: Vec<PathBuf> = root.ancestors().any(|a| a.join(".git").exists()).then(PathBuf::new).into_iter().collect();
    walk(root, Path::new(""), 3, &mut out);
    out
}

/// Trạng thái của mọi kho trong dự án, đọc bốn kho một lúc.
pub fn scan(root: &Path) -> Vec<Repo> {
    let dirs = find(root);
    std::thread::scope(|s| {
        let jobs: Vec<_> = (0..4.min(dirs.len())).map(|k| {
            let dirs = &dirs;
            s.spawn(move || dirs.iter().enumerate().skip(k).step_by(4).filter_map(|(i, d)| Some((i, Repo { dir: d.clone(), status: status(&root.join(d)).ok()? }))).collect::<Vec<_>>())
        }).collect();
        let mut all: Vec<_> = jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()).collect();
        all.sort_by_key(|x| x.0);
        all.into_iter().map(|x| x.1).collect()
    })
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefKind {
    Local,
    Remote,
    Tag,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ref {
    pub name: String,
    pub kind: RefKind,
    /// Commit mà nhánh hay thẻ này trỏ tới.
    pub commit: String,
    /// Nhánh đang làm việc.
    pub head: bool,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// Nhánh trên remote mà nhánh này theo dõi đã bị xoá.
    pub gone: bool,
}

/// Nhánh cục bộ, nhánh trên remote và thẻ; nhánh đang làm việc đứng đầu, rồi tới mới dùng trước.
pub fn refs(root: &Path) -> Result<Vec<Ref>> {
    let format = "--format=%(HEAD)%00%(refname)%00%(objectname)%00%(*objectname)%00%(upstream:short)%00%(upstream:track,nobracket)%00%(symref)";
    let out = run(git(root).args(["for-each-ref", "--sort=-creatordate", format, "refs/heads", "refs/remotes", "refs/tags"]))?;
    let mut v: Vec<_> = String::from_utf8_lossy(&out).lines().filter_map(parse_ref).collect();
    v.sort_by_key(|r| !r.head);
    Ok(v)
}

fn parse_ref(line: &str) -> Option<Ref> {
    let f: Vec<_> = line.split('\0').collect();
    let [head, name, id, peeled, upstream, track, symref] = f[..] else { return None };
    let (kind, name) = [(RefKind::Local, "refs/heads/"), (RefKind::Remote, "refs/remotes/"), (RefKind::Tag, "refs/tags/")].into_iter().find_map(|(k, p)| Some((k, name.strip_prefix(p)?)))?;
    // `origin/HEAD` chỉ là tên khác của một nhánh đã có trong danh sách.
    if !symref.is_empty() {
        return None;
    }
    let count = |key: &str| track.split(", ").find_map(|t| t.strip_prefix(key)?.trim().parse().ok()).unwrap_or(0);
    Some(Ref {
        name: name.into(),
        kind,
        commit: if peeled.is_empty() { id } else { peeled }.into(),
        head: head == "*",
        upstream: (!upstream.is_empty()).then(|| upstream.into()),
        ahead: count("ahead"),
        behind: count("behind"),
        gone: track == "gone",
    })
}

/// Chuyển nhánh. Git tự từ chối nếu việc này làm mất thay đổi chưa commit.
/// Nhánh trên remote thì chuyển sang nhánh cục bộ cùng tên, tạo mới nếu chưa có.
pub fn switch(root: &Path, name: &str, kind: RefKind) -> Result<()> {
    let mut c = git(root);
    c.arg("switch");
    if kind == RefKind::Remote {
        let local = name.split_once('/').map_or(name, |x| x.1);
        if git(root).args(["show-ref", "--verify", "-q", &format!("refs/heads/{local}")]).status()?.success() {
            c.args(["--no-guess", local]);
        } else {
            c.args(["--track", name]);
        }
    } else {
        c.args(["--no-guess", name]);
    }
    run(&mut c).map(drop)
}

/// Tạo nhánh ở `from` (mặc định là commit hiện tại) rồi chuyển sang đó.
pub fn create_branch(root: &Path, name: &str, from: Option<&str>) -> Result<()> {
    if git(root).args(["check-ref-format", "--branch", name]).output()?.status.success() {
        return run(git(root).args(["switch", "--no-track", "-c", name]).args(from)).map(drop);
    }
    bail!("Tên nhánh không hợp lệ")
}

/// Xoá nhánh cục bộ. Git từ chối nếu nhánh còn commit chưa gộp đi đâu.
pub fn delete_branch(root: &Path, name: &str) -> Result<()> {
    run(git(root).args(["branch", "-d", "--", name])).map(drop)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub time: i64,
    pub subject: String,
}

/// Một nét trong graph. `x` là số cột; `y` là 0 (mép trên), 1 (giữa) hoặc 2 (mép dưới) của dòng.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    pub from: (u16, u8),
    pub to: (u16, u8),
    pub colour: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub column: u16,
    pub colour: u16,
    pub lines: Vec<Line>,
}

impl Node {
    pub fn width(&self) -> u16 {
        self.lines.iter().map(|l| l.from.0.max(l.to.0)).max().unwrap_or(0).max(self.column) + 1
    }
}

#[derive(Debug, Default)]
pub struct History {
    pub head: Option<String>,
    pub refs: Vec<Ref>,
    pub commits: Vec<Commit>,
    /// Cách vẽ từng commit, cùng thứ tự với `commits`.
    pub nodes: Vec<Node>,
    pub limit: usize,
    /// Còn commit cũ hơn chưa đọc.
    pub more: bool,
}

/// Lịch sử của mọi nhánh. Trả lại `old` nếu không có gì đổi, để khỏi đọc lại commit.
pub fn history(root: &Path, limit: usize, old: Option<Arc<History>>) -> Result<Arc<History>> {
    let refs = refs(root)?;
    let head = git(root).args(["rev-parse", "-q", "--verify", "HEAD"]).output()?;
    let head = head.status.success().then(|| String::from_utf8_lossy(&head.stdout).trim().to_string());
    if let Some(o) = old.filter(|o| o.limit == limit && o.head == head && o.refs == refs) {
        return Ok(o);
    }
    let mut c = git(root);
    c.args(["log", "-z", "--topo-order", "--format=%H%x00%P%x00%an%x00%at%x00%s", "--branches", "--remotes", "--tags"]).arg(format!("-n{}", limit + 1));
    if head.is_some() {
        c.arg("HEAD");
    }
    let out = if head.is_none() && refs.is_empty() { vec![] } else { run(c.arg("--"))? };
    let mut commits = parse_log(&String::from_utf8_lossy(&out));
    let more = commits.len() > limit;
    commits.truncate(limit);
    let nodes = layout(&commits);
    Ok(Arc::new(History { head, refs, commits, nodes, limit, more }))
}

fn parse_log(text: &str) -> Vec<Commit> {
    let f: Vec<_> = text.split('\0').collect();
    f.chunks_exact(5).map(|f| Commit {
        id: f[0].into(),
        parents: f[1].split_whitespace().map(Into::into).collect(),
        author: f[2].into(),
        time: f[3].parse().unwrap_or(0),
        subject: f[4].into(),
    }).collect()
}

/// Xếp cột cho graph. Mỗi cột đang mở chờ một commit; commit nằm ở cột đầu tiên chờ nó,
/// cha thứ nhất đi tiếp trong cột đó, các cha còn lại rẽ sang cột khác.
fn layout(commits: &[Commit]) -> Vec<Node> {
    fn free(lanes: &mut Vec<Option<(&str, u16)>>) -> usize {
        lanes.iter().position(Option::is_none).unwrap_or_else(|| {
            lanes.push(None);
            lanes.len() - 1
        })
    }
    let mut lanes: Vec<Option<(&str, u16)>> = vec![];
    let mut colours = 0..;
    commits.iter().map(|c| {
        let mut lines = vec![];
        let waiting = lanes.iter().position(|l| l.is_some_and(|l| l.0 == c.id));
        let (at, colour) = match waiting {
            Some(i) => (i, lanes[i].unwrap().1),
            None => (free(&mut lanes), colours.next().unwrap_or(0)),
        };
        let mut line = |a: (usize, u8), b: (usize, u8), colour| lines.push(Line { from: (a.0 as u16, a.1), to: (b.0 as u16, b.1), colour });
        for (i, l) in lanes.iter_mut().enumerate() {
            let Some((id, k)) = *l else { continue };
            if id == c.id {
                line((i, 0), (at, 1), k);
                *l = None;
            } else {
                line((i, 0), (i, 2), k);
            }
        }
        for (n, p) in c.parents.iter().enumerate() {
            let to = if n == 0 {
                lanes[at] = Some((p, colour));
                at
            } else {
                lanes.iter().position(|l| l.is_some_and(|l| l.0 == p)).unwrap_or_else(|| {
                    let i = free(&mut lanes);
                    lanes[i] = Some((p, colours.next().unwrap_or(0)));
                    i
                })
            };
            line((at, 1), (to, 2), lanes[to].unwrap().1);
        }
        while lanes.last() == Some(&None) {
            lanes.pop();
        }
        Node { column: at as u16, colour, lines }
    }).collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detail {
    pub parent: Option<String>,
    pub author: String,
    pub email: String,
    pub time: i64,
    pub message: String,
    /// So với cha thứ nhất.
    pub files: Vec<(char, PathBuf)>,
}

pub(crate) fn compare(root: &Path, parent: Option<&str>, id: &str, how: &[&str]) -> Command {
    let mut c = git(root);
    c.args(["diff-tree", "-r", "--root", "--no-commit-id", "--no-renames", "--no-color", "--no-ext-diff", "--no-textconv"]).args(how).args(parent).arg(id);
    c
}

pub fn detail(root: &Path, id: &str) -> Result<Detail> {
    let out = run(git(root).args(["show", "-s", "--format=%P%x00%an%x00%ae%x00%at%x00%B", id, "--"]))?;
    let out = String::from_utf8_lossy(&out);
    let f: Vec<_> = out.splitn(5, '\0').collect();
    let [parents, author, email, time, message] = f[..] else { bail!("Không đọc được commit {id}") };
    let parent = parents.split_whitespace().next().map(str::to_string);
    let list = run(&mut compare(root, parent.as_deref(), id, &["--name-status", "-z"]))?;
    let list = String::from_utf8_lossy(&list);
    let list: Vec<_> = list.split('\0').collect();
    let files = list.chunks_exact(2).filter_map(|x| Some((x[0].chars().next()?, x[1].into()))).collect();
    Ok(Detail { parent, author: author.into(), email: email.into(), time: time.parse().unwrap_or(0), message: message.trim().into(), files })
}

/// Thay đổi của một file trong commit `id`, so với `parent`.
pub fn commit_diff(root: &Path, parent: Option<&str>, id: &str, path: &Path) -> Result<Vec<Hunk>> {
    let mut only = std::ffi::OsString::from(":(top,literal)");
    only.push(path);
    let out = run(compare(root, parent, id, &["-p", "-U3"]).arg("--").arg(only))?;
    Ok(parse_diff(&String::from_utf8_lossy(&out)))
}

/// Các commit đã sửa một file, mới trước, kèm tên của file lúc đó (file có thể đã đổi tên).
pub fn file_log(root: &Path, path: &Path, limit: usize) -> Result<Vec<(Commit, PathBuf)>> {
    let out = run(git(root).env("GIT_LITERAL_PATHSPECS", "1")
        .args(["log", "--follow", "--name-only", "-z", "--format=%x02%H%x00%P%x00%an%x00%at%x00%s%x00", &format!("-n{limit}"), "--"]).arg(path))?;
    let out = String::from_utf8_lossy(&out);
    Ok(out.split('\u{2}').filter_map(|r| {
        let f: Vec<_> = r.splitn(6, '\0').collect();
        let [id, parents, author, time, subject, rest] = f[..] else { return None };
        let name = rest.split(['\0', '\n']).find(|s| !s.is_empty())?;
        let c = Commit { id: id.into(), parents: parents.split_whitespace().map(Into::into).collect(), author: author.into(), time: time.parse().unwrap_or(0), subject: subject.into() };
        Some((c, name.into()))
    }).collect())
}

/// So hai file bất kỳ, không cần nằm trong kho.
pub fn compare_files(old: &Path, new: &Path) -> Result<Vec<Hunk>> {
    let dir = new.parent().context("Đường dẫn không hợp lệ")?;
    let out = git(dir).args(["diff", "--no-index", "--no-color", "--no-ext-diff", "--no-textconv", "-U3", "--"]).arg(old).arg(new).output().context("Không chạy được git")?;
    // Mã 1 là hai file khác nhau, nhưng cũng là không đọc được file; khi đó không có diff nào.
    if !out.status.success() && out.stdout.is_empty() {
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    Ok(parse_diff(&String::from_utf8_lossy(&out.stdout)))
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

    #[test]
    fn file_log_follows_renames_and_compares() {
        let d = repo();
        let body = "một\nhai\nba\nbốn\n";
        std::fs::write(d.join("cũ [1].txt"), body).unwrap();
        run(git(&d).args(["add", "-A"])).unwrap();
        commit(&d, "tạo").unwrap();
        run(git(&d).args(["mv", "cũ [1].txt", "mới.txt"])).unwrap();
        commit(&d, "đổi tên").unwrap();
        std::fs::write(d.join("mới.txt"), body.replace("hai", "2")).unwrap();
        std::fs::write(d.join("khác.txt"), "x").unwrap();
        run(git(&d).args(["add", "-A"])).unwrap();
        commit(&d, "sửa").unwrap();
        let log: Vec<_> = file_log(&d, Path::new("mới.txt"), 50).unwrap().into_iter().map(|(c, p)| (c.subject, p.display().to_string())).collect();
        let want = [("sửa", "mới.txt"), ("đổi tên", "mới.txt"), ("tạo", "cũ [1].txt")].map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(log, want);
        let h = compare_files(&d.join("khác.txt"), &d.join("mới.txt")).unwrap();
        assert!(h[0].lines.contains(&"+2".to_string()) && h[0].lines.contains(&"-x".to_string()), "{h:?}");
        assert!(compare_files(&d.join("mới.txt"), &d.join("mới.txt")).unwrap().is_empty());
        assert!(compare_files(&d.join("không có"), &d.join("mới.txt")).is_err());
    }

    fn repo() -> PathBuf {
        let d = crate::files::test_dir("git");
        for a in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@example.com"],
            &["config", "user.name", "t"],
            &["config", "commit.gpgsign", "false"],
            // Git trên Windows thường đổi xuống dòng thành CRLF.
            &["config", "core.autocrlf", "false"],
        ] {
            run(git(&d).args(a)).unwrap();
        }
        d
    }

    #[test]
    fn finds_repos_in_subfolders() {
        let d = crate::files::test_dir("git-many");
        for x in ["b", "a", "nhóm/c", "node_modules/x", ".claude/worktrees/y", "a/trong"] {
            std::fs::create_dir_all(d.join(x)).unwrap();
            run(git(&d.join(x)).args(["init", "-q", "-b", "main"])).unwrap();
        }
        std::fs::write(d.join("nhóm/c/f.txt"), "1").unwrap();
        // Submodule và worktree có `.git` là file.
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("sub/.git"), format!("gitdir: {}", d.join("b/.git").display())).unwrap();
        assert_eq!(find(&d), ["a", "b", "nhóm/c", "sub"].map(PathBuf::from));
        let all = scan(&d);
        assert_eq!(all.iter().map(|r| (r.dir.as_path(), r.status.files.len())).collect::<Vec<_>>()[..3], [("a", 1), ("b", 0), ("nhóm/c", 1)].map(|(p, n)| (Path::new(p), n)));
        run(git(&d).args(["init", "-q"])).unwrap();
        assert_eq!(find(&d)[0], PathBuf::new());
    }

    #[test]
    fn worktrees_share_the_main_root() {
        let d = repo();
        save(&d, "a", "1");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        let tree = d.with_file_name(format!("{}-tree", d.file_name().unwrap().to_string_lossy()));
        let _ = std::fs::remove_dir_all(&tree);
        run(git(&d).args(["worktree", "add", "-q"]).arg(&tree)).unwrap();
        assert_eq!(main_root(&d).as_deref(), Some(d.as_path()));
        for p in [d.join("sub"), tree] {
            assert_eq!(main_root(&p).unwrap().canonicalize().unwrap(), d.canonicalize().unwrap());
        }
        assert_eq!(main_root(&crate::files::test_dir("git-none")), None);
    }

    #[test]
    fn print_changes_with_the_files() {
        let d = repo();
        let mut last = print(&d).unwrap();
        assert_eq!(print(&d), Some(last));
        let mut changed = |what: &str| {
            let now = print(&d).unwrap();
            assert_ne!(now, last, "{what}");
            last = now;
        };
        std::fs::write(d.join("a"), "1").unwrap();
        changed("file mới");
        let f = std::fs::File::options().append(true).open(d.join("a")).unwrap();
        f.set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5)).unwrap();
        changed("sửa tiếp file đã khác");
        save(&d, "a", "2");
        changed("commit");
        std::fs::write(d.join(".git/HEAD"), "hỏng").unwrap();
        assert_eq!(print(&d), None);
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

    fn save(d: &Path, name: &str, text: &str) {
        std::fs::write(d.join(name), text).unwrap();
        stage(d, Path::new(name)).unwrap();
        commit(d, name).unwrap();
    }

    #[test]
    fn branches_and_graph() {
        let d = repo();
        assert!(history(&d, 10, None).unwrap().commits.is_empty());
        save(&d, "a", "1");
        create_branch(&d, "tính-năng/x", None).unwrap();
        save(&d, "b", "1");
        switch(&d, "main", RefKind::Local).unwrap();
        save(&d, "c", "1");
        assert!(delete_branch(&d, "tính-năng/x").is_err(), "còn commit chưa gộp");
        assert!(create_branch(&d, "-f", None).is_err());
        assert!(create_branch(&d, "a b", None).is_err());
        run(git(&d).args(["merge", "-q", "--no-edit", "tính-năng/x"])).unwrap();
        run(git(&d).args(["tag", "-a", "v1", "-m", "v1"])).unwrap();

        let h = history(&d, 10, None).unwrap();
        assert_eq!((h.commits.len(), h.more), (4, false));
        assert_eq!(h.commits[0].parents.len(), 2);
        assert_eq!(h.head.as_deref(), Some(&*h.commits[0].id));
        assert!(h.refs.iter().any(|r| r.name == "main" && r.head && r.commit == h.commits[0].id));
        assert!(h.refs.iter().any(|r| r.kind == RefKind::Tag && r.commit == h.commits[0].id), "thẻ có chú thích trỏ tới commit");
        assert_eq!(h.nodes.iter().map(Node::width).max(), Some(2));
        assert_eq!(h.nodes.last().unwrap().column, 0);
        assert!(Arc::ptr_eq(&h, &history(&d, 10, Some(h.clone())).unwrap()));
        let short = history(&d, 2, Some(h.clone())).unwrap();
        assert_eq!((short.commits.len(), short.more), (2, true));

        let m = detail(&d, &h.commits[0].id).unwrap();
        assert_eq!(m.files, [('A', PathBuf::from("b"))]);
        let first = detail(&d, &h.commits[3].id).unwrap();
        assert_eq!((first.parent.as_deref(), first.message.as_str()), (None, "a"));
        assert_eq!(commit_diff(&d, None, &h.commits[3].id, Path::new("a")).unwrap()[0].lines[0], "+1");
        assert_eq!(commit_diff(&d, m.parent.as_deref(), &h.commits[0].id, Path::new("b")).unwrap().len(), 1);
        delete_branch(&d, "tính-năng/x").unwrap();

        // Nhánh chỉ có trên remote: chuyển sang thì tạo nhánh cục bộ theo dõi nó.
        let e = crate::files::test_dir("git-clone");
        run(git(&d).args(["branch", "xa/1"])).unwrap();
        run(Command::new("git").args(["clone", "-q"]).arg(&d).arg(e.join("r"))).unwrap();
        let e = e.join("r");
        assert!(refs(&e).unwrap().iter().all(|r| r.name != "origin/HEAD" && r.name != "origin"));
        switch(&e, "origin/xa/1", RefKind::Remote).unwrap();
        assert_eq!(status(&e).unwrap().branch, "xa/1");
        switch(&e, "origin/main", RefKind::Remote).unwrap();
        let main = refs(&e).unwrap().into_iter().find(|r| r.head).unwrap();
        assert_eq!((main.name.as_str(), main.upstream.as_deref()), ("main", Some("origin/main")));
    }

    #[test]
    fn graph_lines_join_up() {
        let c = |id: &str, parents: &str| Commit { id: id.into(), parents: parents.split_whitespace().map(Into::into).collect(), author: String::new(), time: 0, subject: String::new() };
        // Hai nhánh rời, gộp ba cha, và một cha nằm ngoài phần đã đọc.
        let all = [c("m", "a b c"), c("x", "b"), c("a", "r"), c("b", "r"), c("c", "b"), c("r", ""), c("z", "ngoài"), c("y", "")];
        let nodes = layout(&all[..]);
        for w in nodes.windows(2) {
            let ends = |n: &Node, y: u8| {
                let mut v: Vec<_> = n.lines.iter().flat_map(|l| [l.from, l.to]).filter(|p| p.1 == y).map(|p| p.0).collect();
                v.sort();
                v.dedup();
                v
            };
            assert_eq!(ends(&w[0], 2), ends(&w[1], 0));
        }
        assert_eq!(parse_ref("*\0refs/heads/x\0i\0\0origin/x\0ahead 2, behind 3\0").map(|r| (r.ahead, r.behind, r.gone)), Some((2, 3, false)));
        assert!(parse_ref(" \0refs/heads/x\0i\0\0origin/x\0gone\0").unwrap().gone);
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
