//! Viết extension cho Esu IDE bằng Rust.
//!
//! ```ignore
//! esu_sdk::main!(|r| {
//!     if r.command == "hello" { esu_sdk::message("Xin chào"); }
//!     Ok(())
//! });
//! ```
//! Mỗi lần gọi là một máy ảo mới: biến toàn cục không giữ được giữa hai lần gọi,
//! hãy dùng `storage_get` và `storage_set`.
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
pub use serde_json::{Value, json};

pub type Result<T, E = String> = std::result::Result<T, E>;

/// Lý do extension được gọi.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Request {
    /// `command`, `save` hoặc `open`.
    pub event: String,
    pub command: String,
    pub file: Option<String>,
    pub language: String,
    /// Nội dung trong editor, kể cả phần chưa lưu. Cần quyền `read`.
    pub text: Option<String>,
    pub selection: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Output {
    /// `None` khi chương trình bị tín hiệu dừng.
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Deserialize)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

#[cfg(target_arch = "wasm32")]
fn exchange(v: &str) -> Vec<u8> {
    #[link(wasm_import_module = "esu")]
    unsafe extern "C" {
        fn send(ptr: *const u8, len: usize) -> usize;
        fn recv(ptr: *mut u8);
    }
    // IDE chỉ đọc đúng `len` byte, và chỉ ghi đúng số byte vừa báo.
    unsafe {
        let n = send(v.as_ptr(), v.len());
        let mut b = vec![0; n];
        recv(b.as_mut_ptr());
        b
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn exchange(_: &str) -> Vec<u8> {
    r#"{"error":"Chỉ chạy được trong Esu IDE"}"#.into()
}

/// Gọi thẳng một thao tác của IDE.
pub fn call<T: DeserializeOwned>(v: Value) -> Result<T> {
    let r: Value = serde_json::from_slice(&exchange(&v.to_string())).map_err(|e| e.to_string())?;
    match r.get("error") {
        Some(e) => Err(e.as_str().unwrap_or("lỗi").into()),
        None => serde_json::from_value(r["ok"].clone()).map_err(|e| e.to_string()),
    }
}

/// Cần quyền `read`.
pub fn read(path: &str) -> Result<String> { call(json!({"op": "read", "path": path})) }
/// Mọi file của dự án, đã bỏ những gì `.gitignore` bỏ. Cần quyền `read`.
pub fn list() -> Result<Vec<String>> { call(json!({"op": "list"})) }
/// Cần quyền `write`.
pub fn write(path: &str, text: &str) -> Result<()> { call(json!({"op": "write", "path": path, "text": text})) }
/// Chương trình phải có trong `permissions.run`.
pub fn run(program: &str, args: &[&str], stdin: &str) -> Result<Output> { call(json!({"op": "run", "program": program, "args": args, "stdin": stdin})) }
/// Máy chủ phải có trong `permissions.net`.
pub fn fetch(method: &str, url: &str, headers: Value, body: &str) -> Result<Response> { call(json!({"op": "fetch", "method": method, "url": url, "headers": headers, "body": body})) }
pub fn log(text: &str) { let _ = call::<()>(json!({"op": "log", "text": text})); }
pub fn storage_get<T: DeserializeOwned>(key: &str) -> Option<T> { call(json!({"op": "storage_get", "key": key})).ok() }
pub fn storage_set(key: &str, value: impl Serialize) -> Result<()> { call(json!({"op": "storage_set", "key": key, "value": value})) }

/// Hiện một câu ở thanh trạng thái.
pub fn message(text: &str) { let _ = call::<()>(json!({"op": "message", "text": text})); }
/// Thay toàn bộ file đang mở; người dùng hoàn tác được. Cần quyền `write`.
pub fn edit(text: &str) -> Result<()> { call(json!({"op": "edit", "text": text})) }
/// Chèn tại con trỏ. Cần quyền `write`.
pub fn insert(text: &str) -> Result<()> { call(json!({"op": "insert", "text": text})) }
/// Mở một trang Markdown.
pub fn report(title: &str, markdown: &str) { let _ = call::<()>(json!({"op": "report", "title": title, "markdown": markdown})); }
/// Mở file ở dòng `line`, đếm từ 1.
pub fn open(path: &str, line: u32) { let _ = call::<()>(json!({"op": "open", "path": path, "line": line})); }

#[doc(hidden)]
pub fn start(f: impl FnOnce(Request) -> Result<()>) {
    let r = call(json!({"op": "start"})).and_then(f);
    if let Err(e) = r {
        let _ = call::<()>(json!({"op": "message", "text": e, "error": true}));
    }
}

/// Điểm vào của extension.
#[macro_export]
macro_rules! main {
    ($f:expr) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn esu_main() {
            $crate::start($f)
        }
    };
}
