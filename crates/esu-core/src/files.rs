//! Cây thư mục, đọc và ghi file.
use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Trên mức này mở ở chế độ giản lược (không tô màu cú pháp).
pub const PLAIN_ABOVE: u64 = 2 * 1024 * 1024;
/// Trên mức này không mở, để một file không làm tràn RAM.
pub const REFUSE_ABOVE: u64 = 64 * 1024 * 1024;
/// Luôn bỏ qua khi liệt kê đệ quy, kể cả khi dự án không có .gitignore.
pub(crate) const HEAVY: [&str; 8] =
    ["node_modules", "target", "build", "dist", ".git", ".dart_tool", "Pods", ".next"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

/// Một cấp thư mục: thư mục trước, rồi theo tên. Cây chỉ nạp cấp đang mở.
pub fn list(dir: &Path) -> Vec<Entry> {
    let mut out: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let path = e.path();
            (name != ".git" && name != ".DS_Store")
                .then(|| Entry { is_dir: path.is_dir(), path, name })
        })
        .collect();
    out.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase()));
    out
}

/// Mọi file để Quick Open, tôn trọng .gitignore và dừng ở `cap`.
pub fn walk(root: &Path, cap: usize) -> Vec<PathBuf> {
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| !e.file_name().to_str().is_some_and(|n| HEAVY.contains(&n)))
        .build()
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter_map(|e| e.path().strip_prefix(root).ok().map(Path::to_path_buf))
        .take(cap)
        .collect()
}

#[derive(Debug)]
pub struct Loaded {
    pub text: String,
    pub plain: bool,
    pub modified: Option<SystemTime>,
}

pub fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

pub fn load(path: &Path) -> Result<Loaded> {
    let len = std::fs::metadata(path).with_context(|| format!("Không mở được {}", path.display()))?.len();
    if len > REFUSE_ABOVE {
        bail!("File {} MB, vượt giới hạn {} MB", len >> 20, REFUSE_ABOVE >> 20);
    }
    let modified = modified(path);
    let bytes = std::fs::read(path)?;
    if bytes[..bytes.len().min(8000)].contains(&0) {
        bail!("File nhị phân, chưa xem được trong editor");
    }
    let text = String::from_utf8(bytes).ok().context("File không phải UTF-8")?;
    Ok(Loaded { text, plain: len > PLAIN_ABOVE, modified })
}

/// Ghi ra file tạm cùng thư mục rồi đổi tên: mất điện giữa chừng không hỏng bản cũ.
/// Từ chối nếu file đã bị nơi khác sửa sau lần đọc `seen`.
pub fn save(path: &Path, text: &str, seen: Option<SystemTime>) -> Result<Option<SystemTime>> {
    // Ghi qua symlink, không thay symlink bằng file thường.
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.into());
    let now = modified(&real);
    if now != seen {
        bail!("File đã thay đổi trên đĩa kể từ lúc mở");
    }
    let name = real.file_name().context("Đường dẫn không hợp lệ")?.to_string_lossy();
    let tmp = real.with_file_name(format!(".{name}.esu-{}", std::process::id()));
    let write = || -> Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        if let Ok(meta) = std::fs::metadata(&real) {
            f.set_permissions(meta.permissions())?;
        }
        f.sync_all()?;
        std::fs::rename(&tmp, &real)?;
        Ok(())
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    Ok(modified(&real))
}

/// Tên ngôn ngữ cho bộ tô màu; không nhận ra thì là văn bản thường.
pub fn language(path: &Path) -> &'static str {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    match name {
        "Makefile" | "makefile" => return "make",
        "Dockerfile" | ".zshrc" | ".bashrc" => return "bash",
        "go.mod" | "go.sum" => return "text",
        _ => {}
    }
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "rs" => "rust",
        "go" => "go",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "py" => "python",
        "php" => "php",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" => "cpp",
        "java" => "java",
        "kt" | "kts" => "kotlin",
        "swift" => "swift",
        "json" | "jsonc" | "arb" => "json",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        "md" | "markdown" => "markdown",
        "html" | "htm" => "html",
        "css" | "scss" => "css",
        "sql" => "sql",
        "sh" | "bash" | "zsh" => "bash",
        "proto" => "proto",
        "mk" => "make",
        e => crate::lsp::extra_language(e).unwrap_or("text"),
    }
}

#[cfg(test)]
pub(crate) fn test_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "esu-test-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::canonicalize(d).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn save_keeps_mode_and_detects_outside_edits() {
        let f = test_dir("save").join("a.sh");
        std::fs::write(&f, "một").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        let l = load(&f).unwrap();
        let seen = save(&f, "tiếng Việt: ặ ữ", l.modified).unwrap();
        assert_eq!(load(&f).unwrap().text, "tiếng Việt: ặ ữ");
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o755);
        std::thread::sleep(std::time::Duration::from_millis(10));
        std::fs::write(&f, "người khác sửa").unwrap();
        assert!(save(&f, "x", seen).is_err());
        assert_eq!(load(&f).unwrap().text, "người khác sửa");
    }

    #[test]
    fn walk_skips_heavy_and_ignored() {
        let d = test_dir("walk");
        for p in ["src/a.rs", "node_modules/x/i.js", "tmp/z.txt", ".env.sample"] {
            std::fs::create_dir_all(d.join(p).parent().unwrap()).unwrap();
            std::fs::write(d.join(p), "").unwrap();
        }
        std::fs::write(d.join(".gitignore"), "tmp/\n").unwrap();
        let mut got = walk(&d, 100);
        got.sort();
        assert_eq!(got, [".env.sample", ".gitignore", "src/a.rs"].map(PathBuf::from));
        assert_eq!(walk(&d, 1).len(), 1);
        assert_eq!(list(&d)[0].name, "node_modules");
    }

    #[test]
    fn refuses_binary() {
        let f = test_dir("bin").join("b");
        std::fs::write(&f, [1, 0, 2]).unwrap();
        assert!(load(&f).is_err());
    }
}
