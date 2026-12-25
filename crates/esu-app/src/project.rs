//! Trạng thái sống của một dự án. Khi ngủ chỉ còn `ProjectState`.
use crate::agents::Sub;
use crate::language::Doc;
use crate::reader::Reader;
use crate::web::Web;
use crate::term_view::TermView;
use esu_core::account::Profile;
use esu_core::governor::State;
use esu_core::sessions::Live;
use esu_core::store::{ProjectState, View};
use esu_core::symbols::Index;
use esu_core::{agent, codescan, dap, files, git, lsp, malware, progress, security, tasks};
use gpui_kit::component::input::{EditorState, InputState, LineDecorationCollection};
use esu_core::touch::Touch;
use gpui_kit::*;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

pub struct FileTab {
    pub path: PathBuf,
    pub editor: Entity<EditorState>,
    pub language: &'static str,
    pub seen: Option<SystemTime>,
    /// Số dòng lần cuối, để điểm dừng dời theo khi chèn hay xoá dòng.
    pub lines: usize,
    pub dirty: bool,
    pub plain: bool,
    /// File đã bị sửa từ bên ngoài trong khi ở đây có thay đổi chưa lưu.
    pub conflict: bool,
    pub doc: Option<Rc<Doc>>,
    /// Language server đã báo lỗi cho file này; trước đó dùng bộ kiểm có sẵn.
    pub served: bool,
    pub sync: Option<Task<()>>,
    pub marks: LineDecorationCollection,
    /// Đoạn Claude vừa đọc hoặc sửa mà người dùng đang xem, đếm từ 0.
    pub touched: Option<(u32, u32)>,
    pub view: View,
    /// Bản đọc, tạo khi xem lần đầu.
    pub reader: Option<Entity<Reader>>,
    pub _events: Subscription,
}

pub struct DiffTab {
    /// Kho chứa file, tính từ thư mục dự án. `path` tính từ kho.
    pub repo: PathBuf,
    pub path: PathBuf,
    pub staged: bool,
    /// Diff của một commit cũ: mã commit và cha của nó.
    pub commit: Option<(String, Option<String>)>,
    /// So với một file khác thay vì với git; khi đó `path` là đường dẫn đầy đủ.
    pub against: Option<PathBuf>,
    pub hunks: Vec<git::Hunk>,
}

#[derive(Default)]
pub struct CodeScan {
    pub report: Option<Result<codescan::Report, String>>,
    /// Đang quét; bỏ đi là dừng.
    pub running: Option<codescan::Stop>,
    /// Mục đang xem chi tiết.
    pub pick: Option<usize>,
    /// Phần được quét; chỉ quét mã độc mới có loại khác ngoài cả dự án.
    pub scope: malware::Scope,
}

#[derive(Clone, PartialEq, Eq)]
pub enum Page {
    Security,
    /// Kết quả quét mã nguồn.
    Code(codescan::Kind),
    Overview,
    /// Lịch sử commit của mọi nhánh.
    Graph,
    /// Sơ đồ agent của phiên Claude đang hiện.
    Agents,
    Processes,
    Settings,
    Extensions,
    /// MCP server và trình duyệt cho Claude.
    Mcp,
    /// Trang Markdown do extension tạo: tiêu đề và nội dung.
    Report(SharedString, SharedString),
}

/// Ảnh chỉ để xem.
pub struct ImageTab {
    pub path: PathBuf,
    pub image: Arc<Image>,
}

/// Tài liệu chỉ để đọc, như PDF hay Word.
pub struct DocTab {
    pub path: PathBuf,
    pub reader: Entity<Reader>,
    pub seen: Option<SystemTime>,
}

pub enum Tab {
    File(Box<FileTab>),
    Image(ImageTab),
    Doc(DocTab),
    Web(Entity<Web>),
    Sim(Entity<crate::sim::Sim>),
    Diff(DiffTab),
    Page(Page),
}

