//! Chỗ trong file mà một bước của Claude đã đọc hoặc sửa.
use serde_json::Value;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Touch {
    /// Như Claude ghi; có thể tính từ thư mục dự án.
    pub path: PathBuf,
    /// Dòng đầu và dòng cuối, đếm từ 1. `from` là 0 khi chưa biết; `to` là 0 khi là cả file.
    pub from: u32,
    pub to: u32,
    pub added: u32,
    pub removed: u32,
    /// Nội dung ở đó. File còn bị sửa tiếp sau bước này, nên tìm theo chữ rồi mới tới số dòng.
    text: String,
}

const KEEP: usize = 2000;

fn clip(s: &str) -> String {
    if s.len() <= KEEP {
        return s.into();
    }
    let mut end = KEEP;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..s[..end].rfind('\n').unwrap_or(end)].into()
}

fn number(v: &Value) -> u32 {
    v.as_u64().and_then(|n| n.try_into().ok()).unwrap_or(0)
}

/// Chỗ Claude sắp đụng tới, đoán từ tham số của công cụ.
pub fn planned(input: &Value) -> Vec<Touch> {
    let Some(path) = ["file_path", "notebook_path"].iter().find_map(|k| input[*k].as_str()).filter(|p| !p.is_empty()) else { return vec![] };
    let at = |text: &str| Touch { path: path.into(), text: clip(text), ..Default::default() };
    if let Some(edits) = input["edits"].as_array().filter(|e| !e.is_empty()) {
        return edits.iter().map(|e| at(e["old_string"].as_str().unwrap_or(""))).collect();
    }
    let (from, limit) = (number(&input["offset"]), number(&input["limit"]));
    vec![Touch { from, to: if from > 0 && limit > 0 { from.saturating_add(limit - 1) } else { 0 }, ..at(input["old_string"].as_str().unwrap_or("")) }]
}

fn hunks(path: &str, list: &Value, out: &mut Vec<Touch>) {
    for h in list.as_array().into_iter().flatten() {
        // Mỗi đoạn có vài dòng ngữ cảnh ở hai đầu: bỏ ra để chỉ đúng dòng đã đổi.
        let (mut line, mut t) = (number(&h["newStart"]).max(1), Touch { path: path.into(), ..Default::default() });
        let mut text = String::new();
        for l in h["lines"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            match l.as_bytes().first() {
                Some(b'+') => {
                    if t.from == 0 { t.from = line }
                    // Chỉ giữ đoạn thêm liền nhau đầu tiên, để còn tìm được nguyên văn trong file.
                    if t.added == 0 || line == t.from + t.added {
                        text.push_str(&l[1..]);
                        text.push('\n');
                    }
                    (t.to, t.added) = (line, t.added + 1);
                    line += 1;
                }
                Some(b'-') => {
                    if t.from == 0 { t.from = line }
                    t.to = t.to.max(t.from);
                    t.removed += 1;
                }
                Some(b'\\') => {}
                _ => line += 1,
            }
        }
        if t.from > 0 {
            t.text = clip(text.trim_end_matches('\n'));
            out.push(t);
        }
    }
}

/// Chỗ Claude đã đụng tới, theo kết quả của công cụ.
pub fn done(result: &Value) -> Vec<Touch> {
    let mut out = vec![];
    if let Some(path) = result["filePath"].as_str() {
        hunks(path, &result["structuredPatch"], &mut out);
        if out.is_empty() {
            let added = result["content"].as_str().map_or(0, |c| c.lines().count() as u32);
            out.push(Touch { path: path.into(), from: 1, added, ..Default::default() });
        }
    } else if let Some(path) = result["file"]["filePath"].as_str() {
        let f = &result["file"];
        let (from, n) = (number(&f["startLine"]).max(1), number(&f["numLines"]));
        let part = n > 0 && n < number(&f["totalLines"]);
        out.push(Touch { path: path.into(), from, to: if part { from + n - 1 } else { 0 }, ..Default::default() });
    }
    // Lệnh trong terminal cũng có thể sửa file.
    for f in result["bashEditDiff"]["files"].as_array().into_iter().flatten() {
        if let Some(path) = f["filePath"].as_str() {
            hunks(path, &f["hunks"], &mut out);
        }
    }
    out
}

