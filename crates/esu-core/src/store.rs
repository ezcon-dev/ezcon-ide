//! Lưu trạng thái và bản nháp ra đĩa. Dự án ngủ chỉ còn tồn tại ở đây.
use crate::account::Profile;
use crate::governor::{Policy, State};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Cách xem một tài liệu có mã nguồn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum View {
    #[default]
    Source,
    /// Mã nguồn bên trái, bản đọc bên phải.
    Both,
    Read,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabState {
    pub path: PathBuf,
    pub cursor: usize,
    pub scroll: f32,
    /// Tên file bản nháp khi có thay đổi chưa lưu.
    pub draft: Option<String>,
    pub view: View,
    /// Tab trang web: địa chỉ đang mở, khi đó `path` trống.
    pub url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectState {
    pub root: PathBuf,
    pub profile: Option<Profile>,
    #[serde(default = "asleep")]
    pub state: State,
    #[serde(default)]
    pub tabs: Vec<TabState>,
    #[serde(default)]
    pub active_tab: usize,
    #[serde(default)]
    pub expanded: Vec<PathBuf>,
    /// Phiên Claude gần nhất, để mở lại bằng `--resume`.
    #[serde(default)]
    pub session: Option<String>,
    /// Các tab Claude đang mở, theo thứ tự, gồm cả `session`.
    #[serde(default)]
    pub chats: Vec<String>,
    /// Kho git đang chọn, tính từ thư mục dự án.
    #[serde(default)]
    pub repo: PathBuf,
    /// Cho Claude Desktop đọc dự án này qua MCP. Mặc định tắt.
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub claude: ClaudeOptions,
    #[serde(default)]
    pub bookmarks: Vec<String>,
}

/// Lựa chọn cho Claude Code trong một dự án; trống là theo mặc định của tài khoản.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClaudeOptions {
    pub model: Option<String>,
    pub effort: Option<String>,
    pub mode: Option<String>,
    /// Không cho Claude dùng trình duyệt trong app.
    pub no_browser: bool,
    /// Cho Claude dùng Chrome của người dùng, qua tiện ích Claude in Chrome.
    pub chrome: bool,
    /// Trang ngoài máy này mà người dùng luôn cho Claude dùng.
    pub sites: Vec<String>,
}

fn asleep() -> State {
    State::Asleep
}

/// Kích thước các khung phụ, tính bằng điểm ảnh logic.
#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub side: f32,
    pub chat: f32,
    pub panel: f32,
}

impl Default for Layout {
    fn default() -> Self {
        Self { side: 264., chat: 440., panel: 260. }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub projects: Vec<ProjectState>,
    pub active: usize,
    pub policy: Policy,
    pub layout: Layout,
    /// Mã ngôn ngữ giao diện; trống thì theo hệ thống.
    pub language: String,
    pub theme: String,
    /// Mở tài liệu là thấy mã nguồn, thay vì bản đọc.
    pub source_first: bool,
    /// Mở link web ngay trong app. `None` là chưa chọn.
    pub links_here: Option<bool>,
    /// Nhắc phần tiếp theo khi gõ prompt. Tắt sẵn: chữ chưa gửi cũng tới Claude và tốn hạn mức.
    pub prompt_hints: bool,
    pub cve: CveSettings,
    /// Tài khoản Claude người dùng đã tự kết nối. `None` là dữ liệu từ bản cũ.
    pub accounts: Option<Vec<Profile>>,
    /// Tắt việc tự hỏi bản mới của IDE.
    pub no_update_check: bool,
}

impl AppState {
    /// Bản cũ chưa có danh sách: chỉ giữ những tài khoản người dùng đã gắn cho dự án.
    pub fn connected(&self) -> Vec<Profile> {
        self.accounts.clone().unwrap_or_else(|| {
            let mut out: Vec<Profile> = vec![];
            for p in self.projects.iter().filter_map(|p| p.profile.as_ref()) {
                if !out.contains(p) {
                    out.push(p.clone());
                }
            }
            out
        })
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct CveSettings {
    pub auto: bool,
    pub hours: u32,
    /// Lần cập nhật dữ liệu gần nhất, giây Unix.
    pub updated: i64,
}

impl Default for CveSettings {
    fn default() -> Self {
        Self { auto: true, hours: 6, updated: 0 }
    }
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn open(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(dir.join("drafts"))?;
        Ok(Self { dir })
    }

    pub fn default_dir(home: &Path) -> PathBuf {
        crate::os::data_dir(home)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn load(&self) -> AppState {
        let path = self.dir.join("state.json");
        let Ok(text) = std::fs::read(&path) else { return AppState::default() };
        serde_json::from_slice(&text).unwrap_or_else(|_| {
            // Giữ lại file hỏng để còn cứu được, không ghi đè im lặng.
            let _ = std::fs::rename(&path, self.dir.join("state.broken.json"));
            AppState::default()
        })
    }

    pub fn save(&self, state: &AppState) -> Result<()> {
        self.write("state.json", &serde_json::to_vec_pretty(state)?)
    }

    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        use std::io::Write;
        let tmp = self.dir.join(format!("{name}.tmp"));
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(tmp, self.dir.join(name))?;
        Ok(())
    }

    /// Tên ổn định theo đường dẫn, nên lưu lại nhiều lần chỉ tốn một file.
    pub fn save_draft(&self, path: &Path, text: &str) -> Result<String> {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in path.as_os_str().as_encoded_bytes() {
            h = (h ^ u64::from(*b)).wrapping_mul(0x100000001b3);
        }
        let name = format!("{h:016x}");
        self.write(&format!("drafts/{name}"), text.as_bytes())?;
        Ok(name)
    }

    pub fn load_draft(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.join("drafts").join(name)).ok()
    }

    pub fn drop_draft(&self, name: &str) {
        let _ = std::fs::remove_file(self.dir.join("drafts").join(name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_and_drafts_survive_reopen() {
        let d = crate::files::test_dir("store");
        let s = Store::open(d.clone()).unwrap();
        let draft = s.save_draft(Path::new("/p/a.go"), "chưa lưu: đặng").unwrap();
        let p = ProjectState {
            root: "/p".into(),
            profile: None,
            state: State::Asleep,
            tabs: vec![TabState { path: "/p/a.go".into(), cursor: 7, scroll: 1.5, draft: Some(draft.clone()), view: View::Both, url: None }, TabState { url: Some("https://a.b".into()), ..Default::default() }],
            active_tab: 0,
            expanded: vec![],
            session: Some("s1".into()),
            chats: vec!["s1".into()],
            repo: "api".into(),
            shared: true,
            claude: ClaudeOptions { effort: Some("low".into()), ..Default::default() },
            bookmarks: vec!["b".into()],
        };
        s.save(&AppState { projects: vec![p.clone()], ..Default::default() }).unwrap();
        let s = Store::open(d.clone()).unwrap();
        assert_eq!(s.load().projects, [p]);
        assert_eq!(s.load_draft(&draft).unwrap(), "chưa lưu: đặng");
        std::fs::write(d.join("state.json"), "{hỏng").unwrap();
        assert!(s.load().projects.is_empty());
        assert!(d.join("state.broken.json").exists());
    }
}