impl Tab {
    /// File, ảnh hoặc tài liệu đang mở trong tab.
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::File(f) => Some(&f.path),
            Self::Image(i) => Some(&i.path),
            Self::Doc(d) => Some(&d.path),
            _ => None,
        }
    }

    /// Khung đọc đang chiếm cả tab.
    pub fn reading(&self) -> Option<&Entity<Reader>> {
        match self {
            Self::File(f) if f.view == View::Read => f.reader.as_ref(),
            Self::Doc(d) => Some(&d.reader),
            _ => None,
        }
    }
}

pub struct Question {
    pub text: String,
    pub header: String,
    pub options: Vec<(String, String)>,
    pub multi: bool,
    pub chosen: BTreeSet<usize>,
    pub other: Entity<InputState>,
}

pub enum Item {
    /// `before`: tin trả lời cuối cùng trước câu này, là chỗ cắt khi quay lại.
    User { text: String, files: Vec<String>, uuid: Option<String>, before: Option<String> },
    Text(String),
    Thinking { text: String, open: bool },
    Tool { id: String, name: String, detail: String, about: String, touches: Vec<Touch>, lines: usize, result: Option<(String, bool)>, open: bool },
    Note(String),
    Error(String),
    Permission { id: String, agent: String, tool: String, detail: String, input: Value, always: Value, answer: Option<bool> },
    Question { id: String, input: Value, questions: Vec<Question>, answer: Option<bool> },
    Plan { id: String, input: Value, plan: String, answer: Option<bool> },
}

impl Item {
    /// Đang chờ người dùng quyết định.
    pub fn waiting(&self) -> bool {
        matches!(self, Self::Permission { answer: None, .. } | Self::Question { answer: None, .. } | Self::Plan { answer: None, .. })
    }
}

/// Ảnh hoặc PDF chờ gửi.
#[derive(Clone)]
pub struct Attached {
    pub name: String,
    pub block: Value,
}

/// Tab là bản chép của `session` mà Claude Code chưa đặt mã phiên mới, vì chưa gửi câu nào.
#[derive(Clone)]
pub struct Fork {
    pub session: String,
    /// Tên cho phiên mới; trống thì lấy câu đầu tiên. Không đặt thì nó trùng tên phiên gốc.
    pub name: Option<String>,
}

#[derive(Default)]
pub struct Chat {
    pub items: Vec<Item>,
    pub agent: Option<agent::Agent>,
    /// Lần chạy Claude của phiên này. Tiến trình cũ còn gửi nốt vài sự kiện sau khi bị thay.
    pub run: u64,
    /// Tên phiên này với trình duyệt trong app. Giữ nguyên khi Claude được bật lại; trống khi chưa bật lần nào.
    pub who: String,
    pub busy: bool,
    /// Lúc bắt đầu lượt này.
    pub since: Option<Instant>,
    pub session: Option<String>,
    pub model: String,
    pub delta: String,
    pub scroll: ScrollHandle,
    /// Trả lời của `initialize`: lệnh, model và agent dùng được.
    pub info: Option<Rc<Value>>,
    /// Mức suy nghĩ đang áp dụng, theo Claude Code.
    pub effort: String,
    /// Chế độ quyền đang áp dụng, theo Claude Code.
    pub mode: String,
    pub context: Option<Value>,
    pub attached: Vec<Attached>,
    /// Câu gõ trong khi Claude đang bận, gửi khi xong lượt.
    pub queue: Vec<(String, Vec<Attached>)>,
    pub last_reply: Option<String>,
    /// Lần chạy tới cắt hội thoại sau tin này.
    pub rewind_to: Option<String>,
    pub fork: Option<Fork>,
    /// Đã đọc lại lịch sử của `session`.
    pub loaded: bool,
    pub cost: f64,
    /// Tên hiện trên tab. Trống khi chưa hỏi gì.
    pub title: String,
    /// Chữ đang gõ dở, giữ ở đây khi tab không hiện.
    pub draft: String,
    /// Xong việc hoặc cần trả lời trong lúc người dùng không nhìn.
    pub unread: bool,
    /// Lúc tab rời màn hình hoặc xong lượt.
    pub last: Option<Instant>,
    /// Agent mà phiên này sinh ra, cũ trước.
    pub subs: Vec<Sub>,
    /// Agent đang xem thay cho hội thoại chính.
    pub viewing: Option<String>,
    pub sub_scroll: ScrollHandle,
    pub list_scroll: ScrollHandle,
    /// Người dùng đã tự mở hoặc đóng danh sách; `None` là mở khi có agent đang chạy.
    pub subs_open: Option<bool>,
}

