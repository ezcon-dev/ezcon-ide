//! Đa ngôn ngữ. Khoá là chính câu tiếng Việt trong mã nguồn; mỗi ngôn ngữ là một
//! file JSON `{"câu gốc": "bản dịch"}`, `{}` là chỗ điền. Thiếu câu nào thì dùng
//! tiếng Anh, rồi tới câu gốc.
use std::collections::HashMap;
use std::sync::RwLock;

type Dict = HashMap<&'static str, &'static str>;

const EN: &str = include_str!("../i18n/en.json");
static DICT: RwLock<Option<&'static Dict>> = RwLock::new(None);

fn parse(json: &str) -> HashMap<String, String> {
    serde_json::from_str(json).unwrap_or_default()
}

/// `extra` là file JSON của gói ngôn ngữ do extension thêm vào.
pub fn set(code: &str, extra: Option<&str>) {
    let dict = (code != "vi" || extra.is_some()).then(|| {
        let mut all = parse(EN);
        all.extend(extra.map(parse).unwrap_or_default());
        // Sống tới hết chương trình; chỉ tốn vài chục KB mỗi lần đổi ngôn ngữ.
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        &*Box::leak(Box::new(all.into_iter().map(|(k, v)| (leak(k), leak(v))).collect::<Dict>()))
    });
    *DICT.write().unwrap() = dict;
}

fn dict() -> Option<&'static Dict> {
    *DICT.read().unwrap()
}

/// Ngôn ngữ của máy: tiếng Việt nếu người dùng có chọn, còn lại là tiếng Anh.
pub fn system() -> &'static str {
    if esu_core::os::vietnamese() { "vi" } else { "en" }
}

pub fn t(s: &'static str) -> &'static str {
    dict().and_then(|d| d.get(s).copied()).unwrap_or(s)
}

/// Các đoạn chữ cố định giữa những chỗ `{…}`.
fn pieces(template: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut it = template.chars().peekable();
    while let Some(ch) = it.next() {
        match ch {
            '{' | '}' if it.peek() == Some(&ch) => {
                it.next();
                out.last_mut().unwrap().push(ch);
            }
            '{' => {
                it.by_ref().find(|c| *c == '}');
                out.push(String::new());
            }
            _ => out.last_mut().unwrap().push(ch),
        }
    }
    out
}

/// Những gì đã điền vào `template` để ra `text`.
fn holes<'a>(template: &str, text: &'a str) -> Option<Vec<&'a str>> {
    let p = pieces(template);
    let (first, rest) = p.split_first()?;
    let mut left = text.strip_prefix(first.as_str())?;
    if rest.is_empty() {
        return left.is_empty().then(Vec::new);
    }
    let mut out = vec![];
    for (i, x) in rest.iter().enumerate() {
        let at = if i + 1 == rest.len() { left.ends_with(x.as_str()).then(|| left.len() - x.len())? } else { left.find(x.as_str())? };
        out.push(&left[..at]);
        left = &left[at + x.len()..];
    }
    Some(out)
}

fn put(template: &str, args: &[impl AsRef<str>]) -> String {
    let mut out = String::new();
    for (i, p) in pieces(template).iter().enumerate() {
        if i > 0 {
            out += args.get(i - 1).map_or("", |a| a.as_ref());
        }
        out += p;
    }
    out
}

/// Dùng qua macro `tr!`: `text` là `template` đã điền.
pub fn fill(template: &str, text: String) -> String {
    let Some(to) = dict().and_then(|d| d.get(template)) else { return text };
    holes(template, &text).map_or(text.clone(), |a| put(to, &a))
}

/// Câu tạo ở phần lõi, vd. lỗi: tìm mẫu khớp. Chậm hơn `t`, chỉ dùng cho thông báo.
pub fn message(text: &str) -> String {
    let Some(d) = dict() else { return text.into() };
    if let Some(v) = d.get(text) {
        return v.to_string();
    }
    let found = d.iter().filter(|(k, _)| k.contains('{')).filter_map(|(k, v)| {
        let fixed: usize = pieces(k).iter().map(String::len).sum();
        (fixed > 5).then_some(())?;
        Some((fixed, v, holes(k, text)?))
    }).max_by_key(|x| x.0);
    match (found, text.split_once(": ")) {
        (Some((_, v, a)), _) => put(v, &a.into_iter().map(message).collect::<Vec<_>>()),
        (None, Some((a, b))) => format!("{}: {}", message(a), message(b)),
        _ => text.into(),
    }
}

