//! Extension, marketplace và cập nhật engine CVE. Mọi thứ tải từ mạng về đều đi
//! qua đây: kiểm chữ ký, checksum và quyền trước khi chạm vào đĩa.
pub mod engine;
pub mod install;
pub mod manifest;
pub mod package;
pub mod registry;
pub mod runtime;
pub mod sign;
pub mod update;

#[cfg(test)]
pub(crate) fn test_dir(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("esu-ext-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&d).unwrap();
    esu_core::os::canonical(&d).unwrap()
}

#[cfg(test)]
/// Máy chủ tối giản trên localhost.
pub(crate) fn serve(files: std::collections::HashMap<String, Vec<u8>>) -> String {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut b = [0; 4096];
            let n = s.read(&mut b).unwrap_or(0);
            let head = String::from_utf8_lossy(&b[..n]).into_owned();
            let path = head.split(' ').nth(1).unwrap_or("").split('?').next().unwrap_or("").to_string();
            let (code, body) = files.get(&path).map_or((404, &b""[..]), |b| (200, b));
            let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).and_then(|_| s.write_all(body));
        }
    });
    url
}
