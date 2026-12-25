//! Nối với Claude Desktop, và ổ cắm để MCP server hỏi cửa sổ đang mở.
use crate::app::*;
use crate::i18n::{t, tr};
use crate::project::*;
use esu_core::os::{UnixListener, UnixStream};
use esu_core::{desktop, mcp, os};
use gpui_kit::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Mở `ide.sock`, chỉ chủ máy đọc ghi được. Cửa sổ thứ hai không giành của cửa sổ đầu.
pub fn listen(dir: &Path, tx: async_channel::Sender<(u64, Msg)>) {
    let path = dir.join("ide.sock");
    if UnixStream::connect(&path).is_ok() {
        return;
    }
    let _ = std::fs::remove_file(&path);
    let Ok(l) = UnixListener::bind(&path) else { return };
    let _ = os::set_mode(&path, 0o600);
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let mut line = String::new();
                if BufReader::new((&s).take(64 << 10)).read_line(&mut line).is_err() {
                    return;
                }
                let Ok(v) = serde_json::from_str::<Value>(&line) else { return };
                let (back, answer) = std::sync::mpsc::channel();
                if tx.send_blocking((0, Msg::Ask(v, back))).is_err() {
                    return;
                }
                if let Ok(v) = answer.recv_timeout(Duration::from_secs(8)) {
                    let _ = writeln!(&s, "{v}");
                }
            });
        }
    });
}

fn config() -> PathBuf {
    desktop::config(&os::home())
}

pub fn status() -> desktop::Link {
    std::env::current_exe().map_or(desktop::Link::Off, |e| desktop::link(&config(), &e))
}

impl Esu {
    /// Dự án mà câu hỏi nói tới.
    pub fn asked(&self, v: &Value) -> Option<usize> {
        let root = Path::new(v["root"].as_str().unwrap_or(""));
        let real = os::canonical(root).ok();
        self.projects.iter().position(|p| p.root == root || real.as_ref() == Some(&p.root))
    }

    pub fn on_ask(&mut self, v: &Value, window: &mut Window, cx: &mut Context<Self>) -> Value {
        let Some(ix) = self.asked(v) else { return json!({"error": "Dự án này chưa mở trong Esu IDE"}) };
        match v["op"].as_str() {
            Some("state") => {
                let p = &self.projects[ix];
                let open = p.file().filter(|f| !mcp::secret(p.rel(&f.path))).map(|f| {
                    let e = f.editor.read(cx);
                    json!({"path": p.rel(&f.path), "line": e.cursor_position().line + 1, "unsaved": f.dirty, "selection": e.selected_value().chars().take(20_000).collect::<String>()})
                });
                let tabs: Vec<_> = p.tabs.iter().filter_map(|t| match t { Tab::File(f) => Some(p.rel(&f.path)), _ => None }).filter(|f| !mcp::secret(f)).collect();
                let bad: Vec<_> = p.diagnostics.iter().filter(|(f, _)| !mcp::secret(p.rel(f))).flat_map(|(f, d)| d.1.iter().map(move |d| (f, d))).take(200).map(|(f, d)| {
                    json!({"path": p.rel(f), "line": d.line + 1, "severity": match d.severity { 1 => "error", 2 => "warning", _ => "info" }, "message": d.message})
                }).collect();
                json!({"active_file": open, "open_files": tabs, "diagnostics": bad})
            }
            Some("open") => {
                let path = PathBuf::from(v["path"].as_str().unwrap_or(""));
                let inside = path.canonicalize().is_ok_and(|p| self.projects[ix].root.canonicalize().is_ok_and(|r| p.starts_with(r)));
                if !inside {
                    return json!({"error": "File nằm ngoài dự án"});
                }
                if ix != self.active {
                    self.activate(ix, window, cx);
                }
                let line = v["line"].as_u64().unwrap_or(1).max(1) as u32 - 1;
                self.open(&path, Some((line, 0)), None, window, cx);
                json!({"opened": true})
            }
            Some("sim") if v["open"] == true => {
                if ix != self.active { self.activate(ix, window, cx) }
                let want = serde_json::from_value(v["want"].clone()).ok();
                match self.simulator(window, cx) { Some(s) => s.update(cx, |s, cx| s.wanted(true, want, window, cx)), None => json!({"error": "Không mở được tab Simulator"}) }
            }
            Some(op @ ("sim" | "sim_step" | "sim_report")) => {
                let Some(s) = self.projects[ix].tabs.iter().find_map(|t| if let Tab::Sim(s) = t { Some(s.clone()) } else { None }) else { return json!({"state": "missing", "note": "Tab Simulator đã đóng"}) };
                s.update(cx, |s, cx| match op {
                    "sim_step" => { s.step(v, window, cx); json!({}) }
                    "sim_report" => { s.reported(v, cx); json!({}) }
                    _ => s.wanted(false, None, window, cx),
                })
            }
            _ => json!({"error": "Không hiểu yêu cầu"}),
        }
    }

    pub fn link_desktop(&mut self, on: bool, cx: &mut Context<Self>) {
        let r = std::env::current_exe().map_err(Into::into).and_then(|e| desktop::set(&config(), on.then_some(&*e)));
        self.desktop = status();
        match r {
            Ok(()) if on => self.say(t("Đã nối. Hãy thoát hẳn Claude Desktop rồi mở lại, và bật chia sẻ cho những dự án bạn chọn."), false, cx),
            Ok(()) => self.say(t("Đã ngắt khỏi Claude Desktop"), false, cx),
            Err(e) => self.say(format!("{e:#}"), true, cx),
        }
    }

    pub fn share(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(p) = self.projects.get_mut(ix) {
            p.saved.shared = !p.saved.shared;
            self.persist(cx);
            cx.notify();
        }
    }

    /// Chuyển phiên đang mở sang Claude Desktop. Hai nơi không được cùng ghi một phiên.
    pub fn open_in_desktop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.projects.get_mut(self.active) else { return };
        let (Some(s), Some(a), Some(bin)) = (p.chat.session.clone(), p.profile.clone(), self.claude.clone()) else { return self.say(t("Chưa có phiên Claude nào"), true, cx) };
        if p.chat.working() {
            return self.say(t("Hãy đợi Claude làm xong hoặc dừng lại trước"), true, cx);
        }
        let (gone, root) = (p.chat.agent.take(), p.root.clone());
        self.job(window, cx, move || {
            drop(gone);
            let mut c = os::command(bin);
            for (k, _) in std::env::vars_os().filter(|(k, _)| k.to_str().is_some_and(|k| k == "CLAUDECODE" || k.starts_with("CLAUDE_"))) {
                c.env_remove(k);
            }
            c.args(["--desktop", "--resume", &s]).env("CLAUDE_CONFIG_DIR", a.config_dir).current_dir(root).stdin(std::process::Stdio::null()).output()
        }, |this, r, _, cx| match r {
            Ok(o) if o.status.success() => this.say(t("Đã mở phiên trong Claude Desktop"), false, cx),
            Ok(o) => {
                let e = String::from_utf8_lossy(if o.stderr.is_empty() { &o.stdout } else { &o.stderr }).trim().chars().take(300).collect::<String>();
                this.say(tr!("Không mở được Claude Desktop: {e}"), true, cx);
            }
            Err(e) => this.say(tr!("Không mở được Claude Desktop: {e}"), true, cx),
        });
    }
}