/// Như `format!`, nhưng dịch phần chữ cố định.
macro_rules! tr {
    ($f:literal $($a:tt)*) => { $crate::i18n::fill($f, format!($f $($a)*)) };
}
pub(crate) use tr;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn fills_translations() {
        assert_eq!(holes("Tạo {name} ở {0:>3}!", "Tạo a ở b ở c!"), Some(vec!["a", "b ở c"]));
        assert_eq!(holes("x {}", "y 1"), None);
        assert_eq!(put("{{{}}} of {}", &["1", "2"]), "{1} of 2");
    }

    /// Mọi chuỗi trong mã nguồn, bỏ chú thích và phần test.
    fn strings(src: &str) -> Vec<String> {
        let src = ["#[cfg(test)]", "#[cfg(all(test, unix))]"].iter().fold(src, |s, t| s.split(t).next().unwrap());
        let (b, mut i, mut out) = (src.as_bytes(), 0, vec![]);
        while i < b.len() {
            match b[i] {
                b'/' if b.get(i + 1) == Some(&b'/') => while i < b.len() && b[i] != b'\n' { i += 1 },
                b'\'' if b.get(i + 1) == Some(&b'"') => i += 3,
                // `r"…"` và `r#"…"#` là mẫu regex, không phải chữ hiện ra.
                b'r' if (i == 0 || !b[i - 1].is_ascii_alphanumeric() && b[i - 1] != b'_') && (src[i + 1..].starts_with('"') || src[i + 1..].starts_with("#\"")) => {
                    let (open, end) = if b[i + 1] == b'#' { (3, "\"#") } else { (2, "\"") };
                    i += open;
                    i += src[i..].find(end).unwrap() + end.len();
                }
                b'"' => {
                    let from = i + 1;
                    i += 1;
                    while b[i] != b'"' { i += if b[i] == b'\\' { 2 } else { 1 } }
                    if let Ok(s) = serde_json::from_str::<String>(&format!("\"{}\"", &src[from..i])) { out.push(s) }
                    i += 1;
                }
                _ => i += 1,
            }
        }
        out
    }

    #[test]
    fn everything_is_translated() {
        let en = parse(EN);
        assert!(!en.is_empty(), "en.json hỏng");
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut missing = std::collections::BTreeSet::new();
        for c in ["esu-app", "esu-core", "esu-doc", "esu-ext", "esu-sim"] {
            let all = esu_core::files::walk(&base.join(c).join("src"), 1000);
            for f in all.iter().filter(|f| f.extension().is_some_and(|e| e == "rs") && !f.to_string_lossy().contains("tests")) {
                let f = base.join(c).join("src").join(f);
                // `mcp.rs` nói chuyện với Claude, không phải với người dùng.
                if ["mcp.rs", "tools.rs", "i18n.rs", "cli.rs"].contains(&f.file_name().unwrap().to_str().unwrap()) { continue }
                for s in strings(&std::fs::read_to_string(&f).unwrap()) {
                    let vi = s.chars().any(|c| "ăâđêôơưáàảãạắằẳẵặấầẩẫậéèẻẽẹếềểễệíìỉĩịóòỏõọốồổỗộớờởỡợúùủũụứừửữựýỳỷỹỵ".contains(c.to_lowercase().next().unwrap()));
                    // Một chữ cái lẻ là bảng tra ký tự của LaTeX.
                    if vi && s.chars().count() > 1 && !en.contains_key(&s) { missing.insert(s); }
                }
            }
        }
        for (k, v) in &en { assert_eq!(pieces(k).len(), pieces(v).len(), "Số chỗ điền khác nhau: {k}") }
        if let Some(to) = std::env::var_os("ESU_I18N_OUT") { std::fs::write(to, serde_json::to_string_pretty(&missing).unwrap()).unwrap() }
        assert!(missing.is_empty(), "{} câu chưa dịch: {missing:#?}", missing.len());
    }
}
