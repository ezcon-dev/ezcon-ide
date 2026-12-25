//! Thêm, gỡ và mô tả MCP server của Claude Code. Claude Code giữ cấu hình và đăng nhập; IDE chỉ gọi lệnh của nó.
use crate::account::Profile;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};
use std::io::Write;
use std::path::Path;
use std::process::Stdio;

/// Server hay dùng, địa chỉ do chính nhà làm ra nó công bố: tên, địa chỉ hoặc lệnh, giới thiệu.
pub const KNOWN: [(&str, &str, &str); 11] = [
    ("playwright", "npx -y @playwright/mcp@latest", "Điều khiển trình duyệt riêng để thử web, của Microsoft"),
    ("chrome-devtools", "npx -y chrome-devtools-mcp@latest", "Đo hiệu năng, xem mạng và gỡ lỗi bằng Chrome, của Google"),
    ("context7", "https://mcp.context7.com/mcp", "Tài liệu mới nhất của các thư viện"),
    ("figma", "https://mcp.figma.com/mcp", "Đọc bản thiết kế để dựng giao diện"),
    ("notion", "https://mcp.notion.com/mcp", "Tìm và sửa trang trong Notion"),
    ("linear", "https://mcp.linear.app/mcp", "Công việc và dự án trong Linear"),
    ("atlassian", "https://mcp.atlassian.com/v1/mcp", "Jira và Confluence"),
    ("sentry", "https://mcp.sentry.dev/mcp", "Lỗi của app đang chạy"),
    ("supabase", "https://mcp.supabase.com/mcp", "Cơ sở dữ liệu và dự án Supabase"),
    ("vercel", "https://mcp.vercel.com", "Bản triển khai và nhật ký trên Vercel"),
    ("stripe", "https://mcp.stripe.com", "Thanh toán và tài liệu Stripe"),
];

/// Ai thấy server này. Tên theo Claude Code.
pub const SCOPES: [&str; 3] = ["local", "user", "project"];

