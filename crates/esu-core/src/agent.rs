//! Chạy Claude Code gốc như tiến trình con, nói chuyện bằng stream-json.
//! IDE không đọc hay lưu token: mỗi dự án chỉ khác nhau ở `CLAUDE_CONFIG_DIR`.
use crate::account::Profile;
use crate::process::Managed;
use crate::touch::{self, Touch};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{ChildStdin, Stdio};
use std::sync::mpsc::Sender;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Started { session: String, model: String },
    /// Phần chữ đang gõ dở.
    Delta(String),
    /// Một khối trả lời hoàn chỉnh, thay cho các `Delta` trước nó.
    Text(String),
    Thinking(String),
    /// Câu của người dùng đã vào phiên; `uuid` là mốc để quay lại.
    User { uuid: String },
    /// Tin trả lời của Claude, giữ `uuid` để cắt hội thoại tại đó.
    Reply { uuid: String },
    /// `about`: một dòng nói bước này làm gì, nếu công cụ có.
    Tool { id: String, name: String, detail: String, about: String, touches: Vec<Touch> },
    /// `lines`: số dòng của kết quả trước khi cắt bớt.
    ToolResult { id: String, text: String, error: bool, lines: usize, touches: Vec<Touch> },
    /// `always`: các quy tắc Claude Code đề nghị lưu cho dự án này.
    /// `agent` rỗng khi chính Claude hỏi.
    Permission { id: String, agent: String, tool: String, detail: String, input: Value, always: Value },
    /// Trả lời của một lệnh gửi bằng `control`.
    Control { id: String, result: Result<Value, String> },
    Mode(String),
    Compacted,
    Done { error: Option<String>, cost: f64 },
    Exited { detail: String },
    /// Claude vừa sinh một agent, hoặc gọi tiếp agent cũ.
    Task(Task),
    /// Việc agent đang làm, một dòng.
    TaskNow { id: String, text: String },
    TaskState { id: String, state: TaskState },
    /// Lời và các bước của agent; `call` là lần gọi công cụ đã sinh ra nó.
    Sub { id: String, call: String, events: Vec<Event> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: String,
    pub call: String,
    /// Agent đã sinh ra nó; rỗng khi chính Claude sinh ra.
    pub parent: String,
    /// Loại agent, vd. `Explore`.
    pub kind: String,
    pub about: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    Running,
    Done,
    Failed,
    Stopped,
}

fn task_state(s: &Value) -> Option<TaskState> {
    Some(match s.as_str()? {
        "running" => TaskState::Running,
        "completed" => TaskState::Done,
        "failed" => TaskState::Failed,
        "killed" | "stopped" | "cancelled" => TaskState::Stopped,
        _ => return None,
    })
}

pub struct Agent {
    proc: Managed,
    stdin: ChildStdin,
}

pub struct Options<'a> {
    pub binary: &'a Path,
    pub root: &'a Path,
    pub profile: &'a Profile,
    pub resume: Option<&'a str>,
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub mode: Option<&'a str>,
    /// Cắt hội thoại sau tin này rồi tách thành phiên mới.
    pub rewind_to: Option<&'a str>,
    /// Chép `resume` thành phiên mới, phiên cũ giữ nguyên.
    pub fork: bool,
    pub extra: &'a [&'a str],
    /// Biến môi trường riêng của dự án.
    pub env: Vec<(String, String)>,
}

