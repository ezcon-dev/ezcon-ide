//! Mang ghi nhớ của Claude Code sang tài khoản khác. Mỗi dự án có một thư mục trong tài khoản: `MEMORY.md` là
//! chỉ mục, mỗi ghi nhớ một file. Không bao giờ ghi đè hay xoá thứ tài khoản nhận đang có.
use crate::account::Profile;
use crate::{git, sessions};
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

const INDEX: &str = "MEMORY.md";

pub struct Offer {
    from: PathBuf,
    to: PathBuf,
    /// Ghi nhớ mà tài khoản nhận chưa có, và ghi nhớ trùng tên nhưng khác nội dung.
    pub fresh: usize,
    pub clash: usize,
    /// Thư mục nguồn dùng chung với nơi khác, nên không được xoá.
    pub linked: bool,
}

/// Claude Code tính thư mục theo kho git, nên mọi thư mục con và worktree dùng chung một nơi.
fn dir(p: &Profile, root: &Path) -> PathBuf {
    sessions::dir(p, &git::main_root(root).unwrap_or_else(|| root.into())).join("memory")
}

/// Người dùng đã đặt chỗ lưu riêng thì ghi nhớ không nằm ở thư mục mặc định.
fn moved(a: &Profile, b: &Profile, root: &Path) -> bool {
    let project = root.join(".claude");
    [a.config_dir.join("settings.json"), b.config_dir.join("settings.json"), project.join("settings.json"), project.join("settings.local.json")].iter()
        .any(|f| std::fs::read(f).ok().and_then(|t| serde_json::from_slice::<serde_json::Value>(&t).ok()).is_some_and(|v| v["autoMemoryDirectory"].is_string()))
}

/// Đường dẫn tính từ `at` của mọi file thật; bỏ qua liên kết để không lấy nhầm thứ ở ngoài.
fn list(at: &Path) -> Vec<PathBuf> {
    fn walk(at: &Path, rel: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(at.join(rel)).into_iter().flatten().flatten() {
            let (Ok(kind), rel) = (e.file_type(), rel.join(e.file_name())) else { continue };
            if kind.is_dir() { walk(at, &rel, out) } else if kind.is_file() { out.push(rel) }
        }
    }
    let mut out = vec![];
    walk(at, Path::new(""), &mut out);
    out.sort();
    out
}

fn same(a: &Path, b: &Path) -> bool {
    matches!((std::fs::read(a), std::fs::read(b)), (Ok(a), Ok(b)) if a == b)
}

/// Những gì `a` nhớ về dự án mà `b` chưa có. `None` khi không có gì để mang sang.
pub fn offer(a: &Profile, b: &Profile, root: &Path) -> Option<Offer> {
    let (from, to) = (dir(a, root), dir(b, root));
    let real = from.canonicalize().ok()?;
    if to.canonicalize().is_ok_and(|t| t == real) || moved(a, b, root) { return None }
    let mut o = Offer { linked: !a.config_dir.canonicalize().is_ok_and(|c| real.starts_with(c)), from, to, fresh: 0, clash: 0 };
    let known = known(&o.to);
    for f in topics(&o.from) {
        let Ok(bytes) = std::fs::read(o.from.join(&f)) else { continue };
        match place(&o.to, &known, &f, &a.name, &bytes) {
            (_, false) => {}
            (t, true) if t == f => o.fresh += 1,
            _ => o.clash += 1,
        }
    }
    (o.fresh + o.clash > 0).then_some(o)
}

fn create(path: &Path, bytes: &[u8]) -> Result<()> {
    std::fs::create_dir_all(path.parent().context("Đường dẫn không hợp lệ")?)?;
    let mut f = crate::os::private_file(path)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}

fn topics(at: &Path) -> Vec<PathBuf> {
    list(at).into_iter().filter(|f| f != Path::new(INDEX)).collect()
}

/// Nội dung đang có ở tài khoản nhận.
fn known(to: &Path) -> HashMap<Vec<u8>, PathBuf> {
    topics(to).into_iter().filter_map(|f| Some((std::fs::read(to.join(&f)).ok()?, f))).collect()
}

