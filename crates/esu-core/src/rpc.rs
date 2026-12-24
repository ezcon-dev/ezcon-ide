//! Khung tin `Content-Length` dùng chung cho LSP và DAP.
use crate::process::Managed;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc::{Sender, channel};

/// Tin lớn hơn mức này là dấu hiệu server hỏng, không cấp phát theo.
const MAX_BODY: usize = 64 << 20;

pub fn read(r: &mut impl BufRead) -> Result<Option<Value>> {
    let mut len = None;
    loop {
        let mut line = String::new();
        if r.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            if len.is_some() {
                break;
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            len = Some(v.trim().parse::<usize>().context("Content-Length hỏng")?);
        }
    }
    let len = len.unwrap_or(0);
    if len > MAX_BODY {
        bail!("Tin quá lớn: {len} byte");
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}

/// Tiến trình nói JSON qua stdin/stdout. Ghi ở luồng riêng, nên server treo
/// không làm giao diện đứng theo.
pub struct Peer {
    proc: Managed,
    out: Sender<Value>,
}

impl Peer {
    /// `on` được gọi trên luồng đọc; `None` là tiến trình đã đóng.
    pub fn start(program: &str, args: &[&str], cwd: &Path, on: impl Fn(Option<Value>) + Send + 'static) -> Result<Self> {
        let mut cmd = crate::os::command(program);
        cmd.args(args).current_dir(cwd).env("PATH", search_path());
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut proc = Managed::spawn(&mut cmd).with_context(|| format!("Không chạy được {program}"))?;
        let mut stdin = proc.child.stdin.take().context("stdin")?;
        let stdout = proc.child.stdout.take().context("stdout")?;
        let (out, rx) = channel::<Value>();
        std::thread::Builder::new().name(format!("{program}-in")).spawn(move || {
            for v in rx {
                let s = v.to_string();
                if write!(stdin, "Content-Length: {}\r\n\r\n{s}", s.len()).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        })?;
        std::thread::Builder::new().name(format!("{program}-out")).spawn(move || {
            let mut r = BufReader::new(stdout);
            while let Ok(Some(v)) = read(&mut r) {
                on(Some(v));
            }
            on(None);
        })?;
        Ok(Self { proc, out })
    }

    pub fn send(&self, v: Value) {
        let _ = self.out.send(v);
    }

    pub fn pid(&self) -> i32 {
        self.proc.pid()
    }
}

/// App mở từ Finder hay menu chỉ có PATH tối thiểu, nên thêm các chỗ cài công cụ quen thuộc.
pub fn search_path() -> std::ffi::OsString {
    let home = crate::os::home();
    let mut out: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let mut more: Vec<PathBuf> = [".cargo/bin", "go/bin", ".local/bin", ".bun/bin"].iter().map(|d| home.join(d)).collect();
    if cfg!(windows) {
        more.push(home.join("AppData/Roaming/npm"));
    } else {
        more.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/local/go/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    }
    for d in more {
        if !out.contains(&d) { out.push(d) }
    }
    // Thư mục có dấu phân cách trong tên thì bỏ cả phần thêm, dùng PATH gốc.
    std::env::join_paths(out).unwrap_or_else(|_| std::env::var_os("PATH").unwrap_or_default())
}

/// Đường dẫn đầy đủ của một chương trình trong `search_path`.
pub fn which(name: &str) -> Option<PathBuf> {
    // Trên Windows, công cụ cài bằng npm là file `.cmd`.
    let ends: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat"] } else { &[""] };
    std::env::split_paths(&search_path()).filter(|p| p.is_absolute()).flat_map(|p| ends.iter().map(move |e| p.join(format!("{name}{e}")))).find(|p| crate::os::runnable(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames() {
        let mut r = "Content-Length: 7\r\nX: y\r\n\r\n{\"a\":1}Content-Length: 2\r\n\r\n{}".as_bytes();
        assert_eq!(read(&mut r).unwrap().unwrap()["a"], 1);
        assert_eq!(read(&mut r).unwrap().unwrap(), serde_json::json!({}));
        assert!(read(&mut r).unwrap().is_none());
        assert!(read(&mut "Content-Length: 99999999999\r\n\r\n".as_bytes()).is_err());
    }
}
