//! Lịch sử phiên của Claude Code, đọc thẳng từ thư mục cấu hình của tài khoản.
//! Định dạng từng dòng không được công bố, nên dòng nào không hiểu thì bỏ qua.
use crate::account::Profile;
use crate::agent::{Event, Task, TaskState, parse, steps};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub modified: SystemTime,
}

pub(crate) fn dir(p: &Profile, root: &Path) -> PathBuf {
    let name: String = root.to_string_lossy().encode_utf16().map(|c| char::from_u32(c.into()).filter(char::is_ascii_alphanumeric).unwrap_or('-')).collect();
    p.config_dir.join("projects").join(name)
}

fn valid(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Phần Claude Code và trình soạn thảo tự chèn cạnh câu của người dùng.
const NOTES: [&str; 4] = ["<system-reminder>", "<ide_", "<browser_instruction>", "<task-notification>"];

/// Chữ người dùng đã gõ trong một dòng, nếu có.
fn typed(v: &Value) -> Option<String> {
    if v["type"] != "user" || v["isSidechain"] == true || v["isMeta"] == true || v["isCompactSummary"] == true {
        return None;
    }
    let c = &v["message"]["content"];
    let note = |t: &str| NOTES.iter().any(|n| t.starts_with(n));
    let s = match c.as_str() {
        Some(s) if note(s) => return None,
        Some(s) => s.to_string(),
        None => c.as_array()?.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).filter(|t| !note(t)).collect::<Vec<_>>().join("\n"),
    };
    let s = s.trim();
    // Dòng kỹ thuật của lệnh `/…` được bọc trong thẻ.
    (!s.is_empty() && !s.starts_with("<command-") && !s.starts_with("<local-command")).then(|| s.into())
}

pub fn list(p: &Profile, root: &Path, limit: usize) -> Vec<Session> {
    let mut v: Vec<_> = std::fs::read_dir(dir(p, root)).into_iter().flatten().flatten().filter_map(|e| {
        let id = e.file_name().to_str()?.strip_suffix(".jsonl")?.to_string();
        Some((e.metadata().ok()?.modified().ok()?, id, e.path()))
    }).collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.0));
    v.into_iter().filter_map(|(modified, id, path)| {
        Some(Session { id, title: title_of(&path)?, modified })
    }).take(limit).collect()
}

/// Câu người dùng đã gõ trong `limit` phiên gần nhất, kèm giờ sửa của phiên (giây Unix).
/// Chỉ đọc phần cuối mỗi phiên, vì một phiên có thể dài hàng trăm MB.
pub fn asked(p: &Profile, root: &Path, limit: usize) -> Vec<(u64, String)> {
    const TAIL: u64 = 16 << 20;
    let mut v: Vec<_> = std::fs::read_dir(dir(p, root)).into_iter().flatten().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.0));
    let mut out = vec![];
    for (at, path) in v.into_iter().take(limit) {
        let Ok(mut f) = std::fs::File::open(path) else { continue };
        let size = f.metadata().map_or(0, |m| m.len());
        if f.seek(SeekFrom::Start(size.saturating_sub(TAIL))).is_err() { continue }
        let at = at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        // Kết quả công cụ cũng là dòng "user" và thường rất dài.
        out.extend(BufReader::new(f).split(b'\n').map_while(Result::ok).filter(|l| l.len() < 64 << 10).filter_map(|l| {
            let l = std::str::from_utf8(&l).ok().filter(|l| l.contains("\"type\":\"user\"") && !l.contains("\"tool_result\""))?;
            Some((at, typed(&serde_json::from_str(l).ok()?)?))
        }));
    }
    out
}

/// Tên phiên: tên người dùng đặt, rồi tên Claude đặt, rồi câu hỏi đầu tiên.
pub fn title(p: &Profile, root: &Path, id: &str) -> Option<String> {
    valid(id).then(|| title_of(&dir(p, root).join(format!("{id}.jsonl"))))?
}

fn title_of(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let size = f.metadata().ok()?.len();
    // Claude Code ghi lại tên ở cuối file sau mỗi lượt, nên không phải đọc hết phiên dài hàng trăm MB.
    let mut tail = vec![];
    for n in [64 << 10, 2 << 20] {
        tail.clear();
        f.seek(SeekFrom::Start(size.saturating_sub(n))).ok()?;
        f.by_ref().take(n).read_to_end(&mut tail).ok()?;
        let find = |kind: &str, key: &str| tail.split(|b| *b == b'\n').rev().filter(|l| l.starts_with(b"{\"type\":\"") && l[9..].starts_with(kind.as_bytes()))
            .find_map(|l| Some(serde_json::from_slice::<Value>(l).ok()?[key].as_str()?.trim().to_string())).filter(|s| !s.is_empty());
        if let Some(t) = find("custom-title\"", "customTitle").or_else(|| find("ai-title\"", "aiTitle")) {
            return Some(short(&t));
        }
        if size <= n { break }
    }
    f.rewind().ok()?;
    BufReader::new(f).lines().map_while(Result::ok).take(80).find_map(|l| typed(&serde_json::from_str(&l).ok()?)).map(|t| short(&t))
}