impl Chat {
    pub fn blank(&self) -> bool {
        self.session.is_none() && self.fork.is_none() && self.items.is_empty() && !self.busy
    }

    /// Đang làm việc, kể cả khi chỉ còn agent nền chạy. Dừng tiến trình lúc này là mất việc.
    pub fn working(&self) -> bool {
        self.busy || self.subs.iter().any(Sub::running)
    }

    pub fn waiting(&self) -> bool {
        self.items.iter().any(Item::waiting)
    }
}

pub struct Row {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
}

pub struct Diagnostic {
    pub line: u32,
    pub column: u32,
    /// 1 lỗi, 2 cảnh báo, 3 thông tin, 4 gợi ý.
    pub severity: u64,
    pub message: String,
}

pub struct Debugging {
    /// Chưa có khi còn đang khởi động.
    pub session: Option<Arc<dap::Session>>,
    pub thread: Option<i64>,
    pub reason: String,
    pub frames: Vec<dap::Frame>,
    pub variables: Vec<(usize, dap::Variable)>,
    pub output: String,
}

/// Điều thanh dự án cần báo, việc gấp trước.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pulse {
    /// Claude đang chờ trả lời.
    Waiting,
    Working,
    /// Có thay đổi mà người dùng chưa xem.
    News,
    Still,
}

/// Chia các phiên Claude chạy ngoài IDE về dự án chứa thư mục của chúng, dự án nằm sâu nhất thắng.
/// `projects`: thư mục và các phiên do chính IDE chạy, vốn đã biết trạng thái.
pub fn outside(projects: &[(PathBuf, Vec<String>)], live: &[Live]) -> Vec<Option<bool>> {
    let mut out = vec![None; projects.len()];
    for l in live.iter().filter(|l| !projects.iter().any(|p| p.1.contains(&l.session))) {
        let at = projects.iter().enumerate().filter(|(_, p)| l.cwd.starts_with(&p.0)).max_by_key(|(_, p)| p.0.components().count());
        if let Some((i, _)) = at { out[i] = Some(out[i] == Some(true) || l.waiting) }
    }
    out
}