/// Chỗ của một ghi nhớ ở tài khoản nhận, và có phải chép không. Đã có đúng nội dung đó, dù dưới tên khác, thì thôi:
/// đổi tài khoản qua lại nhiều lần không sinh thêm bản sao. Trùng tên khác nội dung thì `x.md` thành `x-<tài khoản>.md`.
fn place(to: &Path, known: &HashMap<Vec<u8>, PathBuf>, f: &Path, who: &str, bytes: &[u8]) -> (PathBuf, bool) {
    if std::fs::read(to.join(f)).is_ok_and(|b| b == bytes) { return (f.into(), false) }
    if let Some(at) = known.get(bytes) { return (at.clone(), false) }
    let free = |n: &Path| to.join(n).symlink_metadata().is_err();
    if free(f) { return (f.into(), true) }
    let who: String = who.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
    let (stem, ext) = (f.file_stem().unwrap_or_default().to_string_lossy(), f.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default());
    let at = (1..).map(|n| f.with_file_name(if n == 1 { format!("{stem}-{who}{ext}") } else { format!("{stem}-{who}-{n}{ext}") })).find(|n| free(n)).unwrap_or_default();
    (at, true)
}

fn slashes(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// File mà một dòng chỉ mục trỏ tới: `- [Tên](file.md) — …`.
fn target(line: &str) -> Option<&str> {
    let (_, rest) = line.split_once("](")?;
    Some(rest.split_once(')')?.0.trim_start_matches("./"))
}

/// Thêm vào `mine` những dòng của `other` mà nó chưa có, đổi đường dẫn theo `renamed`.
fn merge(mine: &str, other: &str, renamed: &HashMap<String, String>) -> String {
    let mut out = mine.trim_end().to_string();
    for line in other.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
        let line = match target(line).and_then(|t| Some((t, renamed.get(t)?))) {
            Some((old, new)) => line.replacen(&format!("{old})"), &format!("{new})"), 1),
            None => line.into(),
        };
        let have = |l: &str| l.trim_end() == line || target(&line).is_some_and(|t| target(l) == Some(t));
        if !out.lines().any(have) {
            if !out.is_empty() { out.push('\n') }
            out += &line;
        }
    }
    out + "\n"
}

