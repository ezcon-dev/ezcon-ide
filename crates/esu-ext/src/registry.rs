//! Client của marketplace. Giao thức: docs/MARKETPLACE-API.md.
use crate::manifest::{API, valid_id, version};
use crate::{package, sign};
use anyhow::{Context, Result, bail, ensure};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Marketplace đã thêm. Khoá được ghim lúc thêm: máy chủ đổi khoá thì mọi thứ dừng lại.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Registry {
    pub url: String,
    pub name: String,
    pub key: String,
}

#[derive(Deserialize)]
struct About {
    api: u32,
    name: String,
    key: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    pub downloads: u64,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Page {
    pub items: Vec<Item>,
    /// Số trang kế tiếp.
    pub next: Option<u32>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Detail {
    pub id: String,
    pub versions: Vec<Release>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Release {
    pub version: String,
    pub api: u32,
    /// Tuyệt đối, hoặc tương đối so với địa chỉ marketplace.
    pub url: String,
    pub size: u64,
    pub sha256: String,
    pub sig: String,
    /// Đã thu hồi: không cài mới, bản đang cài bị tắt.
    pub yanked: bool,
}

pub(crate) fn local(url: &str) -> bool {
    let host = url.strip_prefix("http://").unwrap_or("").split(['/', ':', '?', '#']).next().unwrap_or("");
    ["127.0.0.1", "localhost"].contains(&host)
}

/// Chỉ HTTPS; HTTP chỉ dành cho máy chủ thử trên chính máy này.
pub fn normalise(url: &str) -> Result<String> {
    let u = url.trim().trim_end_matches('/');
    ensure!((u.starts_with("https://") && u.len() > 8) || local(u), "Địa chỉ marketplace phải bắt đầu bằng https://");
    ensure!(!u.contains(['?', '#', '@', ' ', '\\']), "Địa chỉ marketplace không hợp lệ");
    Ok(u.into())
}

pub(crate) fn get(url: &str, limit: u64) -> Result<Vec<u8>> {
    let c = ureq::Agent::config_builder().https_only(!local(url)).timeout_global(Some(Duration::from_secs(90))).user_agent("esu-ide").build();
    let mut r = ureq::Agent::new_with_config(c).get(url).call().with_context(|| format!("Không tải được {url}"))?;
    Ok(r.body_mut().with_config().limit(limit).read_to_vec()?)
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

impl Registry {
    /// Đọc tên và khoá để người dùng xác nhận trước khi tin.
    pub fn discover(url: &str) -> Result<Self> {
        let url = normalise(url)?;
        let a: About = serde_json::from_slice(&get(&format!("{url}/v1/registry.json"), 64 << 10)?).context("Đây không phải marketplace của Esu IDE")?;
        ensure!(a.api == 1, "Marketplace dùng giao thức {}, IDE này cần 1", a.api);
        // Câu ký thử không quan trọng; chỉ cần biết khoá đọc được.
        ensure!(base64::Engine::decode(&base64::engine::general_purpose::STANDARD, a.key.trim()).is_ok_and(|k| k.len() == 32), "Khoá của marketplace không hợp lệ");
        Ok(Self { url, name: a.name.chars().filter(|c| !c.is_control()).take(80).collect(), key: a.key.trim().into() })
    }

    fn json<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        serde_json::from_slice(&get(&format!("{}/v1/{path}", self.url), 8 << 20)?).with_context(|| format!("{} trả dữ liệu không đúng giao thức", self.name))
    }

    pub fn search(&self, q: &str, page: u32) -> Result<Page> {
        let mut p: Page = self.json(&format!("extensions?q={}&page={page}", encode(q)))?;
        p.items.retain(|i| valid_id(&i.id) && version(&i.version).is_some());
        p.items.truncate(200);
        Ok(p)
    }

    pub fn detail(&self, id: &str) -> Result<Detail> {
        ensure!(valid_id(id), "id không hợp lệ: {id}");
        let d: Detail = self.json(&format!("extensions/{id}"))?;
        ensure!(d.id == id, "Marketplace trả nhầm extension");
        Ok(d)
    }

    pub(crate) fn download(&self, r: &Release, limit: u64) -> Result<Vec<u8>> {
        ensure!(r.size <= limit, "Gói lớn hơn {} MB", limit >> 20);
        let url = if r.url.contains("://") { r.url.clone() } else { format!("{}/{}", self.url, r.url.trim_start_matches('/')) };
        let b = get(&url, limit)?;
        ensure!(sign::sha256(&b) == r.sha256, "Checksum không khớp, đã bỏ gói vừa tải");
        Ok(b)
    }

    /// Tải và kiểm đủ: chữ ký, checksum, rồi id và version bên trong gói.
    pub fn fetch(&self, id: &str, r: &Release) -> Result<Vec<u8>> {
        sign::verify(&self.key, sign::EXTENSION, &[id, &r.version, &r.sha256], &r.sig)?;
        let b = self.download(r, package::MAX_PACKAGE)?;
        let m = package::inspect(&b)?;
        if m.id != id || m.version != r.version {
            bail!("Nội dung gói là {} {}, không phải {id} {}", m.id, m.version, r.version);
        }
        Ok(b)
    }
}

impl Detail {
    /// Bản mới nhất mà IDE này chạy được.
    pub fn latest(&self) -> Option<&Release> {
        self.versions.iter().filter(|r| !r.yanked && r.api == API && version(&r.version).is_some()).max_by_key(|r| version(&r.version))
    }
}
