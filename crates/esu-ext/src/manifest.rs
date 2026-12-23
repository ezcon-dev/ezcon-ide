//! `extension.json`: extension là gì, thêm gì vào IDE và xin những quyền nào.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Phiên bản API giữa IDE và extension.
pub const API: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub api: u32,
    /// File WASM. Extension chỉ có theme hoặc language server thì không cần.
    pub main: Option<String>,
    pub permissions: Permissions,
    pub contributes: Contributes,
    /// `save`: chạy sau khi lưu file. `open`: chạy khi mở file.
    pub events: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Permissions {
    pub read: bool,
    pub write: bool,
    /// Tên chương trình được chạy, vd. `prettier`. Chương trình đó nằm ngoài sandbox.
    pub run: BTreeSet<String>,
    /// Máy chủ được gọi qua HTTPS, vd. `api.example.com` hoặc `*.example.com`.
    pub net: BTreeSet<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Contributes {
    pub commands: Vec<Command>,
    pub servers: Vec<Server>,
    pub themes: Vec<Theme>,
    pub locales: Vec<Locale>,
}

/// Gói ngôn ngữ: `file` nằm ở gốc gói, dạng `{"câu gốc": "bản dịch"}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Locale {
    pub code: String,
    pub name: String,
    pub file: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    pub language: String,
    /// Đuôi file không có dấu chấm.
    pub extensions: Vec<String>,
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Câu lệnh cài, chỉ để hiện cho người dùng.
    #[serde(default)]
    pub install: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
    pub name: String,
    pub colors: BTreeMap<String, String>,
}

pub const COLOURS: [&str; 13] = [
    "background", "sidebar", "panel", "border", "hover", "selection", "text", "muted", "accent", "green", "red", "yellow", "blue",
];

pub fn version(v: &str) -> Option<[u32; 3]> {
    let mut n = v.split('.').map(|x| if x.starts_with('0') && x.len() > 1 { None } else { x.parse::<u32>().ok() });
    let out = [n.next()??, n.next()??, n.next()??];
    n.next().is_none().then_some(out)
}

/// `nhà-phát-triển.tên`. Dùng làm tên thư mục nên chỉ nhận ký tự an toàn.
pub fn valid_id(id: &str) -> bool {
    let part = |s: &str| !s.is_empty() && s.len() <= 40 && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    id.split_once('.').is_some_and(|(a, b)| part(a) && part(b))
}

fn program(p: &str) -> bool {
    !p.is_empty() && !p.starts_with(['-', '.']) && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
}

fn host(h: &str) -> bool {
    let h = h.strip_prefix("*.").unwrap_or(h);
    h.contains('.') && !h.starts_with('.') && h.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
}

pub fn colour(v: &str) -> Option<u32> {
    let h = v.strip_prefix('#').filter(|h| h.len() == 6)?;
    u32::from_str_radix(h, 16).ok()
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let m: Self = serde_json::from_slice(bytes).context("extension.json không đúng định dạng")?;
        ensure!(valid_id(&m.id), "id phải có dạng nha-phat-trien.ten, chỉ gồm a-z, 0-9 và dấu gạch ngang");
        ensure!(version(&m.version).is_some(), "version phải có dạng 1.2.3");
        ensure!(m.api == API, "Extension dùng API {}, IDE này cần API {API}", m.api);
        ensure!(!m.name.trim().is_empty() && m.name.chars().count() <= 80, "name trống hoặc quá dài");
        if let Some(w) = &m.main {
            ensure!(w.ends_with(".wasm") && !w.contains(['/', '\\']), "main phải là một file .wasm nằm ở gốc gói");
        }
        let c = &m.contributes;
        ensure!(m.main.is_some() || (c.commands.is_empty() && m.events.is_empty()), "Có lệnh hoặc sự kiện thì phải có main");
        for x in &c.commands {
            ensure!(!x.id.is_empty() && !x.title.trim().is_empty(), "Lệnh thiếu id hoặc title");
        }
        if let Some(e) = m.events.iter().find(|e| !["save", "open"].contains(&e.as_str())) {
            bail!("Không có sự kiện {e}");
        }
        for p in m.permissions.run.iter().chain(c.servers.iter().map(|s| &s.program)) {
            ensure!(program(p), "Tên chương trình không hợp lệ: {p}");
        }
        for h in &m.permissions.net {
            ensure!(host(h), "Tên máy chủ không hợp lệ: {h}");
        }
        for s in &c.servers {
            ensure!(!s.language.is_empty() && !s.extensions.is_empty(), "Language server thiếu language hoặc extensions");
        }
        for l in &c.locales {
            ensure!(!l.code.is_empty() && !l.name.trim().is_empty(), "Gói ngôn ngữ thiếu code hoặc name");
            ensure!(l.file.ends_with(".json") && !l.file.contains(['/', '\\']), "File ngôn ngữ phải là một file .json nằm ở gốc gói");
        }
        for t in &c.themes {
            for (k, v) in &t.colors {
                ensure!(COLOURS.contains(&k.as_str()), "Theme {}: không có màu {k}", t.name);
                ensure!(colour(v).is_some(), "Theme {}: màu {k} phải có dạng #rrggbb", t.name);
            }
        }
        Ok(m)
    }

    /// Quyền thật sự cần: language server cũng là chạy một chương trình.
    pub fn needs(&self) -> Permissions {
        let mut p = self.permissions.clone();
        p.run.extend(self.contributes.servers.iter().map(|s| s.program.clone()));
        p
    }
}