/// Dòng đầu, đủ ngắn để làm tên.
pub fn short(s: &str) -> String {
    s.trim().lines().next().unwrap_or("").chars().take(120).collect()
}

/// Phiên đang bận ở một cửa sổ nào đó.
#[derive(Debug, PartialEq, Eq)]
pub struct Live {
    pub session: String,
    pub cwd: PathBuf,
    /// Đang chờ người dùng, không phải đang làm.
    pub waiting: bool,
}

/// Phiên đang mở ở bất kỳ cửa sổ nào (VS Code, terminal, IDE này) và đang bận.
/// Chỉ đọc file trạng thái `<pid>.json`; file `.key` cạnh đó là bí mật của Claude Code.
pub fn live(p: &Profile) -> Vec<Live> {
    std::fs::read_dir(p.config_dir.join("sessions")).into_iter().flatten().flatten().filter_map(|e| {
        let pid: i32 = e.file_name().to_str()?.strip_suffix(".json")?.parse().ok()?;
        let v: Value = serde_json::from_slice(&std::fs::read(e.path()).ok()?).ok()?;
        let status = v["status"].as_str().filter(|s| *s != "idle")?;
        // File còn sót lại khi tiến trình bị tắt ngang.
        crate::process::alive(pid).then(|| Some(Live { session: v["sessionId"].as_str()?.into(), cwd: v["cwd"].as_str().unwrap_or("").into(), waiting: status != "busy" }))?
    }).collect()
}

/// Câu hỏi của người dùng kèm mốc, hoặc sự kiện của Claude.
#[derive(Debug)]
pub enum Line {
    User { uuid: String, text: String },
    Event(Event),
}

