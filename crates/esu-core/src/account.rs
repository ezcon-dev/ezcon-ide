//! Profile Claude của từng dự án. Chỉ làm việc với ĐƯỜNG DẪN thư mục cấu hình;
//! không bao giờ đọc token hay file thông tin đăng nhập bên trong.
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub config_dir: PathBuf,
}

impl Profile {
    pub fn from_dir(dir: &Path) -> Option<Self> {
        let file = dir.file_name()?.to_str()?;
        let name = match file.strip_prefix(".claude-") {
            Some(n) if !n.is_empty() => n,
            _ if file == ".claude" => "mặc định",
            _ => file,
        };
        Some(Self { name: name.into(), config_dir: dir.into() })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignIn {
    /// Kèm email nếu Claude Code cho biết.
    Yes(String),
    No,
    Unknown,
}

/// Hỏi chính Claude Code (`claude auth status`), không đọc file đăng nhập.
pub fn sign_in(claude: &Path, config_dir: &Path) -> SignIn {
    let mut c = Command::new(claude);
    // IDE mở từ một phiên Claude thì các biến này trỏ sang tài khoản khác.
    for (k, _) in std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(|k| k == "CLAUDECODE" || k.starts_with("CLAUDE_") || k.starts_with("ANTHROPIC_"))) {
        c.env_remove(k);
    }
    let out = c.args(["auth", "status"]).env("CLAUDE_CONFIG_DIR", config_dir).env("PATH", crate::rpc::search_path()).current_dir("/").stdin(Stdio::null()).stderr(Stdio::null()).output();
    out.ok().map_or(SignIn::Unknown, |o| read_status(&o.stdout))
}

fn read_status(json: &[u8]) -> SignIn {
    let v: serde_json::Value = serde_json::from_slice(json).unwrap_or_default();
    match v["loggedIn"].as_bool() {
        Some(true) => SignIn::Yes(v["email"].as_str().unwrap_or_default().into()),
        Some(false) => SignIn::No,
        None => SignIn::Unknown,
    }
}

/// Thư mục cấu hình mới `~/.claude-<tên>`. Không dùng lại thư mục đã có.
pub fn create(home: &Path, name: &str) -> Result<Profile> {
    use std::os::unix::fs::DirBuilderExt;
    let name = name.trim();
    if name.is_empty() || name.len() > 40 || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        bail!("Tên tài khoản chỉ gồm chữ không dấu, số, dấu - và _");
    }
    let dir = home.join(format!(".claude-{name}"));
    if dir.exists() {
        bail!("Đã có thư mục {}. Hãy chọn tên khác, hoặc kết nối thư mục đó.", dir.display());
    }
    std::fs::DirBuilder::new().mode(0o700).create(&dir).with_context(|| format!("Không tạo được {}", dir.display()))?;
    Ok(Profile { name: name.into(), config_dir: dir })
}

/// Thư mục người dùng tự chọn.
pub fn from_folder(dir: &Path) -> Result<Profile> {
    if !dir.join(".claude.json").is_file() {
        bail!("{} không phải thư mục cấu hình của Claude Code", dir.display());
    }
    Profile::from_dir(dir).context("Thư mục không hợp lệ")
}

/// `~/.claude-*` có vẻ là thư mục cấu hình (đã từng được Claude Code dùng).
pub fn discover(home: &Path) -> Vec<Profile> {
    let mut out: Vec<_> = std::fs::read_dir(home)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(".claude-"))
                && p.join(".claude.json").is_file()
        })
        .filter_map(|p| Profile::from_dir(&p))
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Đọc `CLAUDE_CONFIG_DIR` từ `claudeCode.environmentVariables` của VS Code.
pub fn from_vscode(project: &Path) -> Option<Profile> {
    let text = std::fs::read_to_string(project.join(".vscode/settings.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&strip_jsonc(&text)).ok()?;
    let dir = json["claudeCode.environmentVariables"]
        .as_array()?
        .iter()
        .find(|v| v["name"] == "CLAUDE_CONFIG_DIR")?["value"]
        .as_str()?;
    Profile::from_dir(Path::new(dir))
}

/// Bỏ chú thích và dấu phẩy thừa, giữ nguyên nội dung trong chuỗi.
pub fn strip_jsonc(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let mut it = src.chars().peekable();
    let mut in_str = false;
    while let Some(c) = it.next() {
        if in_str {
            out.push(c);
            match c {
                '\\' => out.extend(it.next()),
                '"' => in_str = false,
                _ => {}
            }
            continue;
        }
        match (c, it.peek()) {
            ('"', _) => {
                in_str = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                while it.next_if(|c| *c != '\n').is_some() {}
            }
            ('/', Some('*')) => {
                it.next();
                let mut prev = ' ';
                for c in it.by_ref() {
                    if prev == '*' && c == '/' {
                        break;
                    }
                    prev = c;
                }
            }
            ('}' | ']', _) => {
                let end = out.trim_end().len();
                if out[..end].ends_with(',') {
                    out.truncate(end - 1);
                }
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connects_by_hand() {
        let d = crate::files::test_dir("acct-new");
        let p = create(&d, " work_1 ").unwrap();
        assert_eq!((p.name.as_str(), p.config_dir.clone()), ("work_1", d.join(".claude-work_1")));
        for bad in ["work_1", "", "../x", "a b", "tên"] {
            assert!(create(&d, bad).is_err(), "{bad}");
        }
        assert!(from_folder(&p.config_dir).is_err());
        std::fs::write(p.config_dir.join(".claude.json"), "{}").unwrap();
        assert_eq!(from_folder(&p.config_dir).unwrap(), p);
        assert_eq!(read_status(br#"{"loggedIn":true,"email":"a@b.c"}"#), SignIn::Yes("a@b.c".into()));
        assert_eq!((read_status(br#"{"loggedIn":false}"#), read_status(b"oops")), (SignIn::No, SignIn::Unknown));
    }

    #[test]
    fn jsonc() {
        let s = strip_jsonc("{ // a\n \"u\": \"http://x/*y*/\", /* b */ \"l\": [1, 2, ],\n}");
        let v: serde_json::Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["u"], "http://x/*y*/");
        assert_eq!(v["l"][1], 2);
    }

    #[test]
    fn imports_vscode_profile() {
        let d = crate::files::test_dir("acct");
        std::fs::create_dir_all(d.join(".vscode")).unwrap();
        assert_eq!(from_vscode(&d), None);
        std::fs::write(
            d.join(".vscode/settings.json"),
            r#"{"claudeCode.environmentVariables":[{"name":"X","value":"1"},{"name":"CLAUDE_CONFIG_DIR","value":"/h/.claude-khach"},]}"#,
        )
        .unwrap();
        let p = from_vscode(&d).unwrap();
        assert_eq!((p.name.as_str(), p.config_dir.to_str().unwrap()), ("khach", "/h/.claude-khach"));
    }
}
