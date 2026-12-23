//! Khung tin `Content-Length` dùng chung cho LSP và DAP.
use crate::process::Managed;
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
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
        let mut cmd = Command::new(program);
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

/// App mở từ Finder chỉ có PATH tối thiểu, nên thêm các chỗ cài công cụ quen thuộc.
pub fn search_path() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let mut out = std::env::var("PATH").unwrap_or_default();
    for d in [
        format!("{home}/.cargo/bin"), format!("{home}/go/bin"), format!("{home}/.local/bin"), format!("{home}/.bun/bin"),
        "/opt/homebrew/bin".into(), "/usr/local/bin".into(), "/usr/local/go/bin".into(), "/usr/bin".into(), "/bin".into(),
    ] {
        if !out.split(':').any(|p| p == d) {
            out = format!("{out}:{d}");
        }
    }
    out
}

/// Đường dẫn đầy đủ của một chương trình trong `search_path`.
pub fn which(name: &str) -> Option<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    search_path().split(':').filter(|p| !p.is_empty()).map(|p| Path::new(p).join(name)).find(|p| {
        p.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    })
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
