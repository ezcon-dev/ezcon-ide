//! Chỗ duy nhất biết khác biệt giữa macOS, Linux và Windows về thư mục, chương trình con và quyền file.
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn home() -> PathBuf {
    std::env::home_dir().unwrap_or_default()
}

fn var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Dữ liệu của IDE. `esu-sec` có một bản giống hệt: hai bên phải cùng chỗ.
pub fn data_dir(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Esu IDE")
    } else if cfg!(windows) {
        var("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local")).join("Esu IDE")
    } else {
        var("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")).join("esu-ide")
    }
}

/// Thư mục cấu hình của các app khác, vd. Claude Desktop.
pub fn config_dir(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        var("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"))
    } else {
        var("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"))
    }
}

/// Tên file chạy: thêm `.exe` trên Windows.
pub fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// File đi kèm app: `Resources` trong gói macOS, `resources` cạnh file chạy ở nơi khác.
pub fn bundled(name: &str) -> Option<PathBuf> {
    let dir = std::env::current_exe().ok()?.canonicalize().ok()?.parent()?.to_path_buf();
    let dir = if cfg!(target_os = "macos") { dir.parent()?.join("Resources") } else { dir.join("resources") };
    Some(plain(dir.join(name))).filter(|f| f.is_file())
}

/// Chạy chương trình con. Trên Windows, app có giao diện mà gọi thẳng thì cửa sổ đen chớp lên.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
    c
}

/// Bỏ `\\?\` mà Windows thêm vào đường dẫn chuẩn hoá: git và nhiều công cụ không hiểu nó.
pub fn plain(p: PathBuf) -> PathBuf {
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(s) if cfg!(windows) && s.as_bytes().get(1) == Some(&b':') => s.into(),
        _ => p,
    }
}

pub fn canonical(p: &Path) -> std::io::Result<PathBuf> {
    p.canonicalize().map(plain)
}

/// Thư mục chỉ chủ máy vào được. Trên Windows, thư mục trong hồ sơ người dùng vốn đã vậy.
pub fn private_dir(p: &Path) -> std::io::Result<()> {
    #[allow(unused_mut)]
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(p)
}

/// Tạo file mới chỉ chủ máy đọc được; có sẵn thì báo lỗi.
pub fn private_file(p: &Path) -> std::io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(p)
}

pub fn set_mode(p: &Path, mode: u32) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::fs::set_permissions(p, std::os::unix::fs::PermissionsExt::from_mode(mode));
    #[cfg(not(unix))]
    { let _ = (p, mode); Ok(()) }
}

pub fn runnable(p: &Path) -> bool {
    #[cfg(unix)]
    return p.metadata().is_ok_and(|m| m.is_file() && std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0);
    #[cfg(not(unix))]
    p.is_file()
}

/// Shell để mở terminal.
pub fn shell() -> String {
    if cfg!(windows) {
        let own = crate::rpc::which("pwsh").or_else(|| crate::rpc::which("powershell"));
        return own.map_or("powershell.exe".into(), |p| p.display().to_string());
    }
    std::env::var("SHELL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| if cfg!(target_os = "macos") { "/bin/zsh" } else { "/bin/bash" }.into())
}

/// Tên ngắn của shell, để đặt cho tab.
pub fn shell_name() -> String {
    Path::new(&shell()).file_stem().map_or("terminal".into(), |s| s.to_string_lossy().into_owned())
}

/// Một dòng lệnh cho terminal, chạy `program` với các biến môi trường đi kèm.
pub fn line(env: &[(&str, &str)], program: &str, args: &str) -> String {
    use crate::tasks::quote;
    if cfg!(windows) {
        let set: String = env.iter().map(|(k, v)| format!("$env:{k}={}; ", quote(v))).collect();
        return format!("{set}& {} {args}", quote(program));
    }
    let set: String = env.iter().map(|(k, v)| format!("{k}={} ", quote(v))).collect();
    format!("{set}{} {args}", quote(program))
}

/// Mở file bằng một app người dùng đã chọn. Windows có hộp thoại "Mở bằng" riêng nên không cần `app`.
pub fn open_with(app: Option<&Path>, file: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        let _ = app;
        let mut c = command("rundll32.exe");
        // Lệnh này lấy nguyên phần còn lại của dòng làm đường dẫn, có dấu nháy là sai.
        std::os::windows::process::CommandExt::raw_arg(&mut c, format!("shell32.dll,OpenAs_RunDLL {}", file.display()));
        return c.spawn().map(drop);
    }
    #[cfg(not(windows))]
    {
        let Some(app) = app else { return Err(std::io::ErrorKind::NotFound.into()) };
        let mut c = if cfg!(target_os = "macos") { let mut c = command("open"); c.arg("-a").arg(app); c } else { command(app) };
        let mut child = c.arg(file).stdin(std::process::Stdio::null()).spawn()?;
        // Đợi ở luồng riêng để không để lại tiến trình zombie.
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

/// Máy có đang dùng tiếng Việt không.
pub fn vietnamese() -> bool {
    #[cfg(target_os = "macos")]
    {
        let out = command("defaults").args(["read", "-g", "AppleLanguages"]).output();
        out.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.trim_start_matches([' ', '"']).starts_with("vi")))
    }
    #[cfg(windows)]
    {
        // 0x2a là tiếng Việt trong bảng mã ngôn ngữ của Windows.
        unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() & 0x3ff == 0x2a }
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"].iter().any(|k| std::env::var(k).is_ok_and(|v| v.starts_with("vi")))
    }
}

/// Windows: nối vào cửa sổ dòng lệnh đã gọi mình, vì app có giao diện không tự có chỗ in chữ.
pub fn attach_console() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
        // Đã có đầu ra (được chuyển hướng, vd. MCP) thì giữ nguyên.
        if GetStdHandle(STD_OUTPUT_HANDLE).is_null() { AttachConsole(ATTACH_PARENT_PROCESS); }
    }
}

/// Ổ cắm cục bộ, chỉ cho chương trình trên cùng máy.
#[cfg(unix)]
pub use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(windows)]
pub use uds_windows::{UnixListener, UnixStream};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_quoted_for_the_shell() {
        let l = line(&[("A", "/x y/z")], "/b in/claude", "--resume 1");
        assert_eq!(l, if cfg!(windows) { "$env:A='/x y/z'; & '/b in/claude' --resume 1" } else { "A='/x y/z' '/b in/claude' --resume 1" });
        assert!(Path::new(&shell()).is_file() || cfg!(windows));
        assert!(data_dir(Path::new("/h")).to_string_lossy().to_lowercase().contains("esu"));
    }
}
