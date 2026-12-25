//! Trình duyệt trong app cho Claude: script chạy trong trang, và luật trang nào được dùng.
pub mod tools;

use serde_json::Value;

const PAGE: &str = include_str!("page.js");
/// Những việc MCP server được nhờ trang làm.
const CALLS: [&str; 8] = ["snapshot", "text", "act", "quiet", "has", "log", "eval", "job"];

fn host(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https") { return None }
    // Trình duyệt coi `\` như `/`, nên `https://a.b\@localhost` là trang a.b.
    let at = rest.split(['/', '\\', '?', '#']).next()?.rsplit('@').next()?;
    let name = if at.starts_with('[') { at.split_inclusive(']').next()? } else { at.split(':').next()? };
    (!name.is_empty()).then(|| name.trim_end_matches('.').to_ascii_lowercase())
}

/// Trang chạy trên chính máy này: Claude được dùng mà không phải hỏi.
pub fn local(url: &str) -> bool {
    if url == "about:blank" { return true }
    host(url).is_some_and(|h| h == "localhost" || h.ends_with(".localhost") || h == "[::1]" || h.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_loopback()))
}

/// Địa chỉ trên máy này mà không có gì đang nghe. Trình duyệt không báo lỗi này, nên tự thử nối.
fn silent(url: &str) -> bool {
    if url == "about:blank" || !local(url) { return false }
    let at = url.split_once("://").map_or("", |x| x.1).split(['/', '?', '#']).next().unwrap_or("");
    let port = at.rsplit_once(':').and_then(|(_, p)| p.parse().ok()).unwrap_or(if url.to_ascii_lowercase().starts_with("https") { 443 } else { 80 });
    let open = |ip: std::net::IpAddr| std::net::TcpStream::connect_timeout(&(ip, port).into(), std::time::Duration::from_millis(500)).is_ok();
    !open(std::net::Ipv4Addr::LOCALHOST.into()) && !open(std::net::Ipv6Addr::LOCALHOST.into())
}

/// Tên trang để hỏi phép; `None` khi là trang của máy này hoặc không phải trang web.
pub fn site(url: &str) -> Option<String> {
    if local(url) { None } else { host(url) }
}

/// Có mở được trang này cho Claude không: chỉ web thường.
pub fn web(url: &str) -> bool {
    url == "about:blank" || host(url).is_some() && !url.contains(|c: char| c.is_control() || c.is_whitespace())
}

/// Script cho một lần gọi. Cài phần đọc trang nếu trang chưa có.
pub fn script(call: &str, args: &Value, local: bool) -> Option<String> {
    let call = CALLS.iter().find(|c| **c == call)?;
    let args = if args.is_object() { args.to_string() } else { "{}".into() };
    Some(format!("(()=>{{try{{{PAGE}\nreturn JSON.stringify({{ok:window[Symbol.for('esu.ide')]('{call}',{args},{local})}})}}catch(e){{return JSON.stringify({{error:String(e&&e.message||e)}})}}}})()"))
}

/// Chạy trước mọi script của trang, để không sót lỗi nào lúc tải.
pub fn early() -> &'static str {
    PAGE
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_this_computer_is_free() {
        for u in ["http://localhost:3000/a", "https://app.localhost", "http://127.0.0.1", "http://[::1]:80/x", "about:blank", "http://LOCALHOST."] { assert!(local(u), "{u}") }
        for u in ["https://localhost.evil.com", "https://evil.com/localhost", "https://localhost@evil.com", "https://evil.com\\@localhost", "http://192.168.1.1", "https://127.0.0.1.evil.com", "file:///etc", "javascript:1"] { assert!(!local(u), "{u}") }
        assert_eq!(site("https://User@A.Com:8443/x").as_deref(), Some("a.com"));
        assert_eq!(site("http://localhost"), None);
        assert!(web("https://a.com") && !web("file:///etc/passwd") && !web("javascript:alert(1)") && !web("data:text/html,x"));
    }

    #[test]
    fn notices_a_server_that_is_off() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://localhost:{}/a:b", l.local_addr().unwrap().port());
        assert!(!silent(&url));
        // Cổng vừa đóng có thể được test khác dùng ngay, nên thử với cổng không ai nghe.
        assert!(silent("http://localhost:1") && !silent("https://a.com") && !silent("about:blank"));
    }

    #[test]
    fn arguments_cannot_become_code() {
        let s = script("has", &json!({"text": "'); alert(1); ('</script>\n"}), true).unwrap();
        assert!(s.contains(r#"'has',{"text":"'); alert(1); ('</script>\n"},true)"#));
        assert!(script("alert", &json!({}), true).is_none());
    }
}
