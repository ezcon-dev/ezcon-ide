//! Mảnh Markdown dùng chung cho các bộ chuyển.

/// Chữ thường thành Markdown: ký tự có nghĩa riêng được thêm `\`.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '$' | '|' | '~' | '&' | '#') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Một đoạn văn. Đầu dòng như `-` hay `1.` không được biến thành danh sách.
pub fn para(s: &str) -> String {
    let s = s.trim().trim_end_matches('\\').trim_end();
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    match s.as_bytes().get(digits) {
        Some(b'.' | b')') if digits > 0 => format!("{}\\{}", &s[..digits], &s[digits..]),
        Some(b'-' | b'+' | b'=' | b':') if digits == 0 => format!("\\{s}"),
        _ => s.into(),
    }
}

/// Bọc bằng `**`, `*`, `~~`; khoảng trắng ở hai đầu để ra ngoài dấu.
pub fn wrap(mark: &str, s: &str) -> String {
    let x = s.trim();
    if x.is_empty() || x.contains("\n\n") {
        return s.into();
    }
    let (a, b) = (&s[..s.len() - s.trim_start().len()], &s[s.trim_end().len()..]);
    let edge = |c: Option<char>| c.is_some_and(|c| !c.is_alphanumeric());
    // Dấu đứng cạnh dấu câu có thể không được nhận, thẻ HTML thì luôn được.
    if edge(x.chars().next()) || edge(x.chars().last()) {
        let tag = match mark { "**" => "strong", "*" => "em", _ => "del" };
        return format!("{a}<{tag}>{x}</{tag}>{b}");
    }
    format!("{a}{mark}{x}{mark}{b}")
}

pub fn code(s: &str) -> String {
    let n = longest(s) + 1;
    let (t, pad) = ("`".repeat(n), if s.starts_with('`') || s.ends_with('`') { " " } else { "" });
    if s.trim().is_empty() { s.into() } else { format!("{t}{pad}{}{pad}{t}", s.replace('\n', " ")) }
}

fn longest(s: &str) -> usize {
    s.split(|c| c != '`').map(str::len).max().unwrap_or(0)
}

pub fn fence(lang: &str, s: &str) -> String {
    let t = "`".repeat(longest(s).max(2) + 1);
    let lang: String = lang.chars().filter(|c| c.is_alphanumeric() || "+#-_.".contains(*c)).collect();
    format!("{t}{}\n{}\n{t}", lang.to_lowercase(), s.trim_matches('\n'))
}

/// Lùi mọi dòng, dòng đầu dùng `first`.
pub fn hang(first: &str, s: &str) -> String {
    let pad = " ".repeat(first.chars().count());
    let mut out = String::from(first);
    for (i, l) in s.lines().enumerate() {
        if i > 0 {
            out.push('\n');
            if !l.is_empty() { out += &pad }
        }
        out += l;
    }
    out
}

pub fn quote(s: &str) -> String {
    s.lines().map(|l| if l.is_empty() { ">".into() } else { format!("> {l}") }).collect::<Vec<_>>().join("\n")
}

/// Bảng GFM; dòng đầu là tiêu đề. `align` gồm các chữ `l`, `c`, `r`. Ô đã là Markdown.
pub fn table(rows: &[Vec<String>], align: &str) -> String {
    let n = rows.iter().map(Vec::len).max().unwrap_or(0);
    if n == 0 {
        return String::new();
    }
    let line = |r: &Vec<String>| {
        let cell = |i: usize| r.get(i).map(|c| c.replace("\\\n", " ").replace(['\n', '\r'], " ")).unwrap_or_default();
        format!("| {} |", (0..n).map(|i| cell(i).trim().to_string()).collect::<Vec<_>>().join(" | "))
    };
    let mut a = align.chars();
    let rule: Vec<_> = (0..n).map(|_| match a.next() { Some('c') => ":---:", Some('r') => "---:", _ => "---" }).collect();
    let mut out = vec![line(&rows[0]), format!("| {} |", rule.join(" | "))];
    out.extend(rows[1..].iter().map(line));
    out.join("\n")
}

/// Khung ghi chú của GitHub (`> [!NOTE]`) thành chữ đậm. Giữ nguyên số byte, vì ô việc cần
/// làm được bấm theo vị trí trong mã nguồn.
pub fn alerts(text: &str) -> String {
    let mut out = text.to_string();
    if !text.contains("> [!") { return out }
    let (mut at, mut fence) = (0, false);
    for line in text.split_inclusive('\n') {
        let s = line.trim_start();
        if s.starts_with("```") || s.starts_with("~~~") { fence = !fence }
        let start = at + line.len() - s.len();
        at += line.len();
        let Some(kind) = s.trim_end().strip_prefix("> [!").and_then(|k| k.strip_suffix(']')).filter(|k| !fence && k.bytes().all(|b| b.is_ascii_alphabetic())) else { continue };
        out.replace_range(start..start + kind.len() + 5, &format!(">**{}**", kind.to_uppercase())[..]);
        // Xuống dòng sau tiêu đề: "\n> " thành "\\\n>".
        if s.ends_with("]\n") && text[at..].starts_with("> ") && !text[at..].starts_with("> \n") { out.replace_range(at - 1..(at + 2).min(out.len()), "\\\n>") }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alerts_keep_their_place() {
        let s = "a\n> [!NOTE]\n> một\n\n```\n> [!TIP]\n```\n- [ ] x";
        assert_eq!(alerts(s), "a\n>**NOTE**\\\n>một\n\n```\n> [!TIP]\n```\n- [ ] x");
        for s in ["> [!TIP]", "> [!TIP]\n", "> [!tip]\r\n> b", "> [!x", "> [!TIP]\n>\n> b"] { assert_eq!(alerts(s).len(), s.len(), "{s:?}") }
    }

    #[test]
    fn plain_text_stays_plain() {
        assert_eq!(esc("a*b_c $5 | <x>"), "a\\*b\\_c \\$5 \\| \\<x\\>");
        assert_eq!([para("1. x"), para("- x"), para("2024 x")], ["1\\. x", "\\- x", "2024 x"]);
        assert_eq!([wrap("**", " a b "), wrap("*", "x:"), wrap("**", " ")], [" **a b** ", "<em>x:</em>", " "]);
        assert_eq!(code("a`b"), "``a`b``");
        assert!(fence("Rust", "```\nx").starts_with("````rust\n"));
        assert_eq!(table(&[vec!["a".into(), "b".into()], vec!["1".into()]], "lr"), "| a | b |\n| --- | ---: |\n| 1 |  |");
        assert_eq!(hang("- ", "a\n\nb"), "- a\n\n  b");
    }
}