pub struct Project {
    pub id: u64,
    pub root: PathBuf,
    pub name: String,
    pub profile: Option<Profile>,
    pub state: State,
    pub last: Instant,
    pub tabs: Vec<Tab>,
    /// Tab đang làm việc, ở khung nào cũng được.
    pub tab: usize,
    /// File hiện ở khung bên phải, và tab của khung chính trong lúc đang làm việc ở khung bên phải.
    pub split: Option<PathBuf>,
    pub left: usize,
    pub expanded: BTreeSet<PathBuf>,
    pub rows: Vec<Row>,
    pub index: Option<Rc<Vec<String>>>,
    /// Mọi kho trong dự án, kể cả ở thư mục con, và kho đang chọn. `git` là trạng thái của kho đang chọn.
    pub repos: Vec<git::Repo>,
    pub repo: PathBuf,
    pub git: Option<git::Status>,
    /// Tài khoản GitHub đã chọn cho dự án, hoặc lý do chưa áp dụng được.
    pub github: Result<Option<String>, String>,
    /// Nhánh và graph; chỉ đọc khi khung Git hoặc trang graph đang mở.
    pub history: Option<Arc<git::History>>,
    pub history_limit: usize,
    /// Commit đang xem. `None` ở trong là đang đọc.
    pub commit: Option<(String, Option<Result<git::Detail, String>>)>,
    pub terms: Vec<(u64, Entity<TermView>)>,
    pub term: usize,
    /// Tab Claude đang hiện, các tab còn lại, và vị trí của tab đang hiện trong hàng.
    pub chat: Chat,
    pub others: Vec<Chat>,
    pub slot: usize,
    /// Chỉ mục hàm, lớp, trường của dự án, để nhắc lệnh. Rỗng khi dự án ngủ.
    pub symbols: Arc<Index>,
    pub servers: HashMap<&'static str, Arc<lsp::Client>>,
    /// Server chưa cài hoặc đã hỏng: báo một lần, không thử lại liên tục.
    pub missing: BTreeMap<&'static str, String>,
    /// Trong `missing`, những server chỉ là chưa cài: cài xong thì bật.
    pub absent: BTreeSet<&'static str>,
    /// Lượt báo lỗi đang chạy.
    pub checking: Option<Task<()>>,
    pub diagnostics: BTreeMap<PathBuf, (Value, Vec<Diagnostic>)>,
    pub report: Option<Result<security::Report, String>>,
    pub scanning: bool,
    /// Theo thứ tự của `codescan::Kind`.
    pub code: [CodeScan; 3],
    pub progress: Option<progress::Progress>,
    pub tasks: Vec<tasks::Task>,
    pub breakpoints: BTreeMap<PathBuf, BTreeSet<u32>>,
    pub debug: Option<Debugging>,
    /// Bộ nhớ theo nhóm: language server, Claude, còn lại.
    pub ram: [u64; 3],
    /// Claude đang chạy dự án này ở cửa sổ khác, ví dụ VS Code: `true` là đang chờ trả lời.
    pub outside: Option<bool>,
    /// Có thay đổi từ lúc người dùng rời dự án, và dấu vân tay để nhận ra.
    pub news: bool,
    /// Quyền và tab web của từng phiên Claude, theo tên phiên.
    pub web: HashMap<String, Rc<std::cell::RefCell<crate::web::Seat>>>,
    /// MCP server theo lần hỏi Claude Code gần nhất.
    pub servers_seen: Option<Vec<crate::servers::Server>>,
    pub print: Option<u64>,
    pub saved: ProjectState,
}

impl Project {
    pub fn new(id: u64, saved: ProjectState) -> Self {
        let tab = |s: &String| Chat { session: Some(s.clone()), ..Default::default() };
        let slot = saved.chats.iter().position(|s| Some(s) == saved.session.as_ref());
        Self {
            id,
            name: saved.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".into()),
            root: saved.root.clone(),
            profile: saved.profile.clone(),
            state: State::Asleep,
            last: Instant::now(),
            tabs: vec![],
            tab: 0,
            split: None,
            left: 0,
            expanded: saved.expanded.iter().cloned().collect(),
            rows: vec![],
            index: None,
            repos: vec![],
            repo: saved.repo.clone(),
            git: None,
            github: Ok(esu_core::github::name(&saved.root)),
            history: None,
            history_limit: crate::git_view::PAGE,
            commit: None,
            terms: vec![],
            term: 0,
            chat: Chat { session: saved.session.clone(), ..Default::default() },
            others: saved.chats.iter().filter(|s| Some(*s) != saved.session.as_ref()).map(tab).collect(),
            slot: slot.unwrap_or(saved.chats.len()),
            symbols: Arc::new(Index::new(&saved.root)),
            servers: HashMap::new(),
            missing: BTreeMap::new(),
            absent: BTreeSet::new(),
            checking: None,
            diagnostics: BTreeMap::new(),
            report: None,
            scanning: false,
            code: Default::default(),
            progress: None,
            tasks: vec![],
            breakpoints: BTreeMap::new(),
            debug: None,
            ram: [0; 3],
            outside: None,
            news: false,
            web: HashMap::new(),
            servers_seen: None,
            print: None,
            saved,
        }
    }