fn named(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Tách như shell: khoảng trắng, nháy đơn, nháy kép. `\` là chữ thường, vì đường dẫn Windows dùng nó.
fn words(s: &str) -> Result<Vec<String>> {
    let (mut all, mut now, mut quote) = (vec![], None::<String>, None);
    for c in s.chars() {
        match (quote, c) {
            (Some(q), c) if q == c => quote = None,
            (None, '"' | '\'') => { quote = Some(c); now.get_or_insert_default(); }
            (None, c) if c.is_whitespace() => all.extend(now.take()),
            (_, c) => now.get_or_insert_default().push(c),
        }
    }
    ensure!(quote.is_none(), "Lệnh thiếu dấu nháy đóng");
    all.extend(now);
    Ok(all)
}

fn pair(s: &str, by: char) -> Option<(String, String)> {
    let (k, v) = s.split_once(by)?;
    let k = k.trim();
    (!k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')).then(|| (k.into(), v.trim().into()))
}

/// Đọc những gì người dùng nhập: địa chỉ, lệnh, hoặc đoạn JSON chép từ tài liệu của server.
/// `extra` là các dòng `KHOÁ=giá trị` cho lệnh, hoặc `Header: giá trị` cho địa chỉ.
pub fn read(name: &str, what: &str, extra: &str) -> Result<Vec<(String, Value)>> {
    let what = what.trim();
    ensure!(!what.is_empty(), "Hãy nhập địa chỉ hoặc lệnh của MCP server");
    let mut all = vec![];
    if what.starts_with('{') || what.starts_with('"') {
        let v: Value = serde_json::from_str(what).or_else(|_| serde_json::from_str(&format!("{{{}}}", what.trim_end_matches(',')))).context("Đoạn JSON chưa đúng")?;
        let v = ["mcpServers", "servers"].iter().find_map(|k| v.get(*k)).cloned().unwrap_or(v);
        if v["command"].is_string() || v["url"].is_string() { all.push((name.trim().to_string(), v)) } else {
            all.extend(v.as_object().into_iter().flatten().filter(|(_, v)| v["command"].is_string() || v["url"].is_string()).map(|(k, v)| (k.clone(), v.clone())));
        }
        ensure!(!all.is_empty(), "Đoạn JSON không có MCP server nào");
        for (_, v) in &mut all { if v["url"].is_string() && v["type"].is_null() { v["type"] = json!("http") } }
    } else {
        let mut v = if what.contains("://") && !what.contains(char::is_whitespace) { json!({"type": if what.trim_end_matches('/').ends_with("/sse") { "sse" } else { "http" }, "url": what}) } else {
            let mut w = words(what)?;
            let n = w.iter().take_while(|w| pair(w, '=').is_some()).count();
            let env: Map<_, _> = w.drain(..n).filter_map(|w| pair(&w, '=')).map(|(k, v)| (k, json!(v))).collect();
            ensure!(!w.is_empty(), "Thiếu lệnh để chạy MCP server");
            let command = w.remove(0);
            let mut v = json!({"type": "stdio", "command": command, "args": w});
            if !env.is_empty() { v["env"] = env.into() }
            v
        };
        let web = v["url"].is_string();
        for l in extra.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let (k, x) = pair(l, if web { ':' } else { '=' }).with_context(|| if web { "Mỗi dòng phải có dạng Header: giá trị" } else { "Mỗi dòng phải có dạng KHOÁ=giá trị" })?;
            v[if web { "headers" } else { "env" }][k] = json!(x);
        }
        all.push((name.trim().to_string(), v));
    }
    for (n, v) in &mut all {
        ensure!(named(n), "Tên MCP server chỉ gồm chữ không dấu, số, gạch ngang và gạch dưới");
        ensure!(n != "esu-ide", "esu-ide là tên của chính Esu IDE");
        if let Some(u) = v["url"].as_str() {
            // Khoá đăng nhập đi kèm mỗi lần gọi, nên không gửi qua đường không mã hoá.
            ensure!(u.starts_with("https://") || crate::browser::local(u) || u.starts_with("wss://"), "Địa chỉ MCP server phải là https");
        } else if cfg!(windows) && v["command"].as_str().is_some_and(|c| ["npx", "npm", "pnpm", "yarn", "bunx"].contains(&c)) {
            // Trên Windows đây là file .cmd, không chạy thẳng được.
            let mut args = vec![json!("/c"), v["command"].clone()];
            args.extend(v["args"].as_array().cloned().unwrap_or_default());
            (v["command"], v["args"]) = (json!("cmd"), json!(args));
        }
    }
    Ok(all)
}

/// Dòng để người dùng xem trước khi chạy một chương trình lạ. `None` với server trên mạng.
pub fn runs(v: &Value) -> Option<String> {
    let c = v["command"].as_str()?;
    Some([c].into_iter().chain(v["args"].as_array().into_iter().flatten().filter_map(Value::as_str)).collect::<Vec<_>>().join(" "))
}

fn claude(bin: &Path, p: &Profile, root: &Path, args: &[&str], input: &str) -> Result<String> {
    let mut c = crate::os::command(bin);
    // Không xoá biến môi trường của phiên Claude đang chạy: ở trong đó Claude Code tự từ chối thêm server ngầm.
    let mut p = c.args(args).env("CLAUDE_CONFIG_DIR", &p.config_dir).env("PATH", crate::rpc::search_path()).env("NO_COLOR", "1").current_dir(root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context("Không chạy được Claude Code")?;
    p.stdin.take().context("stdin")?.write_all(input.as_bytes())?;
    let out = p.wait_with_output()?;
    let text = |b: &[u8]| String::from_utf8_lossy(b).trim().chars().take(400).collect::<String>();
    if !out.status.success() { bail!("Claude Code: {}", if out.stderr.is_empty() { text(&out.stdout) } else { text(&out.stderr) }) }
    Ok(text(&out.stdout))
}

/// Đưa cấu hình qua stdin, để khoá trong đó không hiện ở danh sách tiến trình.
pub fn add(bin: &Path, p: &Profile, root: &Path, scope: &str, name: &str, v: &Value) -> Result<()> {
    ensure!(SCOPES.contains(&scope) && named(name), "Tên hoặc phạm vi chưa đúng");
    claude(bin, p, root, &["mcp", "add-json", "--scope", scope, name, "-"], &v.to_string()).map(drop)
}

pub fn remove(bin: &Path, p: &Profile, root: &Path, scope: &str, name: &str) -> Result<()> {
    ensure!(SCOPES.contains(&scope) && !name.starts_with('-'), "Tên hoặc phạm vi chưa đúng");
    claude(bin, p, root, &["mcp", "remove", "--scope", scope, name], "").map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn keys_do_not_show_in_the_process_list() {
        use std::os::unix::fs::PermissionsExt;
        let d = crate::files::test_dir("servers");
        let bin = d.join("claude");
        std::fs::write(&bin, "#!/bin/sh\necho \"$CLAUDE_CONFIG_DIR $*\" > lenh; cat > vao; test \"$2\" != remove || { echo hong >&2; exit 1; }\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let p = Profile { name: "a".into(), config_dir: "/cau-hinh".into() };
        let v = json!({"type": "http", "url": "https://x.vn", "headers": {"K": "bi-mat"}});
        add(&bin, &p, &d, "user", "x", &v).unwrap();
        assert_eq!(std::fs::read_to_string(d.join("lenh")).unwrap(), "/cau-hinh mcp add-json --scope user x -\n");
        assert_eq!(std::fs::read_to_string(d.join("vao")).unwrap(), v.to_string());
        assert!(remove(&bin, &p, &d, "local", "x").unwrap_err().to_string().contains("hong"));
        assert!(add(&bin, &p, &d, "local; rm", "x", &v).is_err());
    }

    #[test]
    fn reads_what_people_paste() {
        let one = |n: &str, w: &str, e: &str| read(n, w, e).unwrap().remove(0);
        assert_eq!(one("a", "https://x.vn/mcp", "Authorization: Bearer a:b").1, json!({"type": "http", "url": "https://x.vn/mcp", "headers": {"Authorization": "Bearer a:b"}}));
        assert_eq!(one("a", "https://x.vn/sse", "").1["type"], "sse");
        assert_eq!(one("a", "KEY=1 my-tool --dir 'a b' \"\"", "TOKEN=x=y").1, json!({"type": "stdio", "command": "my-tool", "args": ["--dir", "a b", ""], "env": {"KEY": "1", "TOKEN": "x=y"}}));
        let v = read("", r#"{"mcpServers": {"x": {"command": "uvx", "args": ["y"]}, "z": {"url": "https://z.vn"}}}"#, "").unwrap();
        assert_eq!((v.len(), v[0].0.as_str(), v[1].1["type"].as_str()), (2, "x", Some("http")));
        assert_eq!(read("", r#""x": {"command": "uvx"},"#, "").unwrap()[0].0, "x");
        for (n, w, e) in [("a b", "x", ""), ("-s", "x", ""), ("esu-ide", "x", ""), ("a", "http://x.vn/mcp", ""), ("a", "", ""), ("a", "x 'y", ""), ("a", "x", "abc"), ("a", "{}", ""), ("a", "KEY=1", "")] { assert!(read(n, w, e).is_err(), "{n} {w} {e}") }
        assert!(read("a", "http://localhost:8000/mcp", "").is_ok());
        for (n, w, _) in KNOWN { assert!(read(n, w, "").is_ok(), "{n}") }
    }
}