/// Đọc lại hội thoại, giữ `limit` mục cuối.
pub fn load(p: &Profile, root: &Path, id: &str, limit: usize) -> Vec<Line> {
    if !valid(id) {
        return vec![];
    }
    let Ok(f) = std::fs::File::open(dir(p, root).join(format!("{id}.jsonl"))) else { return vec![] };
    let mut out = std::collections::VecDeque::new();
    for l in BufReader::new(f).lines().map_while(Result::ok) {
        // Phần lớn dung lượng là dòng kỹ thuật: bỏ trước khi phân tích JSON.
        if !l.contains("\"type\":\"user\"") && !l.contains("\"type\":\"assistant\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&l) else { continue };
        let uuid = v["uuid"].as_str().unwrap_or("").to_string();
        match typed(&v) {
            Some(text) => out.push_back(Line::User { uuid, text }),
            None if v["type"] == "user" || v["type"] == "assistant" => out.extend(parse(&v).into_iter().filter(|e| !matches!(e, Event::User { .. })).map(Line::Event)),
            None => {}
        }
        while out.len() > limit {
            out.pop_front();
        }
    }
    out.into()
}

/// Một agent mà phiên đã sinh ra.
#[derive(Clone, Debug)]
pub struct Spawned {
    pub task: Task,
    pub state: TaskState,
    pub took: Duration,
}

/// Các agent của một phiên, cũ trước, giữ `limit` agent cuối.
pub fn agents(p: &Profile, root: &Path, session: &str, limit: usize) -> Vec<Spawned> {
    if !valid(session) { return vec![] }
    let mut all: Vec<_> = std::fs::read_dir(dir(p, root).join(session).join("subagents")).into_iter().flatten().flatten().filter_map(|e| {
        let id = e.file_name().to_str()?.strip_prefix("agent-")?.strip_suffix(".meta.json")?.to_string();
        let log = std::fs::metadata(e.path().with_file_name(format!("agent-{id}.jsonl"))).ok()?;
        let (from, to) = (log.created().or(log.modified()).ok()?, log.modified().ok()?);
        Some((from, to.duration_since(from).unwrap_or_default(), id, e.path()))
    }).collect();
    all.sort_by_key(|x| x.0);
    let skip = all.len().saturating_sub(limit);
    all.into_iter().skip(skip).filter_map(|(_, took, id, path)| {
        let v: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let task = Task { id, call: s("toolUseId"), parent: s("parentAgentId"), kind: s("agentType"), about: s("description") };
        Some(Spawned { task, state: if v["finished"] == true { TaskState::Done } else { TaskState::Stopped }, took })
    }).collect()
}

/// Các bước của một agent, giữ `limit` mục cuối.
pub fn agent_log(p: &Profile, root: &Path, session: &str, agent: &str, limit: usize) -> Vec<Event> {
    if !valid(session) || !valid(agent) { return vec![] }
    let Ok(f) = std::fs::File::open(dir(p, root).join(session).join("subagents").join(format!("agent-{agent}.jsonl"))) else { return vec![] };
    let mut out = std::collections::VecDeque::new();
    for l in BufReader::new(f).lines().map_while(Result::ok).filter(|l| l.contains("\"type\":\"user\"") || l.contains("\"type\":\"assistant\"")) {
        if let Ok(v) = serde_json::from_str::<Value>(&l) && v["isMeta"] != true { out.extend(steps(&v)) }
        while out.len() > limit { out.pop_front(); }
    }
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_history() {
        let c = crate::files::test_dir("sessions");
        let p = Profile { name: "t".into(), config_dir: c.clone() };
        let root = Path::new("/a/dự.án");
        let d = c.join("projects/-a-d---n");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("s-1.jsonl"), concat!(
            r#"{"type":"lạ","x":1}"#, "\n", "hỏng\n",
            r#"{"type":"user","uuid":"u1","message":{"content":"Câu đầu\nhai"}}"#, "\n",
            r#"{"type":"assistant","uuid":"a1","message":{"content":[{"type":"text","text":"Đáp"},{"type":"tool_use","id":"t","name":"Read","input":{"file_path":"a"}}]}}"#, "\n",
            r#"{"type":"user","uuid":"u2","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":"nội dung"}]}}"#, "\n",
        )).unwrap();
        assert_eq!(list(&p, root, 10)[0].title, "Câu đầu");
        let l = load(&p, root, "s-1", 100);
        assert!(matches!(&l[0], Line::User { uuid, text } if uuid == "u1" && text == "Câu đầu\nhai"));
        assert!(matches!(&l[4], Line::Event(Event::ToolResult { text, .. }) if text == "nội dung"), "{l:?}");
        assert!(load(&p, root, "../s-1", 100).is_empty());

        // Tên nằm sau rất nhiều dữ liệu; tên người dùng đặt thắng tên Claude đặt.
        let big = format!(r#"{{"type":"api-request-blob","x":"{}"}}"#, "a".repeat(100_000));
        let ai = r#"{"type":"ai-title","aiTitle":"Claude đặt"}"#;
        std::fs::write(d.join("s-2.jsonl"), [ai, &big, ""].join("\n")).unwrap();
        assert_eq!(title(&p, root, "s-2").unwrap(), "Claude đặt");
        std::fs::write(d.join("s-2.jsonl"), [r#"{"type":"custom-title","customTitle":"Tôi đặt"}"#, ai, ""].join("\n")).unwrap();
        assert_eq!(title(&p, root, "s-2").unwrap(), "Tôi đặt");
        // Phần tự chèn và bản tóm tắt sau khi nén không phải câu của người dùng.
        std::fs::write(d.join("s-3.jsonl"), concat!(
            r#"{"type":"user","isCompactSummary":true,"message":{"content":"This session is being continued"}}"#, "\n",
            r#"{"type":"user","message":{"content":"<task-notification>\n<task-id>a</task-id></task-notification>"}}"#, "\n",
            r#"{"type":"user","message":{"content":[{"type":"text","text":"<browser_instruction># x</browser_instruction>"},{"type":"text","text":"Câu thật"}]}}"#, "\n",
        )).unwrap();
        assert_eq!(title(&p, root, "s-3").unwrap(), "Câu thật");

        let sub = d.join("s-1/subagents");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("agent-a1.meta.json"), r#"{"agentType":"Explore","description":"Tìm","toolUseId":"t","parentAgentId":"a0","spawnDepth":1,"finished":true}"#).unwrap();
        std::fs::write(sub.join("agent-a1.jsonl"), concat!(
            r#"{"type":"user","isSidechain":true,"message":{"content":"việc"}}"#, "\n",
            r#"{"type":"assistant","isSidechain":true,"uuid":"x","message":{"content":[{"type":"text","text":"xong"}]}}"#, "\n",
        )).unwrap();
        let a = agents(&p, root, "s-1", 10);
        assert_eq!((a.len(), a[0].task.about.as_str(), a[0].task.parent.as_str(), a[0].state), (1, "Tìm", "a0", TaskState::Done));
        assert_eq!(agent_log(&p, root, "s-1", "a1", 10), [Event::Text("xong".into())]);
        assert!(agent_log(&p, root, "s-1", "../a1", 10).is_empty());

        std::fs::create_dir_all(c.join("sessions")).unwrap();
        let me = std::process::id();
        for (f, s) in [(format!("{me}.json"), r#"{"sessionId":"s-1","cwd":"/x","status":"busy"}"#), ("999999.json".into(), r#"{"sessionId":"s-2","status":"busy"}"#), (format!("{me}.x.key"), "{}")] {
            std::fs::write(c.join("sessions").join(f), s).unwrap();
        }
        assert_eq!(live(&p), [Live { session: "s-1".into(), cwd: "/x".into(), waiting: false }]);
    }
}