    /// Hai chữ hiện trên cột dự án.
    pub fn initials(&self) -> String {
        let words: Vec<_> = self.name.split(['-', '_', ' ', '.']).filter(|w| !w.is_empty()).collect();
        let s: String = match words[..] {
            [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
            [a] => a.chars().take(2).collect(),
            _ => "?".into(),
        };
        s.to_uppercase()
    }

    pub fn list(&mut self) {
        fn walk(dir: &Path, depth: usize, open: &BTreeSet<PathBuf>, out: &mut Vec<Row>) {
            for e in files::list(dir) {
                let inside = e.is_dir && open.contains(&e.path);
                let path = e.path.clone();
                out.push(Row { path: e.path, name: e.name, depth, is_dir: e.is_dir });
                if inside {
                    walk(&path, depth + 1, open, out);
                }
            }
        }
        self.rows.clear();
        walk(&self.root, 0, &self.expanded, &mut self.rows);
    }

    pub fn file(&self) -> Option<&FileTab> {
        match self.tabs.get(self.tab) {
            Some(Tab::File(f)) => Some(f),
            _ => None,
        }
    }

    /// Tab ở khung bên phải, khi khung chính còn tab để hiện.
    pub fn split_ix(&self) -> Option<usize> {
        let s = self.split.as_deref()?;
        self.tabs.iter().position(|t| t.path() == Some(s)).filter(|_| self.tabs.len() > 1)
    }

    /// Tab đang hiện ở khung chính.
    pub fn main_ix(&self) -> usize {
        let s = self.split_ix();
        [self.tab, self.left].into_iter().chain((0..self.tabs.len()).rev()).find(|i| *i < self.tabs.len() && Some(*i) != s).unwrap_or(0)
    }

    pub fn find(&mut self, path: &Path) -> Option<&mut FileTab> {
        self.tabs.iter_mut().find_map(|t| match t {
            Tab::File(f) if f.path == path => Some(&mut **f),
            _ => None,
        })
    }

    /// Tab đang xem là trang này.
    pub fn on_page(&self, page: &Page) -> bool {
        matches!(self.tabs.get(self.tab), Some(Tab::Page(x)) if x == page)
    }

    pub fn repo_root(&self) -> PathBuf {
        self.root.join(&self.repo)
    }

    /// Kho chứa file này; đường dẫn tính từ thư mục dự án.
    pub fn repo_of(&self, rel: &Path) -> Option<&git::Repo> {
        self.repos.iter().filter(|r| rel.starts_with(&r.dir)).max_by_key(|r| r.dir.components().count())
    }

    pub fn change_count(&self) -> usize {
        self.repos.iter().map(|r| r.status.files.len()).sum()
    }

    /// Cập nhật một kho, hoặc thay cả danh sách. Kho đang chọn mất thì chọn kho khác.
    pub fn set_repos(&mut self, all: Vec<git::Repo>) {
        self.repos = all;
        if !self.repos.iter().any(|r| r.dir == self.repo) {
            let pick = self.repos.iter().find(|r| r.dir.as_os_str().is_empty() || !r.status.files.is_empty()).or(self.repos.first());
            self.repo = pick.map(|r| r.dir.clone()).unwrap_or_default();
            (self.history, self.commit) = (None, None);
        }
        self.git = self.repos.iter().find(|r| r.dir == self.repo).map(|r| r.status.clone());
    }

    /// Mọi tab Claude theo thứ tự trên màn hình.
    pub fn chats(&self) -> impl Iterator<Item = &Chat> {
        self.others[..self.slot].iter().chain([&self.chat]).chain(&self.others[self.slot..])
    }

    pub fn chats_mut(&mut self) -> impl Iterator<Item = &mut Chat> {
        let (a, b) = self.others.split_at_mut(self.slot);
        a.iter_mut().chain([&mut self.chat]).chain(b)
    }

    /// Đưa tab thứ `i` lên làm tab đang hiện.
    pub fn show_chat(&mut self, i: usize) {
        if i != self.slot && i <= self.others.len() {
            self.others.insert(self.slot, std::mem::take(&mut self.chat));
            self.chat = self.others.remove(i);
            self.slot = i;
        }
    }

    /// Bỏ mọi tab trừ tab đang hiện; trả về để dừng ở luồng nền.
    pub fn drop_others(&mut self) -> Vec<Chat> {
        self.slot = 0;
        std::mem::take(&mut self.others)
    }

    pub fn busy(&self, cx: &App) -> bool {
        self.chats().any(Chat::working) || self.debug.is_some() || self.scanning || self.code.iter().any(|s| s.running.is_some()) || self.terms.iter().any(|t| !t.1.read(cx).exited && t.1.read(cx).term.busy())
    }

    pub fn pulse(&self) -> Pulse {
        if self.outside == Some(true) || self.chats().any(Chat::waiting) { Pulse::Waiting }
        else if self.outside.is_some() || self.chats().any(Chat::working) { Pulse::Working }
        else if self.news || self.chats().any(|c| c.unread) { Pulse::News }
        else { Pulse::Still }
    }

    /// Như `pulse`, tính cả câu hỏi đang đợi ở tab web.
    pub fn pulse_now(&self, cx: &App) -> Pulse {
        if self.web_asks(cx).is_some() { Pulse::Waiting } else { self.pulse() }
    }

    pub fn rel<'a>(&self, p: &'a Path) -> &'a Path {
        p.strip_prefix(&self.root).unwrap_or(p)
    }

    pub fn problems(&self) -> (usize, usize) {
        let n = |s| self.diagnostics.values().flat_map(|d| &d.1).filter(|d| d.severity == s).count();
        (n(1), n(2))
    }
}

