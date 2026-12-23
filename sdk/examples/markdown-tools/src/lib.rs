//! Mục lục cho Markdown, bỏ khoảng trắng thừa khi lưu, và báo cáo TODO.
use esu_sdk::{Request, Result, edit, insert, list, message, read, report};

esu_sdk::main!(|r: Request| match (r.event.as_str(), r.command.as_str()) {
    ("save", _) => tidy(&r),
    (_, "toc") => toc(&r),
    (_, "todo") => todo(),
    _ => Err(format!("Không có lệnh {}", r.command)),
});

fn tidy(r: &Request) -> Result<()> {
    let Some(text) = r.text.as_ref().filter(|_| r.language == "markdown") else { return Ok(()) };
    // Hai dấu cách cuối dòng là xuống dòng trong Markdown nên giữ lại.
    let mut out: String = text.lines().map(|l| { let t = l.trim_end(); if l.ends_with("  ") && !t.is_empty() { format!("{t}  \n") } else { format!("{t}\n") } }).collect();
    while out.ends_with("\n\n") { out.pop(); }
    if out == *text { Ok(()) } else { edit(&out) }
}

fn toc(r: &Request) -> Result<()> {
    let text = r.text.as_ref().ok_or("Hãy mở một file Markdown")?;
    let (mut code, mut out) = (false, String::new());
    for l in text.lines() {
        if l.starts_with("```") { code = !code }
        let level = l.bytes().take_while(|b| *b == b'#').count();
        if code || level < 2 || !l[level..].starts_with(' ') { continue }
        let name = l[level..].trim();
        let link: String = name.to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-').map(|c| if c == ' ' { '-' } else { c }).collect();
        out += &format!("{}- [{name}](#{link})\n", "  ".repeat(level - 2));
    }
    if out.is_empty() { message("Chưa có đề mục cấp 2 trở xuống"); return Ok(()) }
    insert(&out)
}

fn todo() -> Result<()> {
    let (mut out, mut n) = (String::new(), 0);
    for f in list()? {
        // File nhị phân hoặc quá lớn: bỏ qua.
        let Ok(text) = read(&f) else { continue };
        for (i, l) in text.lines().enumerate().filter(|(_, l)| l.contains("TODO") || l.contains("FIXME")) {
            n += 1;
            out += &format!("- `{f}:{}` {}\n", i + 1, l.trim().chars().take(200).collect::<String>());
        }
    }
    report("TODO", &format!("{n} mục trong dự án.\n\n{out}"));
    Ok(())
}
