//! Lịch sử phiên của Claude Code, đọc thẳng từ thư mục cấu hình của tài khoản.
//! Định dạng từng dòng không được công bố, nên dòng nào không hiểu thì bỏ qua.
use crate::account::Profile;
use crate::agent::{Event, parse};
use serde_json::Value;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub modified: SystemTime,
}

fn dir(p: &Profile, root: &Path) -> PathBuf {
    let name: String = root.to_string_lossy().encode_utf16().map(|c| char::from_u32(c.into()).filter(char::is_ascii_alphanumeric).unwrap_or('-')).collect();
    p.config_dir.join("projects").join(name)
}

fn valid(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Chữ người dùng đã gõ trong một dòng, nếu có.
fn typed(v: &Value) -> Option<String> {
    if v["type"] != "user" || v["isSidechain"] == true || v["isMeta"] == true {
        return None;
    }
    let c = &v["message"]["content"];
    let s = match c.as_str() {
        Some(s) => s.to_string(),
        None => c.as_array()?.iter().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()).filter(|t| !t.starts_with("<system-reminder>") && !t.starts_with("<ide_")).collect::<Vec<_>>().join("\n"),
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
        // Câu đầu nằm gần đầu file; không đọc hết phiên dài hàng chục MB.
        let title = BufReader::new(std::fs::File::open(path).ok()?).lines().map_while(Result::ok).take(80).find_map(|l| typed(&serde_json::from_str(&l).ok()?))?;
        Some(Session { id, title: title.lines().next().unwrap_or("").chars().take(120).collect(), modified })
    }).take(limit).collect()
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
    }
}