impl Offer {
    /// Chép sang tài khoản nhận; `leave` là để nguyên bản cũ. Trả về số ghi nhớ đã mang sang.
    /// Chép xong tất cả rồi mới xoá, nên lỗi giữa chừng không làm mất gì.
    pub fn run(&self, who: &str, leave: bool) -> Result<usize> {
        let (mut renamed, mut done, mut n, known) = (HashMap::new(), vec![], 0, known(&self.to));
        for f in topics(&self.from) {
            let bytes = std::fs::read(self.from.join(&f))?;
            let (t, copy) = place(&self.to, &known, &f, who, &bytes);
            if copy {
                create(&self.to.join(&t), &bytes)?;
                n += 1;
            }
            if t != f { renamed.insert(slashes(&f), slashes(&t)); }
            done.push((f, t));
        }
        let (old, new) = (self.from.join(INDEX), self.to.join(INDEX));
        if old.is_file() {
            let other = std::fs::read_to_string(&old)?;
            if new.exists() {
                let mine = std::fs::read_to_string(&new)?;
                let all = merge(&mine, &other, &renamed);
                if all.trim_end() != mine.trim_end() { crate::files::save(&new, &all, crate::files::modified(&new))?; }
            } else {
                create(&new, if renamed.is_empty() { other } else { merge("", &other, &renamed) }.as_bytes())?;
            }
        }
        if leave { return Ok(n) }
        if self.linked { bail!("Thư mục ghi nhớ này đang dùng chung với nơi khác nên không xoá bản cũ") }
        // Claude có thể vừa sửa lại một file; file khác với bản đã chép thì giữ.
        let mut kept = false;
        for (f, t) in &done {
            if same(&self.from.join(f), &self.to.join(t)) { std::fs::remove_file(self.from.join(f))? } else { kept = true }
        }
        if !kept && old.is_file() { std::fs::remove_file(&old)? }
        // Chỉ bỏ thư mục đã trống.
        for d in done.iter().filter_map(|(f, _)| f.parent()).filter(|d| !d.as_os_str().is_empty()) { let _ = std::fs::remove_dir(self.from.join(d)); }
        let _ = std::fs::remove_dir(&self.from);
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> (PathBuf, Profile, Profile) {
        let d = crate::files::test_dir(name);
        let p = |n: &str| { let c = d.join(n); std::fs::create_dir_all(&c).unwrap(); Profile { name: n.into(), config_dir: c } };
        let (a, b) = (p("cũ"), p("mới"));
        (d.join("dự án"), a, b)
    }
    fn put(p: &Profile, root: &Path, f: &str, text: &str) {
        let at = dir(p, root).join(f);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    }
    fn get(p: &Profile, root: &Path, f: &str) -> Option<String> {
        std::fs::read_to_string(dir(p, root).join(f)).ok()
    }

    #[test]
    fn nothing_is_overwritten() {
        let (root, a, b) = setup("memory");
        assert!(offer(&a, &b, &root).is_none());
        for (f, t) in [("MEMORY.md", "# Chỉ mục\n- [Một](one.md) — a\n- [Hai](two.md) — cũ\n- [Ba](three.md) — c\n"), ("one.md", "1"), ("two.md", "bản cũ"), ("three.md", "3"), ("sub/x.md", "x")] { put(&a, &root, f, t) }
        for (f, t) in [("MEMORY.md", "# Chỉ mục\n- [Hai](two.md) — mới\n- [Ba](three.md) — khác\n"), ("two.md", "bản mới"), ("three.md", "3")] { put(&b, &root, f, t) }

        let o = offer(&a, &b, &root).unwrap();
        assert_eq!((o.fresh, o.clash, o.linked), (2, 1, false));
        assert_eq!(o.run(&a.name, true).unwrap(), 3);
        assert_eq!((get(&b, &root, "two.md").unwrap(), get(&b, &root, "two-cũ.md").unwrap(), get(&b, &root, "sub/x.md").unwrap()), ("bản mới".into(), "bản cũ".into(), "x".into()));
        let index = "# Chỉ mục\n- [Hai](two.md) — mới\n- [Ba](three.md) — khác\n- [Một](one.md) — a\n- [Hai](two-cũ.md) — cũ\n";
        assert_eq!(get(&b, &root, "MEMORY.md").unwrap(), index);
        assert!(get(&a, &root, "two.md").is_some());

        // Chuyển hẳn sau khi đã chép: không sinh thêm bản nào, và chỗ cũ trống.
        assert!(offer(&a, &b, &root).is_none());
        assert_eq!(o.run(&a.name, false).unwrap(), 0);
        assert_eq!(get(&b, &root, "MEMORY.md").unwrap(), index);
        assert!(!dir(&a, &root).exists());
        assert!(offer(&a, &b, &root).is_none());
    }

    #[test]
    fn going_back_and_forth_settles() {
        let (root, a, b) = setup("memory-swap");
        put(&a, &root, "MEMORY.md", "- [Một](one.md) — a\n");
        put(&a, &root, "one.md", "của a");
        put(&b, &root, "one.md", "của b");
        for (x, y) in [(&a, &b), (&b, &a)] { offer(x, y, &root).unwrap().run(&x.name, true).unwrap(); }
        assert!(offer(&a, &b, &root).is_none() && offer(&b, &a, &root).is_none());
        assert_eq!((list(&dir(&a, &root)).len(), list(&dir(&b, &root)).len()), (3, 3));
        // Chưa có chỉ mục mà file phải đổi tên: chỉ mục mới trỏ đúng tên mới.
        assert_eq!(get(&b, &root, "MEMORY.md").unwrap(), "- [Một](one-cũ.md) — a\n");
    }

    #[test]
    fn moves_into_an_empty_account() {
        let (root, a, b) = setup("memory-new");
        put(&a, &root, "MEMORY.md", "- [Một](one.md) — a\n");
        put(&a, &root, "one.md", "1");
        assert_eq!(offer(&a, &b, &root).unwrap().run(&a.name, false).unwrap(), 1);
        assert_eq!((get(&b, &root, "MEMORY.md").unwrap(), get(&b, &root, "one.md").unwrap()), ("- [Một](one.md) — a\n".into(), "1".into()));
        assert!(!dir(&a, &root).exists());
    }

    #[test]
    fn custom_place_is_left_alone() {
        let (root, a, b) = setup("memory-custom");
        put(&a, &root, "one.md", "1");
        std::fs::write(b.config_dir.join("settings.json"), r#"{"autoMemoryDirectory":"~/x"}"#).unwrap();
        assert!(offer(&a, &b, &root).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn shared_folders_are_not_emptied() {
        let (root, a, b) = setup("memory-link");
        let c = Profile { name: "ba".into(), config_dir: a.config_dir.with_file_name("ba") };
        put(&c, &root, "one.md", "1");
        for p in [&a, &b] { std::fs::create_dir_all(dir(p, &root).parent().unwrap()).unwrap() }
        std::os::unix::fs::symlink(dir(&c, &root), dir(&a, &root)).unwrap();
        let o = offer(&a, &b, &root).unwrap();
        assert!(o.linked && o.run(&a.name, false).is_err());
        assert_eq!((get(&c, &root, "one.md"), get(&b, &root, "one.md")), (Some("1".into()), Some("1".into())));
        // Hai tài khoản cùng trỏ về một chỗ thì không có gì để mang.
        std::fs::remove_dir_all(dir(&b, &root)).unwrap();
        std::os::unix::fs::symlink(dir(&c, &root), dir(&b, &root)).unwrap();
        put(&c, &root, "two.md", "2");
        assert!(offer(&a, &b, &root).is_none());
    }
}
