//! Extension đã cài trên máy và danh sách marketplace.
use crate::manifest::{Manifest, Permissions, valid_id, version};
use crate::package;
use crate::registry::{Registry, Release};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    registries: Vec<Registry>,
    installed: BTreeMap<String, Entry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub version: String,
    pub enabled: bool,
    /// URL marketplace; trống khi cài từ file.
    #[serde(default)]
    pub source: String,
    /// Quyền người dùng đã đồng ý.
    pub granted: Permissions,
}

pub struct Extensions {
    dir: PathBuf,
    state: State,
    pub loaded: Vec<Loaded>,
}

#[derive(Clone)]
pub struct Loaded {
    pub manifest: Manifest,
    pub entry: Entry,
    pub dir: PathBuf,
    /// Lý do không dùng được, dù đã cài.
    pub error: Option<String>,
}

impl Loaded {
    pub fn active(&self) -> bool {
        self.entry.enabled && self.error.is_none()
    }
}

/// Kết quả kiểm bản mới cho một extension.
#[derive(Clone, Debug)]
pub enum Update {
    Available { id: String, registry: Registry, release: Release },
    Revoked { id: String },
}

impl Extensions {
    pub fn open(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        // Gói đang bung dở khi IDE tắt đột ngột.
        for e in std::fs::read_dir(&dir)?.flatten() {
            if e.file_name().to_string_lossy().starts_with(".tmp-") {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
        let state = match std::fs::read(dir.join("state.json")) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| {
                let _ = std::fs::rename(dir.join("state.json"), dir.join("state.broken.json"));
                State::default()
            }),
            Err(_) => State::default(),
        };
        let mut s = Self { dir, state, loaded: vec![] };
        s.reload();
        Ok(s)
    }

    fn reload(&mut self) {
        self.loaded = self.state.installed.iter().filter(|(id, e)| valid_id(id) && version(&e.version).is_some()).map(|(id, e)| {
            let dir = self.dir.join(id).join(&e.version);
            let m = std::fs::read(dir.join("extension.json")).map_err(Into::into).and_then(|b| Manifest::parse(&b));
            let (manifest, error) = match m {
                Ok(m) if m.id == *id && m.needs().within(&e.granted) => (m, None),
                Ok(m) => (m, Some("Nội dung trên đĩa không khớp với quyền đã cho. Hãy cài lại.".into())),
                Err(err) => (Manifest { id: id.clone(), name: id.clone(), version: e.version.clone(), ..Default::default() }, Some(format!("{err:#}"))),
            };
            Loaded { manifest, entry: e.clone(), dir, error }
        }).collect();
    }

    fn save(&mut self) -> Result<()> {
        let tmp = self.dir.join("state.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&self.state)?)?;
        std::fs::rename(tmp, self.dir.join("state.json"))?;
        self.reload();
        Ok(())
    }

    pub fn registries(&self) -> &[Registry] {
        &self.state.registries
    }

    pub fn add_registry(&mut self, r: Registry) -> Result<()> {
        if let Some(old) = self.state.registries.iter().find(|x| x.url == r.url) {
            ensure!(old.key == r.key, "Marketplace này đã đổi khoá ký. Hãy hỏi người vận hành, rồi gỡ và thêm lại nếu đúng.");
            return Ok(());
        }
        self.state.registries.push(r);
        self.save()
    }

    /// Extension đã cài từ đó vẫn ở lại, chỉ không còn nhận bản mới.
    pub fn remove_registry(&mut self, url: &str) -> Result<()> {
        self.state.registries.retain(|r| r.url != url);
        self.save()
    }

    pub fn get(&self, id: &str) -> Option<&Loaded> {
        self.loaded.iter().find(|l| l.manifest.id == id)
    }

    /// `granted` là những quyền người dùng vừa đồng ý trên màn hình.
    pub fn install(&mut self, bytes: &[u8], source: &str, granted: &Permissions) -> Result<Manifest> {
        let m = package::inspect(bytes)?;
        ensure!(m.needs().within(granted), "Extension cần thêm quyền chưa được đồng ý");
        // id trùng nhưng khác nguồn: không cho nguồn này thay extension của nguồn kia.
        if let Some(old) = self.state.installed.get(&m.id) {
            ensure!(old.source == source || source.is_empty(), "{} đã được cài từ nguồn khác. Gỡ bản cũ trước.", m.id);
        }
        let tmp = self.dir.join(format!(".tmp-{}", m.id));
        let _ = std::fs::remove_dir_all(&tmp);
        package::unpack(bytes, &tmp)?;
        let home = self.dir.join(&m.id);
        let dir = home.join(&m.version);
        std::fs::create_dir_all(&home)?;
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::rename(&tmp, &dir)?;
        let enabled = self.state.installed.get(&m.id).is_none_or(|e| e.enabled);
        let old = self.state.installed.insert(m.id.clone(), Entry { version: m.version.clone(), enabled, source: source.into(), granted: m.needs() });
        self.save()?;
        if let Some(o) = old.filter(|o| o.version != m.version) {
            let _ = std::fs::remove_dir_all(home.join(o.version));
        }
        Ok(m)
    }

    pub fn enable(&mut self, id: &str, on: bool) -> Result<()> {
        self.state.installed.get_mut(id).context("Chưa cài extension này")?.enabled = on;
        self.save()
    }

    pub fn uninstall(&mut self, id: &str) -> Result<()> {
        ensure!(valid_id(id), "id không hợp lệ");
        self.state.installed.remove(id);
        self.save()?;
        std::fs::remove_dir_all(self.dir.join(id)).map_err(Into::into)
    }

    /// Những gì cần để hỏi bản mới ở luồng nền.
    pub fn sources(&self) -> Vec<(String, String, Registry)> {
        self.state.installed.iter().filter_map(|(id, e)| {
            let r = self.state.registries.iter().find(|r| r.url == e.source)?;
            Some((id.clone(), e.version.clone(), r.clone()))
        }).collect()
    }
}

/// Hỏi từng marketplace. Lỗi mạng của một nguồn không chặn các nguồn khác.
pub fn check_updates(sources: Vec<(String, String, Registry)>) -> Vec<Update> {
    sources.into_iter().flat_map(|(id, have, registry)| {
        let Ok(d) = registry.detail(&id) else { return vec![] };
        let mut out = vec![];
        if d.versions.iter().any(|r| r.version == have && r.yanked) {
            out.push(Update::Revoked { id: id.clone() });
        }
        // Chỉ đi lên: máy chủ bị chiếm cũng không ép về bản cũ có lỗi được.
        if let Some(r) = d.latest().filter(|r| version(&r.version) > version(&have)) {
            out.push(Update::Available { id, registry, release: r.clone() });
        }
        out
    }).collect()
}
