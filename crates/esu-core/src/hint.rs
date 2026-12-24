//! Nhắc phần tiếp theo của câu đang gõ cho Claude: chỉ dẫn cho model, và ghép câu trả lời vào chữ đang có.

/// Mỗi lần hỏi là một ngữ cảnh mới, nên mọi thứ cần biết nằm ở đây và trong `prompt`.
pub const SYSTEM: &str = include_str!("hint.txt");

/// Những gì IDE biết quanh ô nhập.
#[derive(Default)]
pub struct Around<'a> {
    pub found: crate::recall::Found,
    pub project: &'a str,
    pub open: Option<String>,
    pub changed: Vec<String>,
    /// (người dùng nói, chữ), cũ trước mới sau.
    pub talk: Vec<(bool, &'a str)>,
}

/// Đáng hỏi: đã có ít nhất hai từ, không phải lệnh, và không quá dài.
pub fn worth(draft: &str) -> bool {
    let d = draft.trim();
    !d.starts_with(['/', '!']) && d.split_whitespace().nth(1).is_some() && (6..4000).contains(&d.chars().count())
}

pub fn prompt(a: &Around, draft: &str) -> String {
    let mut s = format!("<project>{}</project>\n", a.project);
    if let Some(f) = &a.open { s += &format!("<open_file>{f}</open_file>\n") }
    if !a.changed.is_empty() { s += &format!("<changed_files>{}</changed_files>\n", a.changed.join(", ")) }
    let mut part = |tag: &str, v: &[String]| if !v.is_empty() {
        s += &format!("<{tag}>\n{}</{tag}>\n", v.iter().map(|x| format!("- {}\n", x.trim())).collect::<String>());
    };
    let f = &a.found;
    if !f.shared.is_empty() { part("shared_notes", std::slice::from_ref(&f.shared)) }
    part("project_notes", &f.docs);
    part("matching_files", &f.files);
    part("recent_commits", &f.commits);
    part("earlier_requests", &f.sent);
    part("rejected_suggestions", &f.skipped);
    if f.is_empty() && a.talk.is_empty() { s += "<context_level>thin</context_level>\n" }
    if !a.talk.is_empty() {
        s += "<conversation>\n";
        for (me, text) in &a.talk {
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let cut: String = text.chars().take(500).collect();
            s += &format!("{}: {cut}{}\n", if *me { "Developer" } else { "Agent" }, if cut.len() < text.len() { "…" } else { "" });
        }
        s += "</conversation>\n";
    }
    s + &format!("<draft>{draft}</draft>")
}

/// Phần cần chèn sau `draft`. Model chép lại câu cuối rồi viết tiếp, nên bỏ đoạn trùng;
/// không trùng chỗ nào là model nói lan man, bỏ cả câu.
pub fn rest(draft: &str, reply: &str) -> Option<String> {
    let reply = reply.trim();
    let reply = reply.strip_prefix("<draft>").unwrap_or(reply).trim_end_matches("</draft>");
    let body = draft.trim_end();
    if reply.contains("<none") || body.is_empty() {
        return None;
    }
    let starts = body.char_indices().filter(|&(i, c)| !c.is_whitespace() && body[..i].chars().next_back().is_none_or(char::is_whitespace)).map(|x| x.0);
    let mut out = starts.filter_map(|i| after(&body[i..], reply)).next()?.trim_end();
    if draft.len() > body.len() {
        out = out.trim_start();
    }
    let ok = !out.trim().is_empty() && !out.contains('\n') && out.chars().count() <= 240;
    ok.then(|| out.to_string())
}

/// Phần của `text` sau `head`, coi mọi khoảng trắng như nhau và không phân biệt hoa thường.
fn after<'a>(head: &str, text: &'a str) -> Option<&'a str> {
    let mut left = text;
    for (n, w) in head.split_whitespace().enumerate() {
        if n > 0 {
            let cut = left.trim_start();
            if cut.len() == left.len() { return None }
            left = cut;
        }
        for c in w.chars() {
            let mut it = left.chars();
            if !it.next()?.to_lowercase().eq(c.to_lowercase()) { return None }
            left = it.as_str();
        }
    }
    Some(left)
}

/// Từ đầu tiên của gợi ý, kèm khoảng trắng đứng trước nó.
pub fn word(s: &str) -> &str {
    let lead = s.len() - s.trim_start().len();
    &s[..s[lead..].find(char::is_whitespace).map_or(s.len(), |i| lead + i)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_the_reply_to_the_draft() {
        let r = |d, t| rest(d, t);
        // Chép lại cả câu, chỉ câu cuối, hoặc chỉ từ cuối.
        assert_eq!(r("thêm test cho", "thêm test cho hàm add"), Some(" hàm add".into()));
        assert_eq!(r("App bị đứng. Hãy sửa", "Hãy sửa rồi thêm test"), Some(" rồi thêm test".into()));
        assert_eq!(r("Sửa lỗi nút Lưu khô", "không hoạt động"), Some("ng hoạt động".into()));
        assert_eq!(r("The list is empty.", "the list is  empty. Find the cause"), Some(" Find the cause".into()));
        // Đã có dấu cách hoặc xuống dòng thì không thêm nữa.
        assert_eq!(r("đóng tab thì ", "đóng tab thì phiên phải dừng"), Some("phiên phải dừng".into()));
        assert_eq!(r("Yêu cầu:\n- ", "- giữ nguyên thứ tự"), Some("giữ nguyên thứ tự".into()));
    }

    #[test]
    fn drops_useless_replies() {
        for t in ["<none/>", "", "Tôi không chắc", "thêm test cho", "thêm test cho\nCompleting the word"] {
            assert_eq!(rest("thêm test cho", t), None, "{t}");
        }
        assert_eq!(rest("thêm test cho", &format!("cho {}", "dài ".repeat(90))), None);
    }

    #[test]
    fn knows_when_to_ask() {
        assert!(worth("sửa lỗi") && worth("fix the bug"));
        assert!(!worth("/fork làm việc này") && !worth("sửa") && !worth("a b") && !worth("  "));
        assert_eq!((word(" rồi thêm"), word("ng hoạt"), word(" test")), (" rồi", "ng", " test"));
    }

    #[test]
    fn prompt_has_the_context() {
        let long = "x ".repeat(600);
        let a = Around { project: "demo", open: Some("a.rs".into()), changed: vec!["b.rs".into()], talk: vec![(true, "chào"), (false, &long)], ..Default::default() };
        let s = prompt(&a, "sửa lỗi");
        assert!(s.contains("<open_file>a.rs</open_file>") && s.contains("Developer: chào\n") && s.ends_with("<draft>sửa lỗi</draft>") && s.len() < 900 && !s.contains("thin"), "{s}");
        // Dự án mới: báo cho model biết để nó chỉ viết nốt câu.
        assert!(prompt(&Around::default(), "sửa lỗi").contains("<context_level>thin"));
        let found = crate::recall::Found { sent: vec!["Sửa nút Lưu rồi thêm test".into()], ..Default::default() };
        let s = prompt(&Around { found, ..Default::default() }, "sửa lỗi");
        assert!(s.contains("<earlier_requests>\n- Sửa nút Lưu rồi thêm test\n</earlier_requests>") && !s.contains("thin"), "{s}");
    }
}
