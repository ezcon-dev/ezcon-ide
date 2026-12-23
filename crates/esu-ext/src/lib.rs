//! Extension, marketplace và cập nhật engine CVE. Mọi thứ tải từ mạng về đều đi
//! qua đây: kiểm chữ ký, checksum và quyền trước khi chạm vào đĩa.
pub mod engine;
pub mod install;
pub mod manifest;
pub mod package;
pub mod registry;
pub mod runtime;
pub mod sign;

#[cfg(test)]
pub(crate) fn test_dir(tag: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("esu-ext-{tag}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::canonicalize(d).unwrap()
}