impl Agent {
    pub fn start(o: Options, tx: Sender<Event>) -> Result<Self> {
        let mut cmd = crate::os::command(o.binary);
        cmd.args(["--print", "--verbose", "--include-partial-messages"])
            .args(["--input-format", "stream-json", "--output-format", "stream-json"])
            .args(["--permission-prompt-tool", "stdio"]);
        if let Some(id) = o.resume {
            cmd.args(["--resume", id]);
            if let Some(at) = o.rewind_to {
                cmd.args(["--resume-session-at", at]);
            }
            if o.fork || o.rewind_to.is_some() {
                cmd.arg("--fork-session");
            }
        }
        for (flag, v) in [("--model", o.model), ("--effort", o.effort), ("--permission-mode", o.mode)] {
            if let Some(v) = v {
                cmd.args([flag, v]);
            }
        }
        cmd.arg("--replay-user-messages");
        cmd.args(o.extra);
        // Biến của một phiên Claude Code khác (vd. khi IDE được mở từ đó) không
        // được lọt sang phiên này.
        for (k, _) in std::env::vars_os() {
            if k.to_str().is_some_and(|k| k == "CLAUDECODE" || k.starts_with("CLAUDE_")) {
                cmd.env_remove(k);
            }
        }
        // Giữ bản cũ của file Claude sửa, để lệnh quay lại khôi phục được.
        cmd.env("CLAUDE_CODE_ENABLE_SDK_FILE_CHECKPOINTING", "true").env("CLAUDE_CONFIG_DIR", &o.profile.config_dir).envs(o.env)
            .current_dir(o.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut proc = Managed::spawn(&mut cmd).context("Không chạy được Claude Code")?;
        let stdin = proc.child.stdin.take().context("stdin")?;
        let stdout = proc.child.stdout.take().context("stdout")?;
        let stderr = proc.child.stderr.take().context("stderr")?;
        let err = std::thread::spawn(move || {
            // Chỉ giữ đoạn đầu để báo lỗi, phần còn lại đọc bỏ cho khỏi nghẽn ống.
            let mut r = BufReader::new(stderr);
            let mut head = vec![];
            let _ = r.by_ref().take(4096).read_to_end(&mut head);
            let _ = std::io::copy(&mut r, &mut std::io::sink());
            String::from_utf8_lossy(&head).trim().to_string()
        });
        std::thread::Builder::new().name("claude-out".into()).spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                for e in parse(&v) {
                    if tx.send(e).is_err() {
                        return;
                    }
                }
            }
            let _ = tx.send(Event::Exited { detail: err.join().unwrap_or_default() });
        })?;
        Ok(Self { proc, stdin })
    }

    pub fn pid(&self) -> i32 {
        self.proc.pid()
    }

    fn write(&mut self, v: &Value) -> Result<()> {
        writeln!(self.stdin, "{v}")?;
        self.stdin.flush().map_err(Into::into)
    }

    pub fn send(&mut self, text: &str) -> Result<()> {
        self.send_blocks(json!(text))
    }

    /// `content` là chữ, hoặc danh sách khối chữ, ảnh, PDF.
    pub fn send_blocks(&mut self, content: Value) -> Result<()> {
        self.write(&json!({"type":"user","message":{"role":"user","content":content}}))
    }

    pub fn control(&mut self, id: &str, request: Value) -> Result<()> {
        self.write(&json!({"type":"control_request","request_id":id,"request":request}))
    }

    pub fn answer(&mut self, id: &str, input: Value, allow: bool, always: Option<&Value>) -> Result<()> {
        let r = if allow {
            let mut r = json!({"behavior":"allow","updatedInput":input});
            if let Some(a) = always {
                r["updatedPermissions"] = a.clone();
            }
            r
        } else {
            json!({"behavior":"deny","message":"Người dùng từ chối trong Esu IDE"})
        };
        self.write(&json!({"type":"control_response","response":{"subtype":"success","request_id":id,"response":r}}))
    }

    pub fn interrupt(&mut self) -> Result<()> {
        self.control("stop", json!({"subtype":"interrupt"}))
    }
}

/// Mọi thứ sắp được cho phép, không lược bớt: người dùng quyết định dựa trên đúng chữ này.
fn request(input: &Value) -> String {
    let Some(map) = input.as_object() else { return if input.is_null() { String::new() } else { input.to_string() } };
    let lines = |sign: &str, v: &Value| {
        let s = v.as_str().map(str::to_string).unwrap_or_else(|| serde_json::to_string_pretty(v).unwrap_or_default());
        s.lines().map(|l| format!("{sign}{l}\n")).collect::<String>()
    };
    let mut out = String::new();
    for k in ["command", "file_path", "path", "url"] {
        if let Some(v) = map.get(k) {
            out += &lines("", v);
        }
    }
    for (k, sign) in [("old_string", "- "), ("new_string", "+ "), ("content", "+ ")] {
        if let Some(v) = map.get(k) {
            out += &lines(sign, v);
        }
    }
    for (k, v) in map {
        if !["command", "file_path", "path", "url", "old_string", "new_string", "content"].contains(&k.as_str()) {
            out += &format!("{k}: {}", lines("", v));
        }
    }
    out.trim_end().into()
}

