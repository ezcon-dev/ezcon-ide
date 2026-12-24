//! Client DAP: đặt điểm dừng, chạy từng bước, xem ngăn xếp và biến.
use crate::rpc::{Peer, which};
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Output(String),
    Stopped { thread: i64, reason: String },
    Continued,
    Exited,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    pub id: i64,
    pub name: String,
    pub path: Option<PathBuf>,
    /// Đếm từ 1 như DAP.
    pub line: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    pub name: String,
    pub value: String,
    /// Khác 0 thì còn mở ra xem bên trong được.
    pub reference: i64,
}

/// Cách chạy debug cho một chương trình.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub adapter: PathBuf,
    pub args: Vec<String>,
    pub config: Value,
}

const LLDB: &str = "/Applications/Xcode.app/Contents/Developer/usr/bin/lldb-dap";

/// Chọn bộ debug theo ngôn ngữ. Báo rõ thứ còn thiếu thay vì tự cài.
pub fn launch(language: &str, target: &Path, root: &Path) -> Result<Launch> {
    let find = |n: &str| which(n);
    match language {
        "rust" | "c" | "cpp" | "swift" => {
            let adapter = find("lldb-dap").or_else(|| Path::new(LLDB).exists().then(|| LLDB.into()))
                .context(if cfg!(target_os = "macos") { "Thiếu lldb-dap: chạy xcode-select --install" } else { "Thiếu lldb-dap: hãy cài LLVM" })?;
            Ok(Launch { adapter, args: vec![], config: json!({"program": target, "cwd": root}) })
        }
        "python" => {
            let adapter = find("python3").or_else(|| find("python")).context("Thiếu python3")?;
            Ok(Launch {
                adapter,
                args: vec!["-m".into(), "debugpy.adapter".into()],
                config: json!({"program": target, "cwd": root, "console": "internalConsole", "justMyCode": true}),
            })
        }
        _ => bail!("Chưa hỗ trợ debug {language}"),
    }
}

type Waiting = Arc<Mutex<HashMap<i64, Sender<Result<Value>>>>>;

pub struct Session {
    peer: Peer,
    waiting: Waiting,
    seq: std::sync::atomic::AtomicI64,
}

impl Session {
    /// Chạy ngoài luồng giao diện: chờ bộ debug sẵn sàng rồi mới trả về.
    pub fn start(l: &Launch, root: &Path, breakpoints: &[(PathBuf, Vec<u32>)], tx: Sender<Event>) -> Result<Self> {
        let waiting: Waiting = Arc::default();
        let (ready, initialized) = channel();
        let w = waiting.clone();
        let args: Vec<&str> = l.args.iter().map(String::as_str).collect();
        let peer = Peer::start(l.adapter.to_str().context("Đường dẫn")?, &args, root, move |v| {
            let Some(v) = v else {
                w.lock().unwrap().clear();
                let _ = tx.send(Event::Exited);
                return;
            };
            let b = &v["body"];
            match (v["type"].as_str(), v["event"].as_str()) {
                (Some("response"), _) => {
                    let s = v["request_seq"].as_i64().and_then(|i| w.lock().unwrap().remove(&i));
                    if let Some(s) = s {
                        let _ = s.send(if v["success"] == true {
                            Ok(b.clone())
                        } else {
                            let m = b["error"]["format"].as_str().or(v["message"].as_str()).unwrap_or("Bộ debug báo lỗi");
                            Err(anyhow::anyhow!("{m}"))
                        });
                    }
                }
                (_, Some("initialized")) => drop(ready.send(())),
                (_, Some("output")) if b["category"] != "telemetry" => {
                    let _ = tx.send(Event::Output(b["output"].as_str().unwrap_or("").into()));
                }
                (_, Some("stopped")) => {
                    let reason = b["description"].as_str().or(b["reason"].as_str()).unwrap_or("").into();
                    let _ = tx.send(Event::Stopped { thread: b["threadId"].as_i64().unwrap_or(0), reason });
                }
                (_, Some("continued")) => drop(tx.send(Event::Continued)),
                (_, Some("terminated")) => drop(tx.send(Event::Exited)),
                _ => {}
            }
        })?;
        let s = Self { peer, waiting, seq: 1.into() };
        s.call("initialize", json!({"clientID":"esu","adapterID":"esu","linesStartAt1":true,"columnsStartAt1":true,"pathFormat":"path"}))?;
        // `launch` chỉ trả lời sau `configurationDone`, nên không chờ ở đây.
        let launched = s.post("launch", l.config.clone());
        initialized.recv_timeout(Duration::from_secs(20)).context("Bộ debug không sẵn sàng")?;
        for (path, lines) in breakpoints {
            s.set_breakpoints(path, lines)?;
        }
        s.call("configurationDone", json!({}))?;
        launched.recv_timeout(Duration::from_secs(30)).context("Chương trình không khởi động")??;
        Ok(s)
    }

    fn post(&self, command: &str, arguments: Value) -> std::sync::mpsc::Receiver<Result<Value>> {
        let seq = self.seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = channel();
        self.waiting.lock().unwrap().insert(seq, tx);
        self.peer.send(json!({"seq":seq,"type":"request","command":command,"arguments":arguments}));
        rx
    }