#[cfg(test)]
mod tests {
    use super::{Live, Project, Pulse, outside};

    #[test]
    fn chat_tabs_keep_order() {
        let saved = serde_json::from_value(serde_json::json!({"root": "/x", "profile": null, "session": "b", "chats": ["a", "b", "c"]})).unwrap();
        let mut p = Project::new(1, saved);
        let row = |p: &Project| p.chats().map(|c| c.session.clone().unwrap()).collect::<String>();
        for (i, s) in [(1, "b"), (0, "a"), (2, "c"), (2, "c"), (9, "c"), (1, "b")] {
            p.show_chat(i);
            assert_eq!((row(&p).as_str(), p.chat.session.as_deref()), ("abc", Some(s)));
        }
        assert_eq!(p.chats_mut().count(), 3);
    }

    #[test]
    fn rail_shows_the_most_urgent() {
        let mut p = Project::new(1, serde_json::from_value(serde_json::json!({"root": "/x", "profile": null})).unwrap());
        assert_eq!(p.pulse(), Pulse::Still);
        p.news = true;
        assert_eq!(p.pulse(), Pulse::News);
        p.chat.busy = true;
        assert_eq!(p.pulse(), Pulse::Working);
        p.outside = Some(true);
        assert_eq!(p.pulse(), Pulse::Waiting);
        (p.outside, p.chat.busy, p.news, p.chat.unread) = (None, false, false, true);
        assert_eq!(p.pulse(), Pulse::News);
    }

    #[test]
    fn outside_sessions_find_their_project() {
        let live = |s: &str, cwd: &str, waiting| Live { session: s.into(), cwd: cwd.into(), waiting };
        let all = [("/a".into(), vec!["mine".to_string()]), ("/a/b".into(), vec![]), ("/ab".into(), vec![]), ("/c".into(), vec![])];
        let got = outside(&all, &[live("mine", "/a", false), live("1", "/a/b/src", false), live("2", "/ab", true), live("3", "/ab", false), live("4", "/other", false)]);
        assert_eq!(got, [None, Some(false), Some(true), None]);
    }
}