/// Vị trí của `t` trong nội dung hiện tại: dòng đầu và cuối, đếm từ 0. `None` nếu là cả file.
pub fn locate(text: &str, t: &Touch) -> Option<(u32, u32)> {
    let last = text.lines().count().saturating_sub(1) as u32;
    if !t.text.trim().is_empty() {
        let (mut line, mut seen, mut best) = (0u32, 0, None::<u32>);
        let want = t.from.saturating_sub(1);
        for (i, _) in text.match_indices(&t.text) {
            line += text[seen..i].matches('\n').count() as u32;
            seen = i;
            if best.is_none_or(|b| line.abs_diff(want) < b.abs_diff(want)) {
                best = Some(line);
            }
        }
        if let Some(b) = best {
            // Chỗ sửa có thể gồm nhiều đoạn rời; giữ đủ độ dài đã biết.
            let lines = (t.text.lines().count() as u32).max((t.to + 1).saturating_sub(t.from.max(1)));
            return Some((b, (b + lines.max(1) - 1).min(last)));
        }
    }
    let from = t.from.checked_sub(1)?;
    (t.to >= t.from).then(|| (from.min(last), (t.to - 1).min(last)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn points_at_the_changed_lines() {
        let r = json!({"filePath":"/a","structuredPatch":[
            {"newStart":2,"lines":[" hai"," ba"," bốn","-năm","+NĂM","+rưỡi"," sáu"]},
            {"newStart":20,"lines":[" x","-bỏ"," y"]}]});
        let t = done(&r);
        assert_eq!(t.iter().map(|t| (t.from, t.to, t.added, t.removed)).collect::<Vec<_>>(), [(5, 6, 2, 1), (21, 21, 0, 1)]);
        assert_eq!(locate("một\nhai\nba\nbốn\nNĂM\nrưỡi\nsáu", &t[0]), Some((4, 5)));
        // Sau đó có người chèn ba dòng ở đầu.
        assert_eq!(locate("a\nb\nc\nmột\nhai\nba\nbốn\nNĂM\nrưỡi\nsáu", &t[0]), Some((7, 8)));
        // Chữ không còn: dùng số dòng, nhưng không vượt cuối file.
        assert_eq!(locate("một\nhai", &t[0]), Some((1, 1)));
    }

    #[test]
    fn picks_the_nearest_match() {
        let t = done(&json!({"filePath":"/a","structuredPatch":[{"newStart":5,"lines":["+x"]}]}));
        assert_eq!(locate("x\n1\n2\n3\nx\n5\n6\nx", &t[0]), Some((4, 4)));
    }

    #[test]
    fn reads_writes_and_commands() {
        let read = |f: Value| done(&json!({"type":"text","file":f})).remove(0);
        let whole = read(json!({"filePath":"/a","startLine":1,"numLines":8,"totalLines":8}));
        assert_eq!(locate("a\nb", &whole), None);
        let part = read(json!({"filePath":"/a","startLine":3,"numLines":2,"totalLines":8}));
        assert_eq!((part.from, part.to), (3, 4));
        let new = done(&json!({"filePath":"/b","content":"1\n2\n","structuredPatch":[]})).remove(0);
        assert_eq!((new.from, new.added), (1, 2));
        let cmd = done(&json!({"stdout":"","bashEditDiff":{"files":[{"filePath":"/c","hunks":[{"newStart":1,"lines":["+a"]}]}]}}));
        assert_eq!((cmd[0].path.to_str(), cmd[0].from), (Some("/c"), 1));
        assert!(done(&json!("Error: x")).is_empty());
        let plan = planned(&json!({"file_path":"a.rs","old_string":"năm","new_string":"NĂM"}));
        assert_eq!(locate("một\nnăm", &plan[0]), Some((1, 1)));
        assert_eq!(planned(&json!({"file_path":"a","offset":10,"limit":5}))[0].to, 14);
        assert!(planned(&json!({"command":"ls"})).is_empty());
    }
}