impl Permissions {
    /// `self` không xin gì ngoài những thứ `granted` đã cho.
    pub fn within(&self, granted: &Self) -> bool {
        (!self.read || granted.read) && (!self.write || granted.write) && self.run.is_subset(&granted.run) && self.net.is_subset(&granted.net)
    }

    /// Mỗi quyền một câu, để hiện trước khi cài.
    pub fn describe(&self) -> Vec<String> {
        let mut v = vec![];
        if self.read {
            v.push("Đọc mọi file trong dự án đang mở".into());
        }
        if self.write {
            v.push("Sửa và tạo file trong dự án đang mở".into());
        }
        v.extend(self.run.iter().map(|p| format!("Chạy chương trình {p} trên máy bạn (nằm ngoài sandbox)")));
        v.extend(self.net.iter().map(|h| format!("Gửi và nhận dữ liệu với {h}")));
        v
    }

    pub fn allows_host(&self, h: &str) -> bool {
        self.net.iter().any(|n| match n.strip_prefix("*.") {
            Some(base) => h.strip_suffix(base).is_some_and(|x| x.ends_with('.') && x.len() > 1),
            None => n == h,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates() {
        let ok = r##"{"id":"esu.demo","name":"Demo","version":"1.0.0","api":1,"contributes":{"themes":[{"name":"T","colors":{"accent":"#ff0000"}}]}}"##;
        assert!(Manifest::parse(ok.as_bytes()).is_ok());
        for (a, b) in [
            ("esu.demo", "../demo"), ("esu.demo", "Esu.demo"), ("1.0.0", "1.0"), ("\"api\":1", "\"api\":2"), ("#ff0000", "red"),
            ("\"api\":1", "\"api\":1,\"main\":\"../a.wasm\""), ("\"api\":1", "\"api\":1,\"permissions\":{\"run\":[\"/bin/sh\"]}"),
            ("\"api\":1", "\"api\":1,\"permissions\":{\"admin\":true}"), ("\"api\":1", "\"api\":1,\"permissions\":{\"net\":[\"*\"]}"),
        ] {
            assert!(Manifest::parse(ok.replace(a, b).as_bytes()).is_err(), "{b}");
        }
    }

    #[test]
    fn permissions_compare() {
        let p = |r: bool, run: &[&str], net: &[&str]| Permissions { read: r, write: false, run: run.iter().map(|s| s.to_string()).collect(), net: net.iter().map(|s| s.to_string()).collect() };
        assert!(p(true, &["a"], &[]).within(&p(true, &["a", "b"], &[])));
        assert!(!p(true, &["a", "c"], &[]).within(&p(true, &["a", "b"], &[])));
        let n = p(false, &[], &["*.x.vn", "y.vn"]);
        assert!(n.allows_host("a.x.vn") && n.allows_host("y.vn"));
        assert!(!n.allows_host("x.vn") && !n.allows_host("evilx.vn") && !n.allows_host("a.y.vn"));
    }
}