/// Khối ảnh hoặc PDF để đính kèm; `None` nếu là loại khác.
pub fn attachment(bytes: &[u8], name: &str) -> Option<Value> {
    let kind = match bytes {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => "image/webp",
        [b'%', b'P', b'D', b'F', ..] => "application/pdf",
        _ => return None,
    };
    let source = json!({"type":"base64","media_type":kind,"data":base64(bytes)});
    Some(if kind == "application/pdf" { json!({"type":"document","title":name,"source":source}) } else { json!({"type":"image","source":source}) })
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            s.push(if i <= c.len() { A[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

fn about(input: &Value) -> String {
    ["description", "pattern", "query", "url", "skill"].iter().find_map(|k| input[*k].as_str()).and_then(|s| s.lines().next()).unwrap_or("").chars().take(200).collect()
}

fn result_text(v: &Value) -> (String, usize) {
    let s = match v {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|b| b["text"].as_str()).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    };
    // Bản đầy đủ nằm trong lịch sử của Claude Code; ở đây chỉ để xem nhanh.
    let lines = s.lines().count();
    (if s.chars().count() > 8000 { format!("{}\n…", s.chars().take(8000).collect::<String>()) } else { s }, lines)
}

/// Dùng chung cho luồng trực tiếp và file lịch sử.
pub fn parse(v: &Value) -> Vec<Event> {
    // Tin của agent con không thuộc hội thoại chính.
    if let (Some(call), Some("assistant" | "user")) = (v["parent_tool_use_id"].as_str(), v["type"].as_str()) {
        let events = steps(v);
        return if events.is_empty() { vec![] } else { vec![Event::Sub { id: v["agent_id"].as_str().unwrap_or_default().into(), call: call.into(), events }] };
    }
    if v["parent_tool_use_id"].is_string() || v["isSidechain"] == true {
        return vec![];
    }
    body(v)
}

/// Lời và các bước trong một dòng của agent con.
pub fn steps(v: &Value) -> Vec<Event> {
    body(v).into_iter().filter(|e| matches!(e, Event::Text(_) | Event::Thinking(_) | Event::Tool { .. } | Event::ToolResult { .. })).collect()
}

fn body(v: &Value) -> Vec<Event> {
    let s = |v: &Value| v.as_str().unwrap_or_default().to_string();
    match v["type"].as_str() {
        Some("system") => match v["subtype"].as_str() {
            Some("init") => vec![Event::Started { session: s(&v["session_id"]), model: s(&v["model"]) }],
            Some("status") if v["permissionMode"].is_string() => vec![Event::Mode(s(&v["permissionMode"]))],
            Some("compact_boundary") => vec![Event::Compacted],
            // Lệnh chạy nền cũng là "task"; ở đây chỉ lấy agent.
            Some("task_started") if v["task_type"].as_str().is_none_or(|t| ["agent", "teammate", "workflow"].iter().any(|k| t.contains(k))) => vec![Event::Task(Task {
                id: s(&v["task_id"]), call: s(&v["tool_use_id"]), parent: s(&v["parent_task_id"]), kind: s(&v["subagent_type"]), about: s(&v["description"]),
            })],
            Some("task_progress") => vec![Event::TaskNow { id: s(&v["task_id"]), text: s(&v["description"]) }],
            Some("task_updated") => task_state(&v["patch"]["status"]).map(|state| Event::TaskState { id: s(&v["task_id"]), state }).into_iter().collect(),
            Some("task_notification") => task_state(&v["status"]).map(|state| Event::TaskState { id: s(&v["task_id"]), state }).into_iter().collect(),
            _ => vec![],
        },
        Some("stream_event") => match v["event"]["delta"]["text"].as_str() {
            Some(t) => vec![Event::Delta(t.into())],
            None => vec![],
        },
        Some("assistant") => {
            let mut out: Vec<_> = v["message"]["content"].as_array().into_iter().flatten().filter_map(|b| match b["type"].as_str() {
                Some("text") => Some(Event::Text(s(&b["text"]))),
                Some("thinking") => Some(Event::Thinking(s(&b["thinking"]))).filter(|_| b["thinking"].as_str().is_some_and(|t| !t.trim().is_empty())),
                Some("tool_use") => Some(Event::Tool { id: s(&b["id"]), name: s(&b["name"]), detail: request(&b["input"]), about: about(&b["input"]), touches: touch::planned(&b["input"]) }),
                _ => None,
            }).collect();
            if v["uuid"].is_string() {
                out.push(Event::Reply { uuid: s(&v["uuid"]) });
            }
            out
        }
        Some("user") => {
            let results: Vec<_> = v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result")
                .map(|b| {
                    let (text, lines) = result_text(&b["content"]);
                    // Luồng trực tiếp và file lịch sử viết tên khoá khác nhau.
                    let more = if v["tool_use_result"].is_null() { &v["toolUseResult"] } else { &v["tool_use_result"] };
                    Event::ToolResult { id: s(&b["tool_use_id"]), text, error: b["is_error"] == true, lines, touches: touch::done(more) }
                }).collect();
            if results.is_empty() && v["uuid"].is_string() && v["isMeta"] != true && v["isSynthetic"] != true { vec![Event::User { uuid: s(&v["uuid"]) }] } else { results }
        }
        Some("control_request") if v["request"]["subtype"] == "can_use_tool" => {
            let r = &v["request"];
            vec![Event::Permission {
                id: s(&v["request_id"]),
                agent: s(&r["agent_id"]),
                tool: s(&r["tool_name"]),
                detail: request(&r["input"]),
                input: r["input"].clone(),
                // Chỉ nhận quy tắc lưu cho riêng dự án này, không cho đổi thiết lập chung.
                always: Value::Array(r["permission_suggestions"].as_array().into_iter().flatten().filter(|p| p["destination"] == "localSettings").cloned().collect()),
            }]
        }
        Some("control_response") => {
            let r = &v["response"];
            let result = if r["subtype"] == "success" { Ok(r["response"].clone()) } else { Err(s(&r["error"])) };
            vec![Event::Control { id: s(&r["request_id"]), result }]
        }
        Some("result") => vec![Event::Done {
            error: (v["is_error"] == true).then(|| {
                let e = v["errors"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n");
                if e.is_empty() { v["result"].as_str().unwrap_or("Claude Code báo lỗi").to_string() } else { e }
            }),
            cost: v["total_cost_usd"].as_f64().unwrap_or(0.),
        }],
        _ => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permission_shows_everything() {
        let v = serde_json::json!({"file_path": "/a", "old_string": "x\ny", "new_string": "z", "replace_all": true});
        assert_eq!(request(&v), "/a\n- x\n- y\n+ z\nreplace_all: true");
        let v = serde_json::json!({"command": "rm a", "description": "xem file", "dangerouslyDisableSandbox": true});
        let s = request(&v);
        assert!(s.starts_with("rm a\n") && s.contains("dangerouslyDisableSandbox: true"), "{s}");
    }

    #[test]
    fn parses_stream() {
        let p = |t: &str| parse(&serde_json::from_str(t).unwrap());
        assert_eq!(
            p(r#"{"type":"assistant","message":{"content":[{"type":"text","text":"chào"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#),
            [Event::Text("chào".into()), Event::Tool { id: "t1".into(), name: "Bash".into(), detail: "ls".into(), about: String::new(), touches: vec![] }]
        );
        assert_eq!(p(r#"{"type":"assistant","parent_tool_use_id":"x","message":{"content":[]}}"#), []);
        assert_eq!(p(r#"{"type":"loại_mới"}"#), []);
        // Rút gọn từ luồng thật của Claude Code 2.1.357.
        assert_eq!(p(r#"{"type":"system","subtype":"task_started","task_id":"a1","tool_use_id":"t9","parent_task_id":"a0","description":"Đọc a.txt","subagent_type":"Explore","spawn_depth":1,"task_type":"local_agent"}"#),
            [Event::Task(Task { id: "a1".into(), call: "t9".into(), parent: "a0".into(), kind: "Explore".into(), about: "Đọc a.txt".into() })]);
        assert_eq!(p(r#"{"type":"system","subtype":"task_started","task_id":"b1","task_type":"local_bash"}"#), []);
        assert_eq!(p(r#"{"type":"system","subtype":"task_updated","task_id":"a1","patch":{"status":"completed","end_time":1}}"#), [Event::TaskState { id: "a1".into(), state: TaskState::Done }]);
        assert_eq!(p(r#"{"type":"system","subtype":"task_updated","task_id":"a1","patch":{"is_backgrounded":true}}"#), []);
        assert_eq!(p(r#"{"type":"assistant","uuid":"u","parent_tool_use_id":"t9","agent_id":"a1","message":{"content":[{"type":"text","text":"x"}]}}"#),
            [Event::Sub { id: "a1".into(), call: "t9".into(), events: vec![Event::Text("x".into())] }]);
        assert_eq!(p(r#"{"type":"stream_event","parent_tool_use_id":"t9","event":{"delta":{"text":"x"}}}"#), []);
        assert_eq!(p(r#"{"type":"result","is_error":true,"result":"hết hạn mức"}"#), [Event::Done { error: Some("hết hạn mức".into()), cost: 0. }]);
        assert_eq!(p(r#"{"type":"user","uuid":"u","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"a"}]}]}}"#), [Event::ToolResult { id: "t1".into(), text: "a".into(), error: false, lines: 1, touches: vec![] }]);
        assert_eq!(p(r#"{"type":"user","uuid":"u","message":{"content":"chào"}}"#), [Event::User { uuid: "u".into() }]);
        let e = p(r#"{"type":"control_request","request_id":"r","request":{"subtype":"can_use_tool","agent_id":"a1","tool_name":"Bash","input":{"command":"ls"},"permission_suggestions":[{"type":"addRules","destination":"localSettings"},{"type":"addRules","destination":"userSettings"}]}}"#);
        assert!(matches!(&e[0], Event::Permission { always, agent, .. } if agent == "a1" && always.as_array().unwrap().len() == 1));
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foob", "Zm9vYg==")] {
            assert_eq!(base64(a.as_bytes()), b);
        }
    }

    /// Gọi thật, tốn một ít hạn mức: ESU_LIVE=1 cargo test live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn live_accounts_in_parallel() {
        use std::time::{Duration, Instant};
        let home = std::path::PathBuf::from(std::env::var("HOME").unwrap());
        let bin = home.join(".local/bin/claude");
        let profiles = crate::account::discover(&home);
        assert!(profiles.len() >= 2, "cần ít nhất 2 profile");
        let runs: Vec<_> = profiles
            .into_iter()
            .map(|p| {
                let bin = bin.clone();
                std::thread::spawn(move || {
                    let dir = crate::files::test_dir("live");
                    let (tx, rx) = std::sync::mpsc::channel();
                    let mut a = Agent::start(
                        Options { binary: &bin, root: &dir, profile: &p, resume: None, model: Some("haiku"), effort: None, mode: None, rewind_to: None, fork: false, extra: &["--strict-mcp-config", "--setting-sources", ""], env: vec![] },
                        tx,
                    )
                    .unwrap();
                    a.send("Dùng công cụ Bash chạy đúng lệnh: touch esu_ok && echo xong. Sau đó trả lời đúng một từ: OK").unwrap();
                    let (mut asked, mut text, mut peak) = (false, String::new(), 0);
                    let end = Instant::now() + Duration::from_secs(80);
                    let error = loop {
                        let left = end.saturating_duration_since(Instant::now());
                        match rx.recv_timeout(left).expect("quá thời gian") {
                            Event::Permission { id, input, .. } => {
                                asked = true;
                                a.answer(&id, input, true, None).unwrap();
                            }
                            Event::Text(t) => text = t,
                            Event::Done { error, .. } => break error,
                            Event::Exited { detail } => break Some(detail),
                            _ => {}
                        }
                        peak = peak.max(crate::process::tree_footprint(a.pid()));
                    };
                    println!("{}: lỗi={error:?} hỏi quyền={asked} trả lời={text:?} RAM={} MB", p.name, peak >> 20);
                    (p.name, error, dir.join("esu_ok").exists())
                })
            })
            .collect();
        for r in runs {
            let (name, error, wrote) = r.join().unwrap();
            assert_eq!(error, None, "{name}");
            assert!(wrote, "{name} không chạy lệnh");
        }
    }
}