    fn call(&self, command: &str, arguments: Value) -> Result<Value> {
        self.post(command, arguments).recv_timeout(Duration::from_secs(20)).with_context(|| format!("Bộ debug không trả lời {command}"))?
    }

    /// Trả về các dòng mà bộ debug xác nhận đặt được.
    pub fn set_breakpoints(&self, path: &Path, lines: &[u32]) -> Result<Vec<u32>> {
        let bps: Vec<_> = lines.iter().map(|l| json!({"line": l})).collect();
        let r = self.call("setBreakpoints", json!({"source":{"path":path},"breakpoints":bps}))?;
        Ok(r["breakpoints"].as_array().into_iter().flatten().filter(|b| b["verified"] == true).filter_map(|b| b["line"].as_u64()).map(|l| l as u32).collect())
    }

    /// `continue`, `next`, `stepIn`, `stepOut` hoặc `pause`.
    pub fn step(&self, command: &str, thread: i64) -> Result<()> {
        self.call(command, json!({"threadId": thread})).map(drop)
    }

    pub fn stack(&self, thread: i64) -> Result<Vec<Frame>> {
        let r = self.call("stackTrace", json!({"threadId":thread,"levels":50}))?;
        Ok(r["stackFrames"].as_array().into_iter().flatten().map(|f| Frame {
            id: f["id"].as_i64().unwrap_or(0),
            name: f["name"].as_str().unwrap_or("").into(),
            path: f["source"]["path"].as_str().map(Into::into),
            line: f["line"].as_u64().unwrap_or(0) as u32,
        }).collect())
    }

    pub fn variables(&self, reference: i64) -> Result<Vec<Variable>> {
        let r = self.call("variables", json!({"variablesReference":reference,"count":200}))?;
        Ok(r["variables"].as_array().into_iter().flatten().map(|v| Variable {
            name: v["name"].as_str().unwrap_or("").into(),
            value: v["value"].as_str().unwrap_or("").chars().take(500).collect(),
            reference: v["variablesReference"].as_i64().unwrap_or(0),
        }).collect())
    }

    /// Các nhóm biến của một khung, trừ nhóm tốn kém (vd. mọi thanh ghi).
    pub fn scopes(&self, frame: i64) -> Result<Vec<Variable>> {
        let r = self.call("scopes", json!({"frameId":frame}))?;
        Ok(r["scopes"].as_array().into_iter().flatten().filter(|s| s["expensive"] != true).map(|s| Variable {
            name: s["name"].as_str().unwrap_or("").into(),
            value: String::new(),
            reference: s["variablesReference"].as_i64().unwrap_or(0),
        }).collect())
    }

    pub fn evaluate(&self, expression: &str, frame: i64) -> Result<String> {
        let r = self.call("evaluate", json!({"expression":expression,"frameId":frame,"context":"watch"}))?;
        Ok(r["result"].as_str().unwrap_or("").into())
    }

    pub fn pid(&self) -> i32 {
        self.peer.pid()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // Chương trình đang debug phải tắt theo, không để mồ côi.
        let _ = self.post("disconnect", json!({"terminateDebuggee":true})).recv_timeout(Duration::from_secs(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// Debug thật một chương trình C bằng lldb-dap của Xcode.
    #[test]
    fn breaks_and_reads_variables() {
        if !Path::new(LLDB).exists() || which("cc").is_none() {
            return;
        }
        let d = std::env::temp_dir().join(format!("esu-dap-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let d = d.canonicalize().unwrap();
        let (src, bin) = (d.join("a.c"), d.join("a"));
        std::fs::write(&src, "#include <stdio.h>\nint main(){\n  int total = 41;\n  total++;\n  printf(\"%d\\n\", total);\n  return 0;\n}\n").unwrap();
        assert!(Command::new("cc").args(["-g", "-O0", "-o"]).arg(&bin).arg(&src).status().unwrap().success());
        let (tx, rx) = channel();
        let s = Session::start(&launch("c", &bin, &d).unwrap(), &d, &[(src.clone(), vec![5])], tx).unwrap();
        let thread = loop {
            match rx.recv_timeout(Duration::from_secs(40)).expect("không dừng ở điểm dừng") {
                Event::Stopped { thread, .. } => break thread,
                Event::Exited => panic!("chạy hết mà không dừng"),
                _ => {}
            }
        };
        let top = &s.stack(thread).unwrap()[0];
        assert_eq!((top.name.as_str(), top.line, top.path.as_deref()), ("main", 5, Some(src.as_path())));
        let locals = s.variables(s.scopes(top.id).unwrap()[0].reference).unwrap();
        assert!(locals.iter().any(|v| v.name == "total" && v.value == "42"), "{locals:?}");
        s.step("continue", thread).unwrap();
        while rx.recv_timeout(Duration::from_secs(20)).expect("không kết thúc") != Event::Exited {}
        drop(s);
        std::fs::remove_dir_all(d).unwrap();
    }
}
