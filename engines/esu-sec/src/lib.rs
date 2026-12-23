//! Engine xác định CVE. Ba phần tách rời để cập nhật và kiểm thử riêng:
//! `lock` (dự án dùng gì), `db` (OSV biết gì), `version` + `osv` (có dính không).
pub mod db;
pub mod intel;
pub mod lock;
pub mod osv;
pub mod scan;
pub mod version;

/// Tăng khi đổi JSON theo cách IDE cũ không đọc được.
pub const PROTOCOL: u32 = 1;
