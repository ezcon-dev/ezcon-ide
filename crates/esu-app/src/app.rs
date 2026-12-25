//! Toàn bộ thao tác của IDE. Phần vẽ ở `view.rs`.
use crate::chat::{Menu, ModelMenu, Past};
use crate::ext::Market;
use crate::i18n::{t, tr};
use crate::language::{Assist, Doc};
use crate::project::*;
use crate::reader::Reader;
use crate::sim::Sim;
use crate::web::Web;
use crate::term_view::TermView;
use crate::ui;
use esu_core::account::{self, Profile};
use esu_core::desktop::Link;
use esu_core::governor::{self, Action as Reclaim, Load, Policy, State};
use esu_core::search::{self, Query};
use esu_core::store::{AppState, CveSettings, Layout, ProjectState, Store, TabState, View};
use esu_core::term::{self, Terminal};
use esu_core::touch::{self, Touch};
use esu_core::{agent, codescan, dap, files, git, lsp, malware, process, progress, security, sessions, tasks};
use esu_doc::Kind;
use esu_ext::install::Extensions;
use gpui_kit::component::input::{EditorState, InputEvent, InputState, LineDecoration, LineDecorationProvider, RopeExt as _, TextareaState};
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// File chạy và danh tính của nó lúc khởi động, để biết app có bị thay khi đang chạy không.
static STARTED_FROM: OnceLock<(PathBuf, (u64, u64))> = OnceLock::new();

fn file_id(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    return path.metadata().ok().map(|m| { use std::os::unix::fs::MetadataExt; (m.dev(), m.ino()) });
    // Windows không cho thay file đang chạy.
    #[cfg(not(unix))]
    { let _ = path; None }
}

/// Gắn bộ nhắc lệnh vào editor.
fn plug(a: Rc<Assist>, editor: &Entity<EditorState>, cx: &mut Context<Esu>) {
    let this = cx.weak_entity();
    editor.update(cx, |e, _| {
        let l = e.lsp_mut();
        l.completion_menu.max_width = px(460.);
        // Chữ đang gõ có thể mang dấu mở đầu, như `.` hay `/`.
        l.set_completion_highlighter(Rc::new(|q, i| gpui_kit::component::input::highlight_characters(q.trim_start_matches(['.', ':', '>', '<', '/', '"', '\'']), i)));
        l.completion_provider = Some(a.clone());
        l.hover_provider = Some(a.clone());
        l.definition_provider = Some(a);
        l.show_document = Some(Rc::new(move |s, window, cx| {
            let Some(path) = lsp::from_uri(s.uri.as_str()) else { return false };
            let at = s.selection.map(|r| (r.start.line, r.start.character));
            let this = this.clone();
            // Editor đang được cập nhật ở đây, nên mở file ở lượt sau.
            window.defer(cx, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.open(&path, at, None, window, cx));
            });
            true
        }));
    });
}

/// Bộ tô màu dùng cho một ngôn ngữ; Vue và Svelte tô như HTML.
fn paint(language: &'static str) -> &'static str {
    match language { "vue" | "svelte" => "html", l => l }
}

fn image_format(path: &Path) -> Option<ImageFormat> {
    Some(match path.extension()?.to_str()?.to_lowercase().as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "bmp" => ImageFormat::Bmp,
        "ico" => ImageFormat::Ico,
        "tif" | "tiff" => ImageFormat::Tiff,
        "ppm" | "pgm" | "pbm" | "pnm" => ImageFormat::Pnm,
        _ => return None,
    })
}

/// Gọi một lần khi khởi động.
pub fn remember_executable() {
    if let Some((p, id)) = std::env::current_exe().ok().and_then(|p| file_id(&p).map(|id| (p, id))) {
        let _ = STARTED_FROM.set((p, id));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Simulator, QuickOpen, Commands, OpenFolder, Save, SaveAll, CloseTab, NextTab, PrevTab, GotoLine, Symbols, AllSymbols, Suggest, Format, Rename, UndoRename, References, LanguageServers,
    Explorer, Search, Git, Debug, Security, Processes, Overview, Settings, ToggleSide, TogglePanel, ToggleChat, NewTerminal,
    CloseTerminal, RunTask, ScanCves, UpdateCves, AskClaudeCves, ScanCode, ScanSecrets, ScanMalware, ScanPull, NewChat, StopClaude, Account, Branch, Github, GithubLogin, NewBranch, Graph, AgentGraph, About, Update, Licenses, SleepProject, RemoveProject,
    StartDebug, StopDebug, StepOver, StepIn, StepOut, Breakpoint, NewFile, DeleteFile, RefreshTree, Dismiss, OpenInClaude,
    OpenInDesktop, NewAccount, AccountFolder, FindAccounts, Extensions, InstallExt, AddMarket, Mcp, Language, Theme, History, ClaudeMode, Read, ReadBeside, Browse,
}

#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = esu, no_json)]
pub struct Do(pub Cmd);

#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = esu, no_json)]
pub struct Switch(pub usize);

/// Tên hiện trong Command Palette và phím tắt giống VS Code.
pub const COMMANDS: [(Cmd, &str, &str); 78] = [
    (Cmd::QuickOpen, "Mở nhanh file", "cmd-p"),
    (Cmd::Commands, "Hiện mọi lệnh", "cmd-shift-p"),
    (Cmd::OpenFolder, "File: Thêm thư mục dự án", "cmd-o"),
    (Cmd::NewFile, "File: Tạo file mới", "cmd-n"),
    (Cmd::Save, "File: Lưu", "cmd-s"),
    (Cmd::SaveAll, "File: Lưu tất cả", "cmd-alt-s"),
    (Cmd::DeleteFile, "File: Chuyển file đang mở vào Thùng rác", ""),
    (Cmd::CloseTab, "File: Đóng tab", "cmd-w"),
    (Cmd::NextTab, "Tab kế tiếp", "ctrl-tab"),
    (Cmd::PrevTab, "Tab trước", "ctrl-shift-tab"),
    (Cmd::GotoLine, "Đi tới dòng", "ctrl-g"),
    (Cmd::Symbols, "Đi tới ký hiệu trong file", "cmd-shift-o"),
    (Cmd::AllSymbols, "Đi tới ký hiệu trong dự án", "cmd-t"),
    (Cmd::Suggest, "Nhắc lệnh tại con trỏ", "ctrl-space"),
    (Cmd::Format, "Định dạng file", "shift-alt-f"),
    (Cmd::Rename, "Đổi tên ký hiệu", "f2"),
    (Cmd::UndoRename, "Hoàn tác đổi tên", ""),
    (Cmd::LanguageServers, "Cài language server cho dự án", ""),
    (Cmd::References, "Tìm mọi nơi dùng", "shift-f12"),
    (Cmd::Explorer, "Xem: Explorer", "cmd-shift-e"),
    (Cmd::Search, "Xem: Tìm trong dự án", "cmd-shift-f"),
    (Cmd::Git, "Xem: Source Control", "ctrl-shift-g"),
    (Cmd::Debug, "Xem: Chạy và debug", "cmd-shift-d"),
    (Cmd::Security, "Xem: Bảo mật", ""),
    (Cmd::Processes, "Xem: Tiến trình và RAM", ""),
    (Cmd::Overview, "Xem: Tổng quan mọi dự án", ""),
    (Cmd::Read, "Xem: Đọc tài liệu / mã nguồn", "cmd-shift-v"),
    (Cmd::ReadBeside, "Xem: Bản đọc bên cạnh mã nguồn", ""),
    (Cmd::Browse, "Xem: Trang web", ""),
    (Cmd::Simulator, "Xem: Simulator iOS và Android", ""),
    (Cmd::Settings, "Cài đặt", "cmd-,"),
    (Cmd::ToggleSide, "Xem: Ẩn/hiện thanh bên", "cmd-b"),
    (Cmd::TogglePanel, "Xem: Ẩn/hiện bảng dưới", "cmd-j"),
    (Cmd::ToggleChat, "Xem: Ẩn/hiện Claude Code", "cmd-alt-b"),
    (Cmd::NewTerminal, "Terminal: Mở terminal mới", "ctrl-shift-`"),
    (Cmd::CloseTerminal, "Terminal: Đóng terminal", ""),
    (Cmd::RunTask, "Task: Chạy lệnh của dự án", "cmd-shift-b"),
    (Cmd::ScanCves, "Bảo mật: Quét CVE dự án này", ""),
    (Cmd::UpdateCves, "Bảo mật: Cập nhật dữ liệu CVE", ""),
    (Cmd::AskClaudeCves, "Bảo mật: Nhờ Claude phân tích", ""),
    (Cmd::ScanCode, "Bảo mật: Quét mã nguồn theo OWASP Top 10", ""),
    (Cmd::ScanSecrets, "Bảo mật: Tìm khoá và mật khẩu bị lộ", ""),
    (Cmd::ScanMalware, "Bảo mật: Tìm mã độc trong dự án", ""),
    (Cmd::ScanPull, "Bảo mật: Tìm mã độc trong pull request hoặc nhánh", ""),
    (Cmd::NewChat, "Claude: Phiên mới", ""),
    (Cmd::StopClaude, "Claude: Dừng trả lời", ""),
    (Cmd::Account, "Claude: Chọn tài khoản cho dự án", ""),
    (Cmd::NewAccount, "Claude: Đăng nhập tài khoản mới", ""),
    (Cmd::AccountFolder, "Claude: Kết nối thư mục cấu hình có sẵn", ""),
    (Cmd::FindAccounts, "Claude: Tìm tài khoản trên máy", ""),
    (Cmd::OpenInClaude, "Claude: Tiếp tục phiên này trong terminal", ""),
    (Cmd::OpenInDesktop, "Claude: Tiếp tục phiên này trong Claude Desktop", ""),
    (Cmd::History, "Claude: Lịch sử phiên", ""),
    (Cmd::ClaudeMode, "Claude: Đổi chế độ quyền", ""),
    (Cmd::Mcp, "Claude: MCP server và trình duyệt", ""),
    (Cmd::Extensions, "Xem: Extension", "cmd-shift-x"),
    (Cmd::InstallExt, "Extension: Cài từ file .esuext", ""),
    (Cmd::AddMarket, "Extension: Thêm marketplace", ""),
    (Cmd::Language, "Cài đặt: Đổi ngôn ngữ", ""),
    (Cmd::About, "Trợ giúp: Thông tin về Esu IDE", ""),
    (Cmd::Update, "Trợ giúp: Kiểm tra bản mới", ""),
    (Cmd::Licenses, "Trợ giúp: Phần mềm đi kèm", ""),
    (Cmd::Theme, "Cài đặt: Đổi bộ màu", ""),
    (Cmd::Branch, "Git: Chuyển nhánh", ""),
    (Cmd::Github, "Git: Chọn tài khoản GitHub cho dự án", ""),
    (Cmd::GithubLogin, "Git: Đăng nhập tài khoản GitHub", ""),
    (Cmd::NewBranch, "Git: Tạo nhánh mới", ""),
    (Cmd::Graph, "Git: Xem graph", ""),
    (Cmd::AgentGraph, "Claude: Xem sơ đồ agent", ""),
    (Cmd::SleepProject, "Dự án: Cho ngủ", ""),
    (Cmd::RemoveProject, "Dự án: Đóng", "cmd-shift-w"),
    (Cmd::RefreshTree, "Explorer: Nạp lại", ""),
    (Cmd::StartDebug, "Debug: Bắt đầu hoặc chạy tiếp", "f5"),
    (Cmd::StopDebug, "Debug: Dừng", "shift-f5"),
    (Cmd::StepOver, "Debug: Bước qua", "f10"),
    (Cmd::StepIn, "Debug: Bước vào", "f11"),
    (Cmd::StepOut, "Debug: Bước ra", "shift-f11"),
    (Cmd::Breakpoint, "Debug: Bật/tắt điểm dừng ở dòng này", "f9"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Explorer,
    Search,
    Git,
    Debug,
    Security,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Problems,
    Terminal,
    Debug,
}

#[derive(Clone)]
pub enum Pick {
    File(PathBuf),
    Command(Cmd),
    Account(Option<Profile>),
    /// Dự án và tài khoản GitHub; không có là theo mặc định của máy.
    Github(u64, Option<String>),
    Connect(Profile),
    Task(tasks::Task),
    Branch(String, git::RefKind),
    Location(PathBuf, u32, u32),
    Debug(&'static str, PathBuf),
    Rewind(String),
    ClaudeMode(&'static str),
    Insert(String),
    Send(String),
    Ext(String, String),
    Language(String),
    Theme(String),
    OpenWith(PathBuf, crate::file_menu::With),
    /// Kho, file tính từ kho, và commit; không có commit là thay đổi chưa commit.
    Diff(PathBuf, PathBuf, Option<(String, Option<String>)>),
    /// Chỉ để xem.
    None,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Pick,
    Files,
    /// Ký hiệu của cả dự án, tìm lại theo từng chữ gõ.
    Symbols,
    Line,
    Rename,
    NewFile,
    NewFolder,
    RenameFile,
    Market,
    NewAccount,
    NewBranch,
    /// Số pull request, hoặc một nhánh trong danh sách.
    ScanPull,
}

pub struct Palette {
    pub mode: Mode,
    pub all: Vec<(SharedString, SharedString, Pick)>,
    /// Vị trí trong `all` của những mục còn khớp.
    pub shown: Vec<usize>,
    pub index: usize,
    pub scroll: UniformListScrollHandle,
    before: Option<FocusHandle>,
}

pub enum Msg {
    Term(u64, Vec<term::Event>),
    /// Lần chạy và sự kiện của nó.
    Agent(u64, agent::Event),
    /// Tiến trình nhắc prompt.
    Hint(u64, agent::Event),
    Lsp(lsp::Event),
    Dap(dap::Event),
    /// Câu hỏi từ MCP server qua `ide.sock`.
    Ask(Value, std::sync::mpsc::Sender<Value>),
}

struct Marks(Vec<LineDecoration>);

impl LineDecorationProvider for Marks {
    fn line_decorations(&self, rows: std::ops::Range<usize>, _: &App) -> Vec<LineDecoration> {
        self.0.iter().filter(|d| rows.contains(&d.row())).cloned().collect()
    }

    fn has_gutter_icons(&self) -> bool {
        true
    }
}

pub struct Esu {
    pub(crate) store: Store,
    pub policy: Policy,
    pub layout: Layout,
    /// Tài khoản đã kết nối.
    pub profiles: Vec<Profile>,
    pub sign_ins: std::collections::HashMap<PathBuf, account::SignIn>,
    pub hub: crate::github::Hub,
    pub claude: Option<PathBuf>,
    /// Lần đổi tên gần nhất, để hoàn tác được trên mọi file.
    pub renamed: Option<crate::inspect::Renamed>,
    pub projects: Vec<Project>,
    pub active: usize,
    pub side: Side,
    pub side_open: bool,
    pub panel: Panel,
    pub panel_open: bool,
    pub chat_open: bool,
    pub palette: Option<Palette>,
    pub palette_input: Entity<InputState>,
    pub search_input: Entity<InputState>,
    pub search: Query,
    pub results: Option<Result<search::Results, String>>,
    pub searching: bool,
    search_stop: Arc<AtomicBool>,
    pub commit_input: Entity<TextareaState>,
    pub chat_input: Entity<TextareaState>,
    pub message: Option<(String, bool)>,
    pub shell_ram: u64,
    pub updating: bool,
    /// Cập nhật chính IDE.
    pub updater: crate::update::Updater,
    pub focus: FocusHandle,
    pub(crate) tx: async_channel::Sender<(u64, Msg)>,
    pub menu: Option<Menu>,
    /// Dự án vừa bấm chuột phải: ẩn chú thích để không đè lên menu.
    pub rail_menu: Option<u64>,
    /// Dòng đang chọn trong Explorer, file chờ so sánh, và file đang cắt hoặc chép (cắt là `true`).
    pub tree_pick: Option<PathBuf>,
    pub tree_focus: FocusHandle,
    pub tree_scroll: UniformListScrollHandle,
    pub compare: Option<PathBuf>,
    pub file_clip: Option<(PathBuf, bool)>,
    /// Bảng thông tin phiên bản đang mở.
    pub about: bool,
    pub about_copied: bool,
    pub menu_bar: Option<Entity<gpui_kit::component::menu::AppMenuBar>>,
    /// Bảng chọn model đang mở.
    pub models_menu: Option<ModelMenu>,
    /// Bảng lịch sử phiên.
    pub past: Option<Past>,
    pub chat_tabs: ScrollHandle,
    /// Khung Git đang mở phần nào: nhánh, graph.
    pub git_open: [bool; 2],
    /// Vị trí cuộn của graph trong thanh bên và trong tab.
    pub graph_scroll: [UniformListScrollHandle; 2],
    pub repo_scroll: UniformListScrollHandle,
    /// Commit làm gốc cho nhánh sắp tạo.
    pub branch_from: Option<String>,
    git_soon: Option<Task<()>>,
    /// Gửi kèm tên file đang mở và đoạn đang chọn cho Claude.
    pub include_file: bool,
    pub hint: crate::hint::Hint,
    pub language: String,
    pub theme: String,
    /// Mở tài liệu là thấy mã nguồn, thay vì bản đọc.
    pub source_first: bool,
    /// Mở link web ngay trong app; `None` là theo mặc định của hệ điều hành.
    pub links_here: Option<bool>,
    /// Máy ảo do Esu bật trong lần chạy này: thoát app thì tắt chúng.
    pub sims: std::collections::HashMap<String, esu_sim::Device>,
    /// Đang có menu chuột phải phủ lên vùng giữa: 1 là vừa mở, 2 là đã bấm lần nữa. Trang web phải ẩn trong lúc đó.
    pub cover: u8,
    pub cve: CveSettings,
    /// Chưa cập nhật lại trước lúc này.
    pub cve_retry: i64,
    pub new_cves: usize,
    pub ext: Extensions,
    pub market: Market,
    pub ext_input: Entity<InputState>,
    pub server_form: crate::servers::Form,
    pub desktop: Link,
    next: u64,
    _keep: Vec<Subscription>,
}

/// Chuyển sự kiện từ luồng nền vào vòng lặp giao diện.
pub(crate) fn bridge<T: Send + 'static>(to: async_channel::Sender<(u64, Msg)>, id: u64, wrap: impl Fn(T) -> Msg + Send + 'static) -> std::sync::mpsc::Sender<T> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for e in rx {
            if to.send_blocking((id, wrap(e))).is_err() {
                return;
            }
        }
    });
    tx
}

/// Terminal có thể in hàng nghìn lần mỗi giây: gom lại, vẽ tối đa ~60 lần.
fn bridge_term(to: async_channel::Sender<(u64, Msg)>, id: u64, term: u64) -> std::sync::mpsc::Sender<term::Event> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            std::thread::sleep(Duration::from_millis(16));
            let mut all = vec![first];
            for e in rx.try_iter() {
                if e != term::Event::Dirty || !all.contains(&term::Event::Dirty) {
                    all.push(e);
                }
            }
            if to.send_blocking((id, Msg::Term(term, all))).is_err() {
                return;
            }
        }
    });
    tx
}

/// Dời điểm dừng (đếm từ 1) sau khi sửa; `at` là dòng con trỏ (đếm từ 0) sau khi sửa.
fn shift(set: &BTreeSet<u32>, at: usize, old: usize, new: usize, blank: bool) -> BTreeSet<u32> {
    set.iter().map(|l| {
        let l = *l as usize - 1;
        let to = if new > old {
            let start = at.saturating_sub(new - old);
            if l > start || (l == start && blank) { l + new - old } else { l }
        } else if l > at {
            l.saturating_sub(old - new).max(at)
        } else {
            l
        };
        to as u32 + 1
    }).collect()
}

/// Mach-O hoặc ELF; script có quyền chạy thì lldb không debug được.
fn is_program(p: &Path) -> bool {
    use std::io::Read;
    let mut b = [0; 4];
    std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut b)).is_ok()
        && matches!(b, [0xcf, 0xfa, 0xed, 0xfe] | [0xca, 0xfe, 0xba, 0xbe] | [0x7f, b'E', b'L', b'F'])
}

/// Công cụ đi kèm bản đóng gói. Bản chạy từ mã nguồn thì không có.
pub fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl Esu {
    pub fn new(open: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let home = esu_core::os::home();
        let dir = std::env::var_os("ESU_STATE_DIR").map(PathBuf::from).unwrap_or_else(|| Store::default_dir(&home));
        let store = Store::open(dir).expect("Không tạo được thư mục dữ liệu của Esu IDE");
        let saved = store.load();
        let ext = Extensions::open(store.dir().join("extensions")).expect("Không tạo được thư mục extension của Esu IDE");
        let (tx, rx) = async_channel::unbounded::<(u64, Msg)>();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok((id, m)) = rx.recv().await {
                if this.update_in(cx, |this, window, cx| this.on(id, m, window, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            let mut n = 0u64;
            loop {
                cx.background_executor().timer(Duration::from_secs(4)).await;
                n += 1;
                if this.update_in(cx, |this, window, cx| this.tick(n, window, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        crate::link::listen(store.dir(), tx.clone());
        // Xoá bản cũ và file tải còn lại của lần cập nhật trước.
        let cache = store.dir().join("update");
        cx.background_executor().spawn(async move { esu_ext::update::clean(&cache) }).detach();
        let line = |hint: &'static str, window: &mut Window, cx: &mut Context<Self>| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let area = |hint: &'static str, submit, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| TextareaState::new(window, cx).placeholder(hint).auto_grow(2, 9).submit_on_enter(submit))
        };
        let palette_input = line(t("Gõ để lọc"), window, cx);
        let search_input = line(t("Tìm trong dự án"), window, cx);
        let ext_input = line("", window, cx);
        let commit_input = area(t("Nội dung commit"), false, window, cx);
        let chat_input = area(t("Hỏi Claude về dự án này"), true, window, cx);
        let keep = vec![
            cx.subscribe_in(&palette_input, window, |this, _, e: &InputEvent, window, cx| match e {
                InputEvent::Change => this.filter(cx),
                InputEvent::PressEnter { .. } => this.accept(window, cx),
                InputEvent::Blur => {}
                _ => {}
            }),
            cx.subscribe_in(&search_input, window, |this, _, e: &InputEvent, _, cx| {
                if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Change) {
                    this.find(cx);
                }
            }),
            cx.subscribe_in(&chat_input, window, |this, _, e: &InputEvent, window, cx| match e {
                InputEvent::PressEnter { shift: false, .. } => this.send_chat(window, cx),
                InputEvent::Change => this.typed(cx),
                _ => {}
            }),
            cx.subscribe_in(&ext_input, window, |this, _, e: &InputEvent, window, cx| {
                if matches!(e, InputEvent::PressEnter { .. } | InputEvent::Change) {
                    this.search_market(window, cx);
                }
            }),
            cx.on_app_quit(|this, cx| {
                this.persist(cx);
                // Máy ảo do Esu bật mà không ai thấy thì chỉ tốn RAM.
                for d in std::mem::take(&mut this.sims).into_values() { esu_sim::quit(this.store.dir(), &d) }
                async {}
            }),
        ];
        let mut this = Self {
            profiles: saved.connected(),
            sign_ins: Default::default(),
            hub: Default::default(),
            claude: esu_core::rpc::which("claude"),
            store,
            policy: saved.policy,
            layout: saved.layout,
            projects: vec![],
            active: 0,
            side: Side::Explorer,
            side_open: true,
            panel: Panel::Terminal,
            panel_open: false,
            chat_open: false,
            palette: None,
            palette_input,
            search_input,
            search: Query::default(),
            results: None,
            searching: false,
            search_stop: Arc::default(),
            commit_input,
            chat_input,
            message: None,
            renamed: None,
            shell_ram: 0,
            updating: false,
            updater: crate::update::Updater { off: saved.no_update_check, ..Default::default() },
            focus: cx.focus_handle(),
            tx,
            menu: None, rail_menu: None, tree_pick: None, tree_focus: cx.focus_handle(), tree_scroll: Default::default(), compare: None, file_clip: None, about: false, about_copied: false, menu_bar: crate::menus::bar(cx),
            models_menu: None,
            past: None,
            chat_tabs: ScrollHandle::new(),
            git_open: [true; 2],
            graph_scroll: Default::default(),
            repo_scroll: UniformListScrollHandle::new(),
            branch_from: None,
            git_soon: None,
            include_file: true,
            hint: crate::hint::Hint::new(saved.prompt_hints),
            language: saved.language,
            theme: saved.theme,
            source_first: saved.source_first,
            links_here: saved.links_here,
            sims: Default::default(),
            cover: 0,
            cve: saved.cve,
            cve_retry: 0,
            new_cves: 0,
            ext,
            market: Market::default(),
            ext_input,
            server_form: crate::servers::Form::new(window, cx),
            desktop: Link::Off,
            next: 1,
            _keep: keep,
        };
        for p in saved.projects.into_iter().filter(|p| p.root.is_dir()) {
            let id = this.id();
            this.projects.push(Project::new(id, p));
        }
        this.active = saved.active.min(this.projects.len().saturating_sub(1));
        this.apply_look(window, cx);
        for p in open {
            this.add(&p, window, cx);
        }
        if !this.projects.is_empty() {
            this.activate(this.active, window, cx);
        }
        window.focus(&this.focus, cx);
        this
    }

    pub(crate) fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    pub fn cur(&self) -> Option<&Project> {
        self.projects.get(self.active)
    }

    pub fn cur_mut(&mut self) -> Option<&mut Project> {
        self.projects.get_mut(self.active)
    }

    pub(crate) fn by_id(&mut self, id: u64) -> Option<&mut Project> {
        self.projects.iter_mut().find(|p| p.id == id)
    }

    pub fn say(&mut self, text: impl Into<String>, error: bool, cx: &mut Context<Self>) {
        let text = crate::i18n::message(&text.into());
        self.message = Some((text.clone(), error));
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(if error { 12 } else { 5 })).await;
            let _ = this.update(cx, |this, cx| {
                if this.message.as_ref().is_some_and(|m| m.0 == text) {
                    this.message = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Khi gói app bị thay lúc đang chạy, macOS không xác minh được chữ ký của tiến trình nữa
    /// và từ chối mở hộp chọn file mà không báo gì. Trả về `true` sau khi đã nói cho người dùng.
    pub(crate) fn replaced(&mut self, cx: &mut Context<Self>) -> bool {
        let old = STARTED_FROM.get().is_some_and(|(path, id)| file_id(path) != Some(*id));
        if old {
            self.say(t("Esu IDE vừa được cập nhật. Thoát (⌘Q) rồi mở lại để chọn được file và thư mục."), true, cx);
        }
        old
    }

    /// Hỏi người dùng chọn file hoặc thư mục. Bấm Huỷ thì không làm gì; lỗi thì báo ra.
    pub(crate) fn choose_paths(
        &mut self, options: PathPromptOptions, window: &mut Window, cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Vec<PathBuf>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.replaced(cx) {
            return;
        }
        let r = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let r = r.await;
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(Ok(Some(paths))) => done(this, paths, window, cx),
                Ok(Ok(None)) => {}
                Ok(Err(e)) => this.say(tr!("Không mở được hộp chọn: {}", format!("{e:#}")), true, cx),
                Err(_) => this.say(tr!("Không mở được hộp chọn: {}", "macOS"), true, cx),
            });
        })
        .detach();
    }

    /// Làm việc nặng ở luồng nền rồi đưa kết quả về dự án, nếu nó còn mở.
    pub(crate) fn background<R: Send + 'static>(
        &self, id: u64, cx: &mut Context<Self>, work: impl FnOnce() -> R + Send + 'static,
        done: impl FnOnce(&mut Self, usize, R, &mut Context<Self>) + 'static,
    ) {
        let t = cx.background_executor().spawn(async move { work() });
        cx.spawn(async move |this, cx| {
            let r = t.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(ix) = this.projects.iter().position(|p| p.id == id) {
                    done(this, ix, r, cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---- Dự án ----

    pub fn add(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(root) = esu_core::os::canonical(path) else { return self.say(tr!("Không mở được {}", path.display()), true, cx) };
        if !root.is_dir() {
            return self.say(t("Hãy chọn một thư mục"), true, cx);
        }
        let ix = self.projects.iter().position(|p| p.root == root).unwrap_or_else(|| {
            let id = self.id();
            // Theo lựa chọn trong VS Code, nhưng chỉ khi tài khoản đó đã được kết nối.
            let profile = account::from_vscode(&root).and_then(|p| self.profiles.iter().find(|x| x.config_dir == p.config_dir).cloned());
            let saved = ProjectState { root, profile, state: State::Asleep, tabs: vec![], active_tab: 0, expanded: vec![], session: None, chats: vec![], repo: PathBuf::new(), shared: false, claude: Default::default(), bookmarks: vec![] };
            self.projects.push(Project::new(id, saved));
            self.projects.len() - 1
        });
        self.activate(ix, window, cx);
        self.persist(cx);
    }

    pub fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.projects.len() {
            return;
        }
        if let Some(p) = self.cur_mut() {
            // Những gì người dùng vừa tự sửa không phải tin mới.
            (p.last, p.print) = (Instant::now(), None);
        }
        // Chữ đang gõ dở đi theo tab Claude của nó, không theo sang dự án khác.
        if self.active != ix {
            self.stash(cx);
            self.active = ix;
            self.unstash(window, cx);
        }
        (self.results, self.menu, self.models_menu, self.past) = (None, None, None, None);
        let p = &mut self.projects[ix];
        (p.last, p.news) = (Instant::now(), false);
        let asleep = p.state == State::Asleep;
        p.state = State::Awake;
        if asleep {
            self.reindex(ix, cx);
            let p = &mut self.projects[ix];
            p.tasks = tasks::detect(&p.root);
            p.list();
            let saved = p.saved.clone();
            for t in &saved.tabs {
                if let Some(url) = &t.url { self.open_web(url.clone(), window, cx); continue }
                let draft = t.draft.as_ref().and_then(|d| self.store.load_draft(d));
                self.open(&t.path, None, draft, window, cx);
                self.set_view(&t.path, t.view, cx);
                if let Some(f) = self.projects[ix].find(&t.path) {
                    f.editor.clone().update(cx, |e, cx| {
                        let at = t.cursor.min(e.text().len());
                        e.set_selected_range(at..at, cx);
                        e.set_scroll_offset(point(px(0.), px(t.scroll)), cx);
                    });
                }
            }
            let p = &mut self.projects[ix];
            p.tab = saved.active_tab.min(p.tabs.len().saturating_sub(1));
        } else {
            // Vừa nguội: các file đang mở cần lại language server.
            self.attach_all(ix, cx);
        }
        // Dấu ! trên dự án là vì Claude đang hỏi ở tab web: đưa tới đúng chỗ.
        if let Some(i) = self.projects[ix].web_asks(cx) { self.projects[ix].tab = i }
        if self.chat_open {
            self.load_history(cx);
        }
        self.name_chats(ix, cx);
        self.scan_repos(cx);
        self.focus_tab(window, cx);
        cx.notify();
    }

    /// Ghi mọi thứ cần để mở lại, gồm cả nội dung chưa lưu.
    fn snapshot(&self, ix: usize, cx: &App) -> ProjectState {
        let p = &self.projects[ix];
        let chats = p.chats().filter_map(|c| c.session.clone()).collect();
        if p.state == State::Asleep {
            return ProjectState { profile: p.profile.clone(), session: p.chat.session.clone(), chats, repo: p.repo.clone(), ..p.saved.clone() };
        }
        let mut tabs = vec![];
        let mut active = 0;
        for (i, t) in p.tabs.iter().enumerate() {
            // Tab Claude tự mở là của phiên đang chạy, lần sau không mở lại.
            if matches!(t, Tab::Web(w) if w.read(cx).made()) { continue }
            if i <= p.tab && matches!(t, Tab::File(_) | Tab::Doc(_) | Tab::Web(_)) {
                active = tabs.len();
            }
            if let Tab::Web(w) = t { tabs.push(TabState { url: Some(w.read(cx).url.clone()), ..TabState::default() }) }
            if let Tab::Doc(d) = t { tabs.push(TabState { path: d.path.clone(), ..TabState::default() }) }
            let Tab::File(f) = t else { continue };
            let e = f.editor.read(cx);
            let draft = f.dirty.then(|| self.store.save_draft(&f.path, &e.value()).ok()).flatten();
            tabs.push(TabState { path: f.path.clone(), cursor: e.cursor(), scroll: e.scroll_offset().y.into(), draft, view: f.view, url: None });
        }
        ProjectState {
            root: p.root.clone(), profile: p.profile.clone(), state: State::Asleep, tabs, active_tab: active,
            expanded: p.expanded.iter().cloned().collect(), session: p.chat.session.clone(), chats, repo: p.repo.clone(),
            shared: p.saved.shared, claude: p.saved.claude.clone(), bookmarks: p.saved.bookmarks.clone(),
        }
    }

    /// `false` khi còn thứ chưa ghi được ra đĩa.
    pub fn persist(&mut self, cx: &mut Context<Self>) -> bool {
        let projects: Vec<_> = (0..self.projects.len()).map(|i| self.snapshot(i, cx)).collect();
        let s = AppState { projects, active: self.active, policy: self.policy, layout: self.layout, language: self.language.clone(), theme: self.theme.clone(), source_first: self.source_first, links_here: self.links_here, prompt_hints: self.hint.on, cve: self.cve, accounts: Some(self.profiles.clone()), no_update_check: self.updater.off };
        let kept = !(0..self.projects.len()).any(|i| self.loses(i, &s.projects[i]));
        if let Err(e) = self.store.save(&s) {
            self.say(tr!("Không lưu được trạng thái: {e}"), true, cx);
            return false;
        }
        kept
    }

    /// Có bản nháp chưa ghi được ra đĩa, nên không được bỏ khỏi RAM.
    fn loses(&self, ix: usize, saved: &ProjectState) -> bool {
        self.projects[ix].tabs.iter().any(|t| matches!(t, Tab::File(f) if f.dirty && !saved.tabs.iter().any(|s| s.path == f.path && s.draft.is_some())))
    }

    pub fn sleep(&mut self, ix: usize, cx: &mut Context<Self>) {
        let saved = self.snapshot(ix, cx);
        if self.loses(ix, &saved) {
            return self.say(t("Chưa cho ngủ được: không ghi được bản nháp ra đĩa"), true, cx);
        }
        let old = &self.projects[ix];
        let mut fresh = Project::new(old.id, saved);
        (fresh.outside, fresh.news) = (old.outside, old.news);
        // Tên tab và chữ gõ dở nhẹ, giữ lại để mở ra là thấy ngay.
        for c in old.chats() {
            if let Some(n) = fresh.chats_mut().find(|n| n.session == c.session) {
                (n.title, n.draft, n.attached, n.unread) = (c.title.clone(), c.draft.clone(), c.attached.clone(), c.unread);
            }
        }
        let old = std::mem::replace(&mut self.projects[ix], fresh);
        self.retire(old, cx);
        cx.notify();
    }

    /// Dừng tiến trình có thể mất vài trăm mili giây, nên không làm trên luồng vẽ.
    fn retire(&self, mut p: Project, cx: &mut Context<Self>) {
        for t in p.tabs.drain(..) {
            if let Tab::Image(i) = t { i.image.remove_asset(cx) }
        }
        let agents: Vec<_> = p.chats_mut().filter_map(|c| c.agent.take()).collect();
        let gone = (agents, std::mem::take(&mut p.servers), p.debug.take().and_then(|d| d.session));
        cx.background_executor().spawn(async move { drop(gone) }).detach();
    }

    /// Đóng dự án: dừng mọi thứ của nó và bỏ khỏi thanh dự án. Thư mục trên máy giữ nguyên.
    pub fn close_project(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.projects.iter().position(|p| p.id == id) else { return };
        let p = &self.projects[ix];
        let mut busy = vec![];
        if p.chats().any(|c| c.working()) { busy.push(t("Claude đang làm việc")) }
        if p.terms.iter().any(|x| { let v = x.1.read(cx); !v.exited && v.term.busy() }) { busy.push(t("terminal đang chạy lệnh")) }
        if p.debug.is_some() { busy.push(t("đang debug")) }
        if busy.is_empty() { return self.remove(ix, window, cx) }
        let r = window.prompt(PromptLevel::Warning, &tr!("Đóng dự án {}?", p.name), Some(&tr!("Trong dự án này: {}. Đóng thì các việc đó dừng lại. Thư mục trên máy không bị xoá.", busy.join(", "))), &[t("Huỷ"), t("Đóng dự án")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if r.await != Ok(1) { return }
            let _ = this.update_in(cx, |this, window, cx| if let Some(ix) = this.projects.iter().position(|p| p.id == id) { this.remove(ix, window, cx) });
        }).detach();
    }

    fn remove(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let p = &self.projects[ix];
        let dirty = p.tabs.iter().any(|t| matches!(t, Tab::File(f) if f.dirty)) || (p.state == State::Asleep && p.saved.tabs.iter().any(|t| t.draft.is_some()));
        if dirty {
            return self.say(t("Dự án còn file chưa lưu. Hãy lưu hoặc đóng chúng trước."), true, cx);
        }
        self.stash(cx);
        let old = self.projects.remove(ix);
        self.say(tr!("Đã đóng {}. Thư mục trên máy vẫn còn, bấm + để mở lại.", old.name), false, cx);
        self.retire(old, cx);
        // Bỏ dự án đứng trước thì dự án đang xem lùi một chỗ.
        self.active = (self.active - usize::from(ix < self.active)).min(self.projects.len().saturating_sub(1));
        self.unstash(window, cx);
        self.activate(self.active, window, cx);
        self.persist(cx);
        cx.notify();
    }

    // ---- File ----

    pub fn open(&mut self, path: &Path, at: Option<(u32, u32)>, draft: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.active;
        let Some(p) = self.projects.get_mut(ix) else { return };
        let kind = Kind::of(path);
        if draft.is_none() && let Some(kind) = kind.filter(|k| !k.source()) {
            return self.open_doc(path, kind, window, cx);
        }
        if draft.is_none() && let Some(format) = image_format(path) {
            return self.open_image(path, format, window, cx);
        }
        let found = p.tabs.iter().position(|t| matches!(t, Tab::File(f) if f.path == path));
        if let Some(i) = found {
            p.tab = i;
        } else {
            let loaded = match files::load(path) {
                Ok(l) => l,
                // File đã mất nhưng còn bản nháp thì vẫn mở để cứu nội dung.
                Err(_) if draft.is_some() => files::Loaded { text: String::new(), plain: false, modified: None },
                Err(e) => return self.say(format!("{}: {e:#}", path.display()), true, cx),
            };
            let language = if loaded.plain { "text" } else { files::language(path) };
            let dirty = draft.as_ref().is_some_and(|d| *d != loaded.text);
            // Tới một dòng cụ thể, hoặc còn phần sửa dở, thì cần thấy mã nguồn.
            let read = at.is_none() && draft.is_none() && !self.source_first && kind.is_some_and(Kind::reads_first);
            let text = draft.unwrap_or(loaded.text);
            let editor = cx.new(|cx| EditorState::new(window, cx).language(paint(language)).soft_wrap(false).default_value(text));
            let target = path.to_path_buf();
            let events = cx.subscribe_in(&editor, window, move |this, _, e: &InputEvent, _, cx| {
                if let InputEvent::Change = e {
                    this.edited(&target, cx);
                }
            });
            let marks = editor.update(cx, |e, cx| e.create_line_decorations_collection(Rc::new(Marks(vec![])), cx));
            let lines = editor.read(cx).text().lines_len();
            let p = &mut self.projects[ix];
            p.tabs.push(Tab::File(Box::new(FileTab {
                path: path.into(), lines, editor, language, seen: loaded.modified, dirty, plain: loaded.plain, conflict: false, served: false, doc: None, sync: None, marks, touched: None, view: View::Source, reader: None,
                _events: events,
            })));
            p.tab = p.tabs.len() - 1;
            if read { self.set_view(path, View::Read, cx) }
            self.attach(ix, path, cx);
            self.mark(ix, path, cx);
            self.recheck(ix, Some(path.into()), cx);
            self.ext_event("open", path, window, cx);
        }
        if at.is_some() { self.show_source(path) }
        if let (Some((l, c)), Some(f)) = (at, self.projects[ix].file()) {
            f.editor.clone().update(cx, |e, cx| {
                e.set_cursor_position(lsp_types::Position::new(l, c), window, cx);
            });
        }
        self.focus_tab(window, cx);
        cx.notify();
    }

    /// Mở tài liệu chỉ để đọc. Khung đọc tự nạp khi được vẽ lần đầu.
    fn open_doc(&mut self, path: &Path, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let seen = files::modified(path);
        if seen.is_none() { return self.say(tr!("File không còn: {}", path.display()), true, cx) }
        let esu = cx.weak_entity();
        let Some(p) = self.cur_mut() else { return };
        p.tab = p.tabs.iter().position(|t| matches!(t, Tab::Doc(d) if d.path == path)).unwrap_or_else(|| {
            let reader = cx.new(|cx| Reader::new(esu, path.into(), kind, None, cx));
            p.tabs.push(Tab::Doc(DocTab { path: path.into(), reader, seen }));
            p.tabs.len() - 1
        });
        self.focus_tab(window, cx);
        cx.notify();
    }

    pub fn links_inside(&self) -> bool {
        // Trên Windows chưa được thử nhiều nên phải tự bật.
        crate::web::HERE && self.links_here.unwrap_or(cfg!(target_os = "macos"))
    }

    /// Mở link: trong app, hoặc ở trình duyệt ngoài khi `out` (giữ ⌘) hay khi người dùng đã chọn vậy.
    pub fn browse(&mut self, url: &str, out: bool, window: &mut Window, cx: &mut Context<Self>) {
        let web = ["http://", "https://"].iter().any(|p| url.to_lowercase().starts_with(p));
        if out || !web || !self.links_inside() || self.cur().is_none() { return cx.open_url(url) }
        if let Some(p) = self.cur_mut() && let Some(i) = p.tabs.iter().position(|t| matches!(t, Tab::Web(w) if w.read(cx).url == url)) { p.tab = i } else { self.open_web(url.into(), window, cx) }
        self.focus_tab(window, cx);
        cx.notify();
    }

    pub(crate) fn open_web(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.cur().is_none() { return }
        self.new_web(self.active, url, window, cx);
        if let Some(p) = self.cur_mut() { p.tab = p.tabs.len() - 1 }
    }

    /// Thêm một tab web ở cuối, không chuyển sang nó.
    pub(crate) fn new_web(&mut self, ix: usize, url: String, window: &mut Window, cx: &mut Context<Self>) -> Entity<Web> {
        let (esu, data, jar) = (cx.weak_entity(), self.store.dir().join("web"), crate::web::jar(&self.projects[ix].root));
        let w = cx.new(|cx| Web::new(esu, url, data, jar, window, cx));
        self.projects[ix].tabs.push(Tab::Web(w.clone()));
        w
    }

    /// Tab Simulator của dự án đang xem; chưa có thì mở.
    pub(crate) fn simulator(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<Sim>> {
        let (esu, dir, root) = (cx.weak_entity(), self.store.dir().to_path_buf(), self.cur()?.root.clone());
        if let Some(i) = self.cur()?.tabs.iter().position(|t| matches!(t, Tab::Sim(_))) { self.cur_mut()?.tab = i } else {
            let tab = Tab::Sim(cx.new(|cx| Sim::new(esu, root, dir, window, cx)));
            let p = self.cur_mut()?;
            p.tabs.push(tab);
            p.tab = p.tabs.len() - 1;
        }
        cx.notify();
        let p = self.cur()?;
        if let Tab::Sim(s) = &p.tabs[p.tab] { Some(s.clone()) } else { None }
    }

    /// Đóng tab Simulator: hỏi xem để máy ảo chạy tiếp, tắt đi, hay dọn dẹp.
    fn close_sim(&mut self, sim: Entity<Sim>, d: esu_sim::Device, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.cur().map(|p| p.id);
        let r = window.prompt(PromptLevel::Info, &tr!("Dùng xong {}?", d.name), Some(t("Tắt máy thì dữ liệu trong máy ảo vẫn còn cho lần sau. Dọn dẹp cho bạn chọn xoá dữ liệu, máy ảo và phần đã tải về.")), &[t("Tắt máy"), t("Huỷ"), t("Để chạy nền"), t("Dọn dẹp")], cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(a) = r.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if a == 1 { return }
                if a == 3 { return sim.update(cx, |s, cx| s.tidy(window, cx)) }
                if a == 0 {
                    this.sims.remove(&d.id);
                    let dir = this.store.dir().to_path_buf();
                    cx.background_executor().spawn(async move { if let Err(e) = esu_sim::stop(&dir, &d) { log::warn!("simulator: {e:#}") } }).detach();
                }
                let Some(ix) = this.projects.iter().position(|p| Some(p.id) == id) else { return };
                if let Some(t) = this.projects[ix].tabs.iter().position(|t| matches!(t, Tab::Sim(s) if *s == sim)) { this.drop_tab(ix, t, window, cx) }
            });
        }).detach();
    }

    /// Đổi cách xem một file có bản đọc.
    pub(crate) fn set_view(&mut self, path: &Path, view: View, cx: &mut Context<Self>) {
        let (Some(kind), esu) = (Kind::of(path).filter(|k| k.source()), cx.weak_entity()) else { return };
        let Some(f) = self.cur_mut().and_then(|p| p.find(path)) else { return };
        f.view = view;
        if view != View::Source && f.reader.is_none() {
            let editor = f.editor.clone();
            f.reader = Some(cx.new(|cx| Reader::new(esu, path.into(), kind, Some(editor), cx)));
        }
        cx.notify();
    }

    /// Việc sắp làm cần thấy mã nguồn, vd. nhảy tới một dòng.
    pub(crate) fn show_source(&mut self, path: &Path) {
        if let Some(f) = self.cur_mut().and_then(|p| p.find(path)).filter(|f| f.view == View::Read) { f.view = View::Source }
    }

    /// Mở đích của một liên kết trong tài liệu.
    pub(crate) fn follow(&mut self, path: &Path, anchor: &str, window: &mut Window, cx: &mut Context<Self>) {
        // Gọn `a/../b`, để không mở hai tab cho cùng một file.
        let Ok(path) = path.canonicalize() else { return self.say(tr!("File không còn: {}", path.display()), true, cx) };
        #[cfg(windows)]
        let path = path.to_str().and_then(|p| p.strip_prefix(r"\\?\")).map(PathBuf::from).unwrap_or(path);
        if path.is_dir() { return self.say(tr!("Đây là thư mục: {}", path.display()), false, cx) }
        // Gốc dự án có thể đi qua symlink; giữ đường dẫn theo gốc đang mở.
        let path = self.cur().and_then(|p| Some(p.root.join(path.strip_prefix(p.root.canonicalize().ok()?).ok()?))).unwrap_or(path);
        let line = anchor.strip_prefix('L').and_then(|l| l.split('-').next()?.parse::<u32>().ok()).map(|l| (l.max(1) - 1, 0));
        self.open(&path, line, None, window, cx);
        if line.is_none() && !anchor.is_empty() && let Some(r) = self.cur().and_then(|p| p.tabs.get(p.tab)).and_then(Tab::reading).cloned() {
            r.update(cx, |r, cx| r.go(anchor.into(), cx));
        }
    }

    /// Mở ảnh trong tab. Ảnh hay được ghi đè (vd. ảnh chụp thử), nên lần nào cũng đọc lại từ đĩa.
    fn open_image(&mut self, path: &Path, format: ImageFormat, window: &mut Window, cx: &mut Context<Self>) {
        let bytes = match path.metadata().and_then(|m| if m.len() > 64 << 20 { Err(std::io::Error::other(t("Ảnh lớn hơn 64 MB"))) } else { std::fs::read(path) }) {
            Ok(b) => b,
            Err(e) => return self.say(format!("{}: {e}", path.display()), true, cx),
        };
        let image = Arc::new(Image::from_bytes(format, bytes));
        let Some(p) = self.cur_mut() else { return };
        let i = p.tabs.iter().position(|t| matches!(t, Tab::Image(x) if x.path == path));
        let new = Tab::Image(ImageTab { path: path.into(), image: image.clone() });
        let old = match i {
            Some(i) => {
                p.tab = i;
                Some(std::mem::replace(&mut p.tabs[i], new))
            }
            None => {
                p.tabs.push(new);
                p.tab = p.tabs.len() - 1;
                None
            }
        };
        if let Some(Tab::Image(o)) = old && o.image.id() != image.id() {
            o.image.remove_asset(cx);
        }
        self.focus_tab(window, cx);
        cx.notify();
    }

    /// Mở file ở đúng chỗ Claude đã đọc hoặc sửa và tô sáng đoạn đó.
    pub fn show_touch(&mut self, touch: &Touch, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let path = p.root.join(&touch.path);
        if !path.exists() {
            return self.say(tr!("File không còn: {}", path.display()), true, cx);
        }
        // Tab đang mở có thể còn bản trước khi Claude sửa.
        self.check_disk(self.active, window, cx);
        self.open(&path, None, None, window, cx);
        self.show_source(&path);
        let ix = self.active;
        let Some(f) = self.projects[ix].find(&path) else { return };
        let editor = f.editor.clone();
        f.touched = touch::locate(&editor.read(cx).text().to_string(), touch);
        let line = f.touched.map(|x| x.0).or(touch.from.checked_sub(1));
        if let Some(line) = line {
            editor.update(cx, |e, cx| {
                e.set_cursor_position(lsp_types::Position::new(line, 0), window, cx);
                // Con trỏ chỉ vừa lọt vào mép dưới, nên kéo đoạn cần xem lên gần đầu màn hình.
                let height = e.line_height().unwrap_or(px(20.));
                e.set_scroll_offset(point(px(0.), -height * line.saturating_sub(5) as f32), cx);
            });
        }
        self.mark(ix, &path, cx);
    }

    pub fn focus_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            return;
        }
        // Đang đọc thì phím không được rơi vào editor đang ẩn.
        if let Some(r) = self.cur().and_then(|p| p.tabs.get(p.tab)).and_then(Tab::reading) {
            return window.focus(&r.read(cx).focus.clone(), cx);
        }
        if let Some(Tab::Web(w)) = self.cur().and_then(|p| p.tabs.get(p.tab)) { return w.clone().update(cx, |w, cx| w.grab(window, cx)) }
        if let Some(Tab::Sim(w)) = self.cur().and_then(|p| p.tabs.get(p.tab)) { return window.focus(&w.read(cx).focus.clone(), cx) }
        match self.cur().and_then(Project::file).map(|f| f.editor.clone()) {
            Some(e) => e.update(cx, |e, cx| e.focus(window, cx)),
            None => window.focus(&self.focus, cx),
        }
    }

    pub(crate) fn edited(&mut self, path: &Path, cx: &mut Context<Self>) {
        let mut moved = vec![];
        for (ix, p) in self.projects.iter_mut().enumerate() {
            let (id, symbols) = (p.id, p.symbols.clone());
            let Some(f) = p.find(path) else { continue };
            f.dirty = true;
            if f.touched.take().is_some() {
                moved.push(ix);
            }
            let e = f.editor.read(cx);
            let (at, lines) = (e.cursor_position().line as usize, e.text().lines_len());
            let old = std::mem::replace(&mut f.lines, lines);
            let blank = lines > old && e.text().slice_line(at.saturating_sub(lines - old)).to_string().trim().is_empty();
            let (doc, editor, file) = (f.doc.clone(), f.editor.clone(), path.to_path_buf());
            if !f.plain {
                f.sync = Some(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(250)).await;
                    let text = cx.update(|cx| { let e = editor.read(cx); if let Some(d) = &doc { d.sync(e.text()) } e.text().clone() });
                    // Để file khác thấy ngay hàm vừa viết, dù chưa lưu.
                    cx.background_executor().timer(Duration::from_millis(150)).await;
                    let f = file.clone();
                    cx.background_executor().spawn(async move { symbols.edit(&f, &text.to_string()) }).await;
                    let _ = this.update(cx, |this, cx| if let Some(ix) = this.projects.iter().position(|p| p.id == id) { this.recheck(ix, Some(file), cx) });
                }));
            }
            if old != lines && let Some(set) = p.breakpoints.get_mut(path).filter(|s| !s.is_empty()) {
                *set = shift(set, at, old, lines, blank);
                moved.push(ix);
            }
        }
        for ix in moved {
            self.mark(ix, path, cx);
        }
        cx.notify();
    }

    /// Gắn language server cho một file, khởi động nếu dự án chưa có.
    fn attach(&mut self, ix: usize, path: &Path, cx: &mut Context<Self>) {
        let tx = self.tx.clone();
        let p = &mut self.projects[ix];
        let Some(f) = p.find(path) else { return };
        if f.doc.is_some() || f.plain {
            return;
        }
        let (language, editor) = (f.language, f.editor.clone());
        // Chỉ mục của dự án nhắc lệnh cho mọi ngôn ngữ; language server thêm vào sau nếu có.
        self::plug(Rc::new(Assist { index: p.symbols.clone(), doc: None, path: path.into(), language }), &editor, cx);
        let program = match lsp::availability(language) {
            lsp::Availability::Unsupported => return,
            lsp::Availability::Missing { program, install } => {
                p.absent.insert(program);
                p.missing.entry(program).or_insert_with(|| tr!("Chưa cài {program}. Cài bằng: {install}"));
                return;
            }
            lsp::Availability::Ready { program } => program,
        };
        if p.missing.contains_key(program) {
            return;
        }
        let client = match p.servers.get(program) {
            Some(c) => c.clone(),
            None => match lsp::Client::start(language, &p.root, bridge(tx, p.id, Msg::Lsp)) {
                Ok(c) => {
                    let c = Arc::new(c);
                    p.servers.insert(program, c.clone());
                    c
                }
                Err(e) => {
                    p.missing.insert(program, format!("{e:#}"));
                    return;
                }
            },
        };
        let doc = Rc::new(Doc::open(client, path.into(), language, editor.read(cx).text()));
        let with = Rc::new(Assist { index: p.symbols.clone(), doc: Some(doc.clone()), path: path.into(), language });
        if let Some(f) = p.find(path) {
            f.doc = Some(doc);
        }
        self::plug(with, &editor, cx);
    }

    /// Đuôi file có thể vừa được một extension nhận.
    pub(crate) fn relabel(&mut self, ix: usize) {
        for t in &mut self.projects[ix].tabs {
            if let Tab::File(f) = t && !f.plain {
                f.language = files::language(&f.path);
            }
        }
    }

    pub(crate) fn attach_all(&mut self, ix: usize, cx: &mut Context<Self>) {
        let paths: Vec<_> = self.projects[ix].tabs.iter().filter_map(|t| if let Tab::File(f) = t { Some(f.path.clone()) } else { None }).collect();
        for p in paths {
            self.attach(ix, &p, cx);
        }
    }

    fn detach(&mut self, ix: usize, cx: &mut Context<Self>) {
        let p = &mut self.projects[ix];
        for t in &mut p.tabs {
            let Tab::File(f) = t else { continue };
            (f.doc, f.sync, f.served) = (None, None, false);
            // Chỉ mục vẫn nhắc lệnh khi language server nghỉ.
            let a = Rc::new(Assist { index: p.symbols.clone(), doc: None, path: f.path.clone(), language: f.language });
            f.editor.update(cx, |e, _| {
                let l = e.lsp_mut();
                l.completion_provider = Some(a.clone());
                l.hover_provider = Some(a.clone());
                l.definition_provider = Some(a);
            });
        }
        let gone = std::mem::take(&mut p.servers);
        cx.background_executor().spawn(async move { drop(gone) }).detach();
    }

    /// Vẽ điểm dừng và dòng đang dừng.
    fn mark(&mut self, ix: usize, path: &Path, cx: &mut Context<Self>) {
        let p = &mut self.projects[ix];
        let stopped = p.debug.as_ref().filter(|d| d.thread.is_some()).and_then(|d| d.frames.first()).filter(|f| f.path.as_deref() == Some(path)).map(|f| f.line);
        let mut v: Vec<_> = p.breakpoints.get(path).into_iter().flatten()
            .map(|l| LineDecoration::new(*l as usize - 1).with_background(ui::c(ui::RED).opacity(0.13)).with_gutter_icon(gpui_kit::assets::IconName::CircleDot.path(), ui::c(ui::RED))).collect();
        if let Some(l) = stopped.filter(|l| *l > 0) {
            v.push(LineDecoration::new(l as usize - 1).with_background(ui::c(ui::YEL).opacity(0.24)));
        }
        if let Some(f) = p.find(path) {
            v.extend(f.touched.into_iter().flat_map(|(a, b)| a..=b).map(|l| LineDecoration::new(l as usize).with_background(ui::c(ui::BLUE).opacity(0.16))));
            f.marks.clone().set_provider(Rc::new(Marks(v)), cx);
        }
    }

    fn mark_all(&mut self, ix: usize, cx: &mut Context<Self>) {
        let paths: Vec<_> = self.projects[ix].tabs.iter().filter_map(|t| if let Tab::File(f) = t { Some(f.path.clone()) } else { None }).collect();
        for p in paths {
            self.mark(ix, &p, cx);
        }
    }

    pub fn save(&mut self, ix: usize, tab: usize, force: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let path = match self.projects.get(ix).and_then(|p| p.tabs.get(tab)) {
            Some(Tab::File(f)) if f.dirty || force => Some(f.path.clone()),
            _ => None,
        };
        let ok = self.write_file(ix, tab, force, window, cx);
        if let Some(p) = path.filter(|_| ok && ix == self.active) {
            self.ext_event("save", &p, window, cx);
        }
        ok
    }

    /// Lưu lại sau khi extension sửa file lúc lưu; không bắn sự kiện lần nữa.
    pub fn save_quietly(&mut self, ix: usize, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.write_file(ix, tab, false, window, cx);
    }

    fn write_file(&mut self, ix: usize, tab: usize, force: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(Tab::File(f)) = self.projects.get_mut(ix).and_then(|p| p.tabs.get_mut(tab)) else { return true };
        if !f.dirty && !force {
            return true;
        }
        let text = f.editor.read(cx).value();
        let seen = if force { files::modified(&f.path) } else { f.seen };
        match files::save(&f.path, &text, seen) {
            Ok(m) => {
                (f.seen, f.dirty, f.conflict) = (m, false, false);
                if let Some(d) = &f.doc {
                    d.sync(f.editor.read(cx).text());
                    d.client.saved(&d.path);
                }
                self.projects[ix].index = None;
                self.reindex(ix, cx);
                self.refresh_git(cx);
                cx.notify();
                true
            }
            Err(e) => {
                let changed = files::modified(&f.path) != f.seen;
                let name = f.path.clone();
                if !changed {
                    self.say(tr!("Không lưu được {}: {e:#}", name.display()), true, cx);
                    return false;
                }
                f.conflict = true;
                let r = window.prompt(
                    PromptLevel::Warning, t("File đã bị sửa từ bên ngoài"),
                    Some(&tr!("{} có nội dung mới trên đĩa. Ghi đè sẽ mất nội dung đó.", name.display())), &[t("Huỷ"), t("Ghi đè")], cx,
                );
                let id = self.projects[ix].id;
                cx.spawn_in(window, async move |this, cx| {
                    if r.await == Ok(1) {
                        let _ = this.update_in(cx, |this, window, cx| {
                            let Some(ix) = this.projects.iter().position(|p| p.id == id) else { return };
                            if let Some(t) = this.projects[ix].tabs.iter().position(|t| matches!(t, Tab::File(f) if f.path == name)) {
                                this.save(ix, t, true, window, cx);
                            }
                        });
                    }
                })
                .detach();
                false
            }
        }
    }

    pub fn close(&mut self, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.active;
        let Some(p) = self.projects.get_mut(ix) else { return };
        let id = p.id;
        if let Some(Tab::File(f)) = p.tabs.get(tab)
            && f.dirty
        {
            let path = f.path.clone();
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let r = window.prompt(PromptLevel::Warning, &tr!("Lưu thay đổi trong {name}?"), Some(t("Không lưu thì các thay đổi này sẽ mất.")), &[t("Lưu"), t("Huỷ"), t("Không lưu")], cx);
            cx.spawn_in(window, async move |this, cx| {
                let Ok(a) = r.await else { return };
                let _ = this.update_in(cx, |this, window, cx| {
                    let Some(ix) = this.projects.iter().position(|p| p.id == id) else { return };
                    let Some(t) = this.projects[ix].tabs.iter().position(|t| matches!(t, Tab::File(f) if f.path == path)) else { return };
                    if a == 2 || (a == 0 && this.save(ix, t, false, window, cx)) {
                        this.drop_tab(ix, t, window, cx);
                    }
                });
            })
            .detach();
            return;
        }
        let sim = if let Some(Tab::Sim(s)) = p.tabs.get(tab) { s.read(cx).device().map(|d| (s.clone(), d)) } else { None };
        if let Some((s, d)) = sim { return self.close_sim(s, d, window, cx) }
        self.drop_tab(ix, tab, window, cx);
    }

    fn drop_tab(&mut self, ix: usize, tab: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.take_tab(ix, tab, cx);
        self.focus_tab(window, cx);
        cx.notify();
    }

    /// Bỏ một tab mà không đụng tới bàn phím.
    pub(crate) fn take_tab(&mut self, ix: usize, tab: usize, cx: &mut Context<Self>) {
        let p = &mut self.projects[ix];
        if tab < p.tabs.len() {
            match p.tabs.remove(tab) {
                Tab::Image(i) => i.image.remove_asset(cx),
                // Bảng Vấn đề chỉ nói về file đang mở; server tự báo khi nó cần nói thêm.
                Tab::File(f) if !f.served => drop(p.diagnostics.remove(&f.path)),
                _ => {}
            }
            let p = &mut self.projects[ix];
            if p.tab > tab || p.tab >= p.tabs.len() {
                p.tab = p.tab.saturating_sub(1);
            }
            if p.left > tab {
                p.left -= 1;
            }
        }
    }

    pub fn page(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        match page {
            Page::Settings => {
                self.desktop = crate::link::status();
                self.check_sign_in(cx);
            }
            Page::Extensions => self.search_market(window, cx),
            Page::Mcp => self.ask_servers(cx),
            Page::Security => self.new_cves = 0,
            _ => {}
        }
        if matches!(page, Page::Settings | Page::Extensions) {
            self.check_market(window, cx);
        }
        let (overview, graph) = (page == Page::Overview, page == Page::Graph);
        if let Some(p) = self.cur_mut() {
            p.tab = p.tabs.iter().position(|t| matches!(t, Tab::Page(x) if *x == page)).unwrap_or_else(|| {
                p.tabs.push(Tab::Page(page));
                p.tabs.len() - 1
            });
        }
        if overview {
            self.load_progress(cx);
        }
        if graph {
            self.refresh_git(cx);
        }
        // Tab vừa bị che không được giữ bàn phím, nếu không phím tắt sẽ rơi vào nó.
        self.focus_tab(window, cx);
        cx.notify();
    }

    fn load_progress(&mut self, cx: &mut Context<Self>) {
        for p in &self.projects {
            let root = p.root.clone();
            self.background(p.id, cx, move || (progress::collect(&root, now()).ok(), git::scan(&root)), |this, ix, (r, all), _| {
                this.projects[ix].progress = r;
                this.projects[ix].set_repos(all);
            });
        }
    }

    pub fn toggle_dir(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if let Some(p) = self.cur_mut() {
            if !p.expanded.remove(&path) {
                p.expanded.insert(path);
            }
            p.list();
            cx.notify();
        }
    }

    // ---- Git ----

    /// Tìm lại mọi kho trong dự án. Nhiều kho thì tốn hơn, nên thưa hơn `refresh_git`.
    pub fn scan_repos(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let (root, state) = (p.root.clone(), self.store.dir().to_path_buf());
        let work = move || {
            let all = git::scan(&root);
            // Kho mới tạo hoặc mới tải về cũng nhận tài khoản GitHub của dự án.
            let dirs: Vec<_> = all.iter().map(|r| r.dir.clone()).collect();
            let hub = esu_core::github::sync(&root, &dirs, &state).map_err(|e| format!("{e:#}"));
            (all, hub)
        };
        self.background(p.id, cx, work, |this, ix, (all, hub), cx| {
            if !all.is_empty() { this.first_github(cx) }
            if this.projects[ix].github != hub {
                if let Err(e) = &hub { this.say(e.clone(), true, cx) }
                this.projects[ix].github = hub;
            }
            if this.projects[ix].repos != all {
                let p = &mut this.projects[ix];
                let (old, n) = (p.repo.clone(), p.repos.len());
                p.set_repos(all);
                // Kho đang chọn không được nằm khuất: commit và đổi nhánh đều nhắm vào nó.
                if ix == this.active && (p.repo != old || p.repos.len() != n) && let Some(i) = p.repos.iter().position(|r| r.dir == p.repo) {
                    this.repo_scroll.scroll_to_item(i, ScrollStrategy::Center);
                }
                this.reload_diffs(ix, cx);
            }
            if ix == this.active && this.wants_history() { this.refresh_git(cx) }
        });
    }

    pub fn select_repo(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut().filter(|p| p.repo != dir) else { return };
        (p.repo, p.history, p.commit, p.history_limit) = (dir, None, None, crate::git_view::PAGE);
        let all = std::mem::take(&mut p.repos);
        p.set_repos(all);
        self.graph_scroll.iter().for_each(|s| s.scroll_to_item(0, ScrollStrategy::Top));
        self.refresh_git(cx);
        self.persist(cx);
        cx.notify();
    }

    /// Đọc lại kho đang chọn và kho của file đang mở.
    pub fn refresh_git(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        if p.repos.is_empty() {
            return;
        }
        let (root, dir) = (p.repo_root(), p.repo.clone());
        let near = p.file().and_then(|f| p.repo_of(p.rel(&f.path))).map(|r| r.dir.clone()).filter(|d| *d != dir).map(|d| (p.root.join(&d), d));
        // Đọc lịch sử tốn hơn đọc trạng thái, nên chỉ làm khi có chỗ đang hiện nó.
        let want = self.wants_history().then(|| (p.history_limit, p.history.clone()));
        let work = move || {
            let s = git::status(&root).ok();
            let h = want.filter(|_| s.is_some()).map(|(limit, old)| git::history(&root, limit, old));
            let near = near.and_then(|(root, dir)| Some(git::Repo { status: git::status(&root).ok()?, dir }));
            (s.map(|status| git::Repo { dir, status }), h, near)
        };
        self.background(p.id, cx, work, |this, ix, (s, h, near), cx| {
            // Trong lúc đọc, người dùng có thể đã chọn kho khác.
            let h = h.filter(|_| s.as_ref().is_some_and(|s| s.dir == this.projects[ix].repo));
            match h {
                Some(Ok(h)) => this.projects[ix].history = Some(h),
                Some(Err(e)) => this.say(format!("Git: {e:#}"), true, cx),
                None => {}
            }
            let mut all = this.projects[ix].repos.clone();
            for new in s.into_iter().chain(near) {
                if let Some(r) = all.iter_mut().find(|r| r.dir == new.dir) { *r = new }
            }
            if this.projects[ix].repos != all {
                this.projects[ix].set_repos(all);
                this.reload_diffs(ix, cx);
            }
        });
    }

    fn reload_diffs(&mut self, ix: usize, cx: &mut Context<Self>) {
        let p = &self.projects[ix];
        for t in &p.tabs {
            let Tab::Diff(d) = t else { continue };
            let (repo, path, staged, commit, against) = (d.repo.clone(), d.path.clone(), d.staged, d.commit.clone(), d.against.clone());
            let root = p.root.join(&repo);
            // Commit cũ không đổi: đọc một lần là đủ.
            if commit.is_some() && !d.hunks.is_empty() { continue }
            let (old, other) = (commit.clone(), against.clone());
            let read = move || {
                let r = match &old {
                    _ if other.is_some() => git::compare_files(other.as_deref().unwrap(), &path),
                    Some((id, parent)) => git::commit_diff(&root, parent.as_deref(), id, &path),
                    None => git::diff(&root, &path, staged),
                };
                (r, path)
            };
            self.background(p.id, cx, read, move |this, ix, (r, path), _| {
                let found = this.projects[ix].tabs.iter_mut().find_map(|t| match t {
                    Tab::Diff(d) if d.repo == repo && d.path == path && d.staged == staged && d.commit == commit && d.against == against => Some(d),
                    _ => None,
                });
                if let (Some(d), Ok(h)) = (found, r) {
                    d.hunks = h;
                }
            });
        }
    }

    pub fn show_diff(&mut self, path: PathBuf, staged: bool, commit: Option<(String, Option<String>)>, cx: &mut Context<Self>) {
        let Some(repo) = self.cur().map(|p| p.repo.clone()) else { return };
        self.open_diff(DiffTab { repo, path, staged, commit, against: None, hunks: vec![] }, cx);
    }

    pub fn open_diff(&mut self, new: DiffTab, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        p.tab = p.tabs.iter().position(|t| matches!(t, Tab::Diff(d) if d.repo == new.repo && d.path == new.path && d.staged == new.staged && d.commit == new.commit && d.against == new.against)).unwrap_or_else(|| {
            p.tabs.push(Tab::Diff(new));
            p.tabs.len() - 1
        });
        self.reload_diffs(self.active, cx);
        cx.notify();
    }

    /// Chạy một lệnh git rồi nạp lại trạng thái, kể cả khi lệnh lỗi.
    pub fn git(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&Path) -> anyhow::Result<()> + Send + 'static) {
        if let Some(repo) = self.cur().map(|p| p.repo.clone()) { self.git_in(repo, cx, f) }
    }

    pub fn git_in(&mut self, repo: PathBuf, cx: &mut Context<Self>, f: impl FnOnce(&Path) -> anyhow::Result<()> + Send + 'static) {
        let Some(p) = self.cur() else { return };
        let root = p.root.join(repo);
        self.background(p.id, cx, move || f(&root), |this, ix, r, cx| {
            if let Err(e) = r {
                this.say(format!("Git: {e:#}"), true, cx);
            }
            this.reload_diffs(ix, cx);
            this.refresh_git(cx);
        });
    }

    pub fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.commit_input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return self.say(t("Hãy nhập nội dung commit"), true, cx);
        }
        if !self.cur().and_then(|p| p.git.as_ref()).is_some_and(|g| g.files.iter().any(git::Change::staged)) {
            return self.say(t("Chưa có thay đổi nào được stage"), true, cx);
        }
        let Some(p) = self.cur() else { return };
        let (root, id) = (p.repo_root(), p.id);
        let job = cx.background_executor().spawn(async move { git::commit(&root, &text) });
        cx.spawn_in(window, async move |this, cx| {
            let r = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match r {
                    Ok(()) => {
                        this.commit_input.update(cx, |i, cx| i.set_value("", window, cx));
                        this.say(t("Đã commit"), false, cx);
                    }
                    Err(e) => this.say(format!("Git: {e:#}"), true, cx),
                }
                if let Some(ix) = this.projects.iter().position(|p| p.id == id) {
                    this.reload_diffs(ix, cx);
                }
                this.refresh_git(cx);
            });
        })
        .detach();
    }

    pub fn discard(&mut self, repo: PathBuf, hunk: git::Hunk, window: &mut Window, cx: &mut Context<Self>) {
        let r = window.prompt(PromptLevel::Warning, t("Bỏ đoạn thay đổi này?"), Some(t("Đoạn này sẽ trở lại như trong git, không hoàn tác được.")), &[t("Huỷ"), t("Bỏ thay đổi")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if r.await == Ok(1) {
                let _ = this.update(cx, |this, cx| this.git_in(repo, cx, move |root| git::discard_hunk(root, &hunk)));
            }
        })
        .detach();
    }

    // ---- Tìm kiếm ----

    pub fn find(&mut self, cx: &mut Context<Self>) {
        self.search_stop.store(true, Ordering::Relaxed);
        let stop = Arc::new(AtomicBool::new(false));
        self.search_stop = stop.clone();
        self.search.text = self.search_input.read(cx).value().to_string();
        let Some(p) = self.cur() else { return };
        if self.search.text.chars().count() < 2 {
            self.results = None;
            self.searching = false;
            cx.notify();
            return;
        }
        let (root, q, flag, id) = (p.root.clone(), self.search.clone(), stop.clone(), p.id);
        self.searching = true;
        let t = cx.background_executor().spawn(async move { search::run(&root, &q, &flag).map_err(|e| e.to_string()) });
        cx.spawn(async move |this, cx| {
            let r = t.await;
            let _ = this.update(cx, |this, cx| {
                if !stop.load(Ordering::Relaxed) && this.cur().is_some_and(|p| p.id == id) {
                    this.results = Some(r);
                    this.searching = false;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    // ---- Terminal ----

    pub fn terminal(&mut self, command: Option<&str>, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(root) = self.cur().map(|p| p.root.clone()) { self.terminal_in(&root, command, title, window, cx) }
    }

    pub fn terminal_in(&mut self, dir: &Path, command: Option<&str>, title: &str, window: &mut Window, cx: &mut Context<Self>) {
        let vars = self.cur().map(|p| esu_core::github::env(&p.root, self.store.dir())).unwrap_or_default();
        self.open_terminal(dir, command, title, vars, window, cx);
    }

    pub fn open_terminal(&mut self, dir: &Path, command: Option<&str>, title: &str, vars: Vec<(String, String)>, window: &mut Window, cx: &mut Context<Self>) {
        let term = self.id();
        let tx = self.tx.clone();
        let Some(p) = self.cur_mut() else { return };
        match Terminal::start(dir, command, vars, 100, 12, bridge_term(tx, p.id, term)) {
            Ok(t) => {
                let v = cx.new(|cx| TermView::new(t, title.into(), cx));
                window.focus(&v.focus_handle(cx), cx);
                p.terms.push((term, v));
                p.term = p.terms.len() - 1;
                (self.panel, self.panel_open) = (Panel::Terminal, true);
            }
            Err(e) => self.say(tr!("Không mở được terminal: {e}"), true, cx),
        }
        cx.notify();
    }

    pub fn close_terminal(&mut self, i: usize, cx: &mut Context<Self>) {
        if let Some(p) = self.cur_mut()
            && i < p.terms.len()
        {
            p.terms.remove(i);
            p.term = p.term.min(p.terms.len().saturating_sub(1));
            if p.terms.is_empty() {
                self.panel_open = false;
            }
            cx.notify();
        }
    }

    // ---- Bảo mật ----

    pub fn scan(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        if std::mem::replace(&mut p.scanning, true) {
            return;
        }
        let (root, id) = (p.root.clone(), p.id);
        let work = move || security::CVE.find().and_then(|e| security::scan(&e, &root)).map_err(|e| format!("{e:#}"));
        self.background(id, cx, work, move |this, ix, r, _| {
            if let Ok(r) = &r {
                this.fresh_cves(id, r);
            }
            this.projects[ix].report = Some(r);
            this.projects[ix].scanning = false;
        });
        cx.notify();
    }

    pub fn ask_cves(&mut self, only: Option<usize>, cx: &mut Context<Self>) {
        let Some(Some(Ok(r))) = self.cur().map(|p| &p.report) else {
            return self.say(t("Hãy quét CVE trước"), true, cx);
        };
        let items: Vec<_> = match only {
            Some(i) => r.findings.get(i).into_iter().collect(),
            // Danh sách đã xếp: đang bị khai thác trước, rồi theo mức độ.
            None => r.findings.iter().filter(|f| f.exploited.is_some() || f.level >= security::Level::High).take(15).collect(),
        };
        if items.is_empty() {
            return self.say(t("Không có lỗ hổng mức cao để phân tích"), false, cx);
        }
        let prompt = security::prompt(&items);
        self.ask(prompt, cx);
    }

    /// Quét mã nguồn, kết quả hiện ở trang riêng. Đang quét thì dừng.
    pub fn scan_code(&mut self, kind: codescan::Kind, window: &mut Window, cx: &mut Context<Self>) {
        let own = esu_core::os::bundled(&esu_core::os::exe(match kind { codescan::Kind::Owasp => "semgrep/osemgrep", codescan::Kind::Secrets => "gitleaks/gitleaks", codescan::Kind::Malware => "yara-x/yr" }));
        if own.is_none() && esu_core::rpc::which(kind.program()).is_none() {
            return self.offer_install(if kind == codescan::Kind::Malware { "yara-x" } else { kind.program() }, window, cx);
        }
        self.page(Page::Code(kind), window, cx);
        let Some(p) = self.cur_mut() else { return };
        if p.code[kind as usize].running.take().is_some() {
            return cx.notify();
        }
        let stop = codescan::Stop::default();
        let (flag, mine) = (stop.0.clone(), stop.0.clone());
        p.code[kind as usize].running = Some(stop);
        let (root, id) = (p.root.clone(), p.id);
        let scope = p.code[kind as usize].scope.clone();
        let work = move || match kind {
            codescan::Kind::Malware => malware::scan(&root, &scope, own.as_deref(), &flag),
            _ => codescan::scan(kind, &root, own.as_deref(), &flag),
        }.map_err(|e| format!("{e:#}"));
        self.background(id, cx, work, move |this, ix, r, _| {
            let s = &mut this.projects[ix].code[kind as usize];
            // Đã dừng, hoặc một lượt mới hơn đang chạy: giữ kết quả cũ.
            if s.running.as_ref().is_some_and(|s| Arc::ptr_eq(&s.0, &mine)) {
                *s = CodeScan { report: Some(r), scope: std::mem::take(&mut s.scope), ..CodeScan::default() };
            }
        });
        cx.notify();
    }

    /// Quét mã độc trong một phần khác của dự án. Bỏ lượt đang chạy và kết quả của phần trước.
    pub fn scan_malware(&mut self, scope: malware::Scope, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        let s = &mut p.code[codescan::Kind::Malware as usize];
        if s.scope != scope {
            *s = CodeScan { scope, ..CodeScan::default() };
        }
        self.scan_code(codescan::Kind::Malware, window, cx);
    }

    /// Mở chỗ được báo: dòng trong file, hoặc phần thay đổi khi đã quét một commit hay pull request.
    pub fn open_issue(&mut self, kind: codescan::Kind, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let Some(Ok(r)) = &p.code[kind as usize].report else { return };
        let Some(f) = r.issues.get(i) else { return };
        match r.change.clone() {
            Some(c) => self.open_diff(DiffTab { repo: c.repo, path: f.file.clone(), staged: false, commit: Some((c.head, c.base)), against: None, hunks: vec![] }, cx),
            None => {
                let (path, at) = (p.root.join(&f.file), (f.line - 1, f.column - 1));
                self.open(&path, Some(at), None, window, cx);
            }
        }
    }

    pub fn ask_code(&mut self, kind: codescan::Kind, only: Option<usize>, cx: &mut Context<Self>) {
        let Some(Some(Ok(r))) = self.cur().map(|p| &p.code[kind as usize].report) else { return };
        let items: Vec<_> = match only {
            Some(i) => r.issues.get(i).into_iter().collect(),
            None => r.issues.iter().take(20).collect(),
        };
        if !items.is_empty() {
            let prompt = if kind == codescan::Kind::Malware { malware::prompt(r, &items) } else { codescan::prompt(kind, &items) };
            self.ask(prompt, cx);
        }
    }

    /// Bản chạy từ mã nguồn không có công cụ đi kèm: hỏi rồi mới cài.
    fn offer_install(&mut self, program: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let run = format!("brew install {program}");
        self.offer(program.into(), run.clone(), run, window, cx);
    }

    /// Language server của file đang mở: bật nếu vừa cài xong, chưa có thì hỏi để cài.
    pub fn language_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.active;
        let Some(f) = self.cur().and_then(Project::file).filter(|f| f.doc.is_none()) else { return };
        match lsp::availability(f.language) {
            lsp::Availability::Missing { program, install } => self.offer(program.into(), install.into(), install.into(), window, cx),
            lsp::Availability::Ready { program } => {
                self.projects[ix].missing.remove(program);
                self.attach_all(ix, cx);
                cx.notify();
            }
            lsp::Availability::Unsupported => {}
        }
    }

    pub(crate) fn offer(&mut self, program: String, shown: String, install: String, window: &mut Window, cx: &mut Context<Self>) {
        let a = window.prompt(PromptLevel::Info, &tr!("Chưa cài {program}"), Some(&tr!("IDE sẽ chạy lệnh này trong terminal:\n{shown}\n\nCài xong IDE tự nhận ra.")), &[t("Huỷ"), t("Cài")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if a.await != Ok(1) { return }
            let _ = this.update_in(cx, |this, window, cx| this.terminal(Some(&install), &install, window, cx));
        })
        .detach();
    }

    // ---- Debug ----

    pub fn toggle_breakpoint(&mut self, cx: &mut Context<Self>) {
        let ix = self.active;
        let Some(f) = self.cur().and_then(Project::file) else { return };
        let (path, line) = (f.path.clone(), f.editor.read(cx).cursor_position().line + 1);
        let p = &mut self.projects[ix];
        let set = p.breakpoints.entry(path.clone()).or_default();
        if !set.remove(&line) {
            set.insert(line);
        }
        let lines: Vec<u32> = set.iter().copied().collect();
        if let Some(s) = p.debug.as_ref().and_then(|d| d.session.clone()) {
            let (id, at) = (p.id, path.clone());
            self.background(id, cx, move || s.set_breakpoints(&at, &lines), |this, _, r, cx| {
                if let Err(e) = r {
                    this.say(tr!("Điểm dừng: {e:#}"), true, cx);
                }
            });
        }
        self.mark(ix, &path, cx);
        cx.notify();
    }

    fn debug_targets(&self) -> Vec<(SharedString, SharedString, Pick)> {
        let Some(p) = self.cur() else { return vec![] };
        let mut out = vec![];
        if let Some(f) = p.file().filter(|f| f.language == "python") {
            out.push((p.rel(&f.path).display().to_string().into(), t("Python, file đang mở").into(), Pick::Debug("python", f.path.clone())));
        }
        for (dir, lang) in [("target/debug", "rust"), (".build/debug", "swift"), ("build", "cpp"), ("bin", "cpp"), ("", "cpp")] {
            for e in files::list(&p.root.join(dir)).into_iter().filter(|e| !e.is_dir && !e.name.contains('.')) {
                if is_program(&e.path) {
                    out.push((e.name.into(), format!("{}, lldb", if dir.is_empty() { t("thư mục gốc") } else { dir }).into(), Pick::Debug(lang, e.path)));
                }
            }
        }
        out
    }

    fn start_debug(&mut self, language: &'static str, target: PathBuf, cx: &mut Context<Self>) {
        let tx = self.tx.clone();
        let Some(p) = self.cur_mut() else { return };
        let launch = match dap::launch(language, &target, &p.root) {
            Ok(l) => l,
            Err(e) => return self.say(format!("{e:#}"), true, cx),
        };
        p.debug = Some(Debugging { session: None, thread: None, reason: t("Đang khởi động").into(), frames: vec![], variables: vec![], output: String::new() });
        let bps: Vec<_> = p.breakpoints.iter().filter(|b| !b.1.is_empty()).map(|(p, l)| (p.clone(), l.iter().copied().collect())).collect();
        let (root, id) = (p.root.clone(), p.id);
        (self.side, self.side_open, self.panel, self.panel_open) = (Side::Debug, true, Panel::Debug, true);
        let events = bridge(tx, id, Msg::Dap);
        self.background(id, cx, move || dap::Session::start(&launch, &root, &bps, events), |this, ix, r, cx| match r {
            Ok(s) => {
                let s = Arc::new(s);
                match &mut this.projects[ix].debug {
                    Some(d) => {
                        d.session = Some(s);
                        if d.thread.is_none() {
                            d.reason = t("Đang chạy").into();
                        } else {
                            this.inspect(ix, 0, cx);
                        }
                    }
                    // Người dùng đã bấm dừng, hoặc chương trình đã chạy xong.
                    None => cx.background_executor().spawn(async move { drop(s) }).detach(),
                }
            }
            Err(e) => {
                this.projects[ix].debug = None;
                this.say(format!("Debug: {e:#}"), true, cx);
            }
        });
        cx.notify();
    }

    /// Nạp ngăn xếp và biến của một khung.
    pub fn inspect(&mut self, ix: usize, frame: usize, cx: &mut Context<Self>) {
        let p = &self.projects[ix];
        let Some(d) = &p.debug else { return };
        let (Some(s), Some(t)) = (d.session.clone(), d.thread) else { return };
        let work = move || -> anyhow::Result<_> {
            let frames = s.stack(t)?;
            let mut vars = vec![];
            if let Some(f) = frames.get(frame) {
                for scope in s.scopes(f.id)? {
                    let r = scope.reference;
                    // Thanh ghi và biến toàn cục rất nhiều: chỉ nạp khi bấm mở.
                    let open = !matches!(scope.name.as_str(), "Registers" | "Globals");
                    vars.push((0, scope));
                    if !open {
                        continue;
                    }
                    vars.extend(s.variables(r)?.into_iter().map(|v| (1, v)));
                }
            }
            Ok((frames, vars))
        };
        self.background(p.id, cx, work, move |this, ix, r, cx| {
            let Some(d) = &mut this.projects[ix].debug else { return };
            match r {
                Ok((frames, vars)) => {
                    (d.frames, d.variables) = (frames, vars);
                    this.mark_all(ix, cx);
                }
                Err(e) => this.say(format!("Debug: {e:#}"), true, cx),
            }
        });
    }

    /// Mở hoặc gập một biến có phần bên trong.
    pub fn expand_variable(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        let id = p.id;
        let Some(d) = &mut p.debug else { return };
        let Some((depth, v)) = d.variables.get(i).cloned() else { return };
        let end = d.variables[i + 1..].iter().position(|x| x.0 <= depth).map_or(d.variables.len(), |n| i + 1 + n);
        if end > i + 1 {
            d.variables.drain(i + 1..end);
            cx.notify();
            return;
        }
        let (Some(s), r) = (d.session.clone(), v.reference) else { return };
        self.background(id, cx, move || s.variables(r).unwrap_or_default(), move |this, ix, vars, _| {
            if let Some(d) = &mut this.projects[ix].debug
                && d.variables.get(i).is_some_and(|x| x.1.reference == r)
            {
                d.variables.splice(i + 1..i + 1, vars.into_iter().map(|v| (depth + 1, v)));
            }
        });
    }

    pub fn step(&mut self, command: &'static str, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let Some(d) = &p.debug else { return };
        let (Some(s), Some(t)) = (d.session.clone(), d.thread) else { return };
        self.background(p.id, cx, move || s.step(command, t), |this, _, r, cx| {
            if let Err(e) = r {
                this.say(format!("Debug: {e:#}"), true, cx);
            }
        });
    }

    fn stop_debug(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(d) = self.projects[ix].debug.take() {
            cx.background_executor().spawn(async move { drop(d.session) }).detach();
            self.mark_all(ix, cx);
            cx.notify();
        }
    }

    // ---- Sự kiện từ nền ----

    fn on(&mut self, id: u64, m: Msg, window: &mut Window, cx: &mut Context<Self>) {
        let m = match m {
            Msg::Ask(v, back) => {
                if v["op"] == "web" {
                    match self.asked(&v) { Some(ix) => self.on_web(ix, &v, back, window, cx), None => { let _ = back.send(json!({"error": "Dự án này chưa mở trong Esu IDE"})); } }
                    return;
                }
                let _ = back.send(self.on_ask(&v, window, cx));
                return;
            }
            Msg::Hint(run, e) => return self.on_hint(run, e, cx),
            m => m,
        };
        let Some(ix) = self.projects.iter().position(|p| p.id == id) else { return };
        let shown = ix == self.active;
        let p = &mut self.projects[ix];
        match m {
            Msg::Term(term, events) => {
                let Some(view) = p.terms.iter().find(|t| t.0 == term).map(|t| t.1.clone()) else { return };
                for e in events {
                    match e {
                        term::Event::Dirty => {}
                        term::Event::Title(_) => {}
                        term::Event::Copy(t) => cx.write_to_clipboard(ClipboardItem::new_string(t)),
                        term::Event::Exited => view.update(cx, |v, _| v.exited = true),
                    }
                }
                // Lệnh trong terminal có thể đã đổi git: xem lại khi màn hình vừa yên.
                if shown && self.wants_history() {
                    self.git_soon = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(600)).await;
                        let _ = this.update(cx, |this, cx| this.refresh_git(cx));
                    }));
                }
                // Terminal không hiện thì khỏi chụp lại màn hình.
                if shown && self.panel_open && self.panel == Panel::Terminal {
                    view.update(cx, |v, cx| v.refresh(cx));
                }
                let p = &mut self.projects[ix];
                if view.read(cx).exited {
                    p.terms.retain(|t| t.0 != term);
                    p.term = p.term.min(p.terms.len().saturating_sub(1));
                    if p.terms.is_empty() && shown && self.panel == Panel::Terminal {
                        self.panel_open = false;
                        self.focus_tab(window, cx);
                    }
                    cx.notify();
                }
            }
            // Sự kiện muộn của phiên đã đóng không được đụng tới phiên đang mở.
            Msg::Agent(run, e) => {
                let (id, back) = (p.id, p.slot);
                let Some(at) = p.chats().position(|c| c.run == run) else { return };
                // Tab nền được đưa ra trước trong lúc xử lý rồi trả về chỗ cũ.
                p.show_chat(at);
                self.on_agent(ix, at == back, e, window, cx);
                if let Some(p) = self.by_id(id) { p.show_chat(back) }
            }
            Msg::Ask(..) | Msg::Hint(..) => {}
            Msg::Lsp(lsp::Event::Diagnostics { path, items }) => {
                if let Some(f) = p.find(&path) { f.served = true }
                self.show_problems(ix, path, items, cx);
            }
            Msg::Lsp(lsp::Event::Ready { .. }) => {}
            Msg::Lsp(lsp::Event::Exited { program }) => {
                // Server do IDE tự dừng thì đã không còn trong `servers`.
                if p.servers.remove(program).is_some() {
                    for t in &mut p.tabs { if let Tab::File(f) = t && f.doc.as_ref().is_some_and(|d| d.client.program == program) { f.served = false } }
                    p.missing.insert(program, tr!("{program} đã dừng bất thường"));
                    self.say(tr!("{program} đã dừng bất thường"), true, cx);
                }
            }
            Msg::Dap(e) => {
                let Some(d) = &mut p.debug else { return };
                match e {
                    dap::Event::Output(s) => {
                        d.output += &s;
                        if d.output.len() > 200_000 {
                            let cut = d.output.floor_char_boundary(100_000);
                            d.output.drain(..cut);
                        }
                    }
                    dap::Event::Continued => {
                        (d.thread, d.reason) = (None, t("Đang chạy").into());
                        self.mark_all(ix, cx);
                    }
                    dap::Event::Stopped { thread, reason } => {
                        (d.thread, d.reason) = (Some(thread), reason);
                        self.after_stop(ix, window, cx);
                    }
                    dap::Event::Exited => {
                        self.stop_debug(ix, cx);
                        self.say(t("Phiên debug đã kết thúc"), false, cx);
                    }
                }
                cx.notify();
            }
        }
    }

    /// Nhảy tới dòng đang dừng khi đã có ngăn xếp.
    fn after_stop(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.inspect(ix, 0, cx);
        let id = self.projects[ix].id;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(p) = this.cur().filter(|p| p.id == id) else { return };
                let at = p.debug.as_ref().and_then(|d| d.frames.first()).and_then(|f| Some((f.path.clone()?, f.line)));
                if let Some((path, line)) = at.filter(|a| a.1 > 0 && a.0.exists()) {
                    this.open(&path, Some((line - 1, 0)), None, window, cx);
                    this.mark_all(this.active, cx);
                }
            });
        })
        .detach();
    }

    /// Nạp lại file đã đổi trên đĩa; có sửa dở thì chỉ báo, không đè.
    pub(crate) fn check_disk(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let mut moved = vec![];
        for t in &mut self.projects[ix].tabs {
            if let Tab::Doc(d) = t {
                let m = files::modified(&d.path);
                if m.is_some() && m != d.seen { d.seen = m; d.reader.update(cx, |r, cx| r.touch(cx)); }
            }
            let Tab::File(f) = t else { continue };
            let m = files::modified(&f.path);
            if m.is_none() || m == f.seen {
                continue;
            }
            if f.dirty {
                f.conflict = true;
            } else if let Ok(l) = files::load(&f.path) {
                f.seen = l.modified;
                f.lines = l.text.split('\n').count();
                f.editor.update(cx, |e, cx| {
                    let (at, scroll) = (e.cursor(), e.scroll_offset());
                    e.set_value(l.text, window, cx);
                    let mut at = at.min(e.text().len());
                    while !e.text().is_char_boundary(at) { at -= 1 }
                    e.set_selected_range(at..at, cx);
                    e.set_scroll_offset(scroll, cx);
                });
                if let Some(r) = &f.reader { r.update(cx, |r, cx| r.touch(cx)); }
                if let Some(d) = &f.doc {
                    d.sync(f.editor.read(cx).text());
                }
                // Số dòng cũ có thể không còn đúng với bản mới.
                if f.touched.take().is_some() {
                    moved.push(f.path.clone());
                }
            }
        }
        for path in moved {
            self.mark(ix, &path, cx);
        }
    }

    fn tick(&mut self, n: u64, window: &mut Window, cx: &mut Context<Self>) {
        if window.is_window_active() && !self.projects.is_empty() {
            self.check_disk(self.active, window, cx);
            // Kho đang chọn mỗi 4 giây; các kho còn lại mỗi 20 giây cho nhẹ máy.
            if n % 5 == 0 || self.cur().is_some_and(|p| p.repos.is_empty()) { self.scan_repos(cx) } else { self.refresh_git(cx) }
        }
        if n % 8 == 0 {
            self.persist(cx);
        }
        // Đợi IDE mở xong rồi mới tải; sau đó theo đúng số giờ đã chọn.
        if n >= 15 && self.cve.auto && now() - self.cve.updated >= i64::from(self.cve.hours) * 3600 && now() >= self.cve_retry {
            self.update_cves(true, window, cx);
        }
        // Bản mới của chính IDE: lúc mở, rồi mỗi 6 giờ.
        if n % 5400 == 3 && crate::update::automatic() && !self.updater.off {
            self.check_update(true, window, cx);
        }
        // Bản mới của extension và engine: lúc mở, rồi mỗi 6 giờ.
        if n % 5400 == 15 && !self.ext.registries().is_empty() {
            self.check_market(window, cx);
        }
        // Claude, git hay công cụ khác có thể vừa sửa code: đọc lại những file đã đổi.
        if (n % 5 == 0 || window.is_window_active()) && self.cur().is_some_and(|p| p.state != State::Asleep) {
            self.reindex(self.active, cx);
            self.wake_servers(cx);
        }
        // Dự án nền: xem có ai sửa gì không, mỗi dự án 20 giây một lần và không cùng lúc.
        for (_, p) in self.projects.iter().enumerate().filter(|(i, p)| *i != self.active && p.state != State::Asleep && (n + *i as u64) % 5 == 0) {
            let root = p.root.clone();
            self.background(p.id, cx, move || git::print(&root), |this, ix, now, _| {
                let Some(now) = now.filter(|_| ix != this.active) else { return };
                let p = &mut this.projects[ix];
                // Claude đang làm thì đã có dấu riêng, xong việc mới báo.
                p.news |= p.print.replace(now).is_some_and(|old| old != now) && !matches!(p.pulse(), Pulse::Working | Pulse::Waiting);
            });
        }
        let own: Vec<_> = self.projects.iter().map(|p| (p.root.clone(), p.chats().filter(|c| c.agent.is_some()).filter_map(|c| c.session.clone()).collect())).collect();
        let accounts = self.profiles.clone();
        // Đo ở luồng nền: duyệt cây tiến trình tốn vài mili giây.
        let here = self.cur().map(|p| p.id);
        let jobs: Vec<_> = self.projects.iter().map(|p| {
            let lsp: Vec<i32> = p.servers.values().map(|s| s.pid()).collect();
            let agents: Vec<i32> = p.chats().filter_map(|c| Some(c.agent.as_ref()?.pid())).chain(self.hint.pid().filter(|_| here == Some(p.id))).collect();
            let other: Vec<i32> = p.terms.iter().map(|t| t.1.read(cx).term.pid()).chain(p.debug.iter().filter_map(|d| Some(d.session.as_ref()?.pid()))).collect();
            (p.id, [lsp, agents, other])
        }).collect();
        let t = cx.background_executor().spawn(async move {
            let shell = process::footprint(std::process::id() as i32).unwrap_or(0);
            let live: Vec<_> = accounts.iter().flat_map(sessions::live).collect();
            let all: Vec<_> = jobs.into_iter().zip(outside(&own, &live)).map(|((id, g), o)| (id, g.map(|v| v.into_iter().map(process::tree_footprint).sum::<u64>()), o)).collect();
            (shell, all)
        });
        cx.spawn(async move |this, cx| {
            let (shell, all) = t.await;
            let _ = this.update(cx, |this, cx| {
                this.shell_ram = shell;
                let here = this.cur().map(|p| p.id);
                for (id, ram, outside) in all {
                    if let Some(p) = this.by_id(id) {
                        p.ram = ram;
                        p.news |= std::mem::replace(&mut p.outside, outside).is_some() && outside.is_none() && here != Some(id);
                    }
                }
                this.reclaim(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn reclaim(&mut self, cx: &mut Context<Self>) {
        // Mỗi tab Claude là một tiến trình riêng: tab nền để yên lâu thì dừng, câu sau tự nối lại phiên.
        self.cool_hint(cx);
        let after = self.policy.cool_after;
        let gone: Vec<_> = self.projects.iter_mut().flat_map(|p| &mut p.others).filter(|c| !c.working() && c.last.is_none_or(|t| t.elapsed() >= after)).filter_map(|c| c.agent.take()).collect();
        if !gone.is_empty() {
            cx.background_executor().spawn(async move { drop(gone) }).detach();
        }
        let loads: Vec<_> = self.projects.iter().enumerate().map(|(i, p)| Load {
            state: p.state, idle: p.last.elapsed(), active: i == self.active, busy: p.busy(cx),
            language_servers: p.ram[0], idle_agents: if p.chats().any(Chat::working) { 0 } else { p.ram[1] }, other: p.ram[2],
        }).collect();
        for a in governor::plan(self.shell_ram, &loads, &self.policy) {
            match a {
                Reclaim::StopLanguageServers(i) => {
                    self.detach(i, cx);
                    self.projects[i].state = State::Cool;
                }
                Reclaim::StopIdleAgents(i) => {
                    let gone: Vec<_> = self.projects[i].chats_mut().filter(|c| !c.working()).filter_map(|c| c.agent.take()).collect();
                    cx.background_executor().spawn(async move { drop(gone) }).detach();
                }
                Reclaim::Sleep(i) => self.sleep(i, cx),
            }
        }
    }

    pub fn total_ram(&self) -> u64 {
        self.shell_ram + self.projects.iter().flat_map(|p| p.ram).sum::<u64>()
    }

    // ---- Bảng chọn ----

    pub fn pick(&mut self, mode: Mode, hint: &str, all: Vec<(SharedString, SharedString, Pick)>, window: &mut Window, cx: &mut Context<Self>) {
        let before = self.palette.take().map_or_else(|| window.focused(cx), |p| p.before);
        let shown = (0..all.len()).collect();
        self.palette = Some(Palette { mode, all, shown, index: 0, scroll: UniformListScrollHandle::new(), before });
        let hint = SharedString::from(hint.to_string());
        self.palette_input.update(cx, |i, cx| {
            i.set_placeholder(hint, window, cx);
            i.set_value("", window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    /// Đổ kết quả tìm ở nền vào bảng đang chờ.
    pub(crate) fn fill(&mut self, all: Vec<(SharedString, SharedString, Pick)>, cx: &mut Context<Self>) {
        if let Some(p) = self.palette.as_mut().filter(|p| p.mode == Mode::Pick && p.all.is_empty()) {
            p.all = all;
            self.filter(cx);
        }
    }

    pub(crate) fn filter(&mut self, cx: &mut Context<Self>) {
        let q = self.palette_input.read(cx).value();
        let symbols = self.cur().map(|p| p.symbols.clone());
        let Some(p) = &mut self.palette else { return };
        if let (Mode::Symbols, Some(s)) = (p.mode, symbols) {
            p.all = s.find(q.trim(), 200).into_iter().map(|(f, s0)| {
                let name = if s0.parent.is_empty() { s0.name.to_string() } else { format!("{}.{}", s0.parent, s0.name) };
                (name.into(), format!("{}:{}", f.display(), s0.line + 1).into(), Pick::Location(s.root.join(&f), s0.line, s0.col))
            }).collect();
            p.shown = (0..p.all.len()).collect();
            p.index = 0;
            p.scroll.scroll_to_item(0, ScrollStrategy::Top);
            return cx.notify();
        }
        let mut v: Vec<(i32, usize)> = p.all.iter().enumerate().filter_map(|(i, a)| Some((search::fuzzy(&q, &a.0)?, i))).collect();
        if !q.trim().is_empty() {
            v.sort_by_key(|x| std::cmp::Reverse(x.0));
        }
        p.shown = v.into_iter().map(|x| x.1).collect();
        p.index = 0;
        p.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn move_pick(&mut self, by: isize, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.palette
            && !p.shown.is_empty()
        {
            p.index = (p.index as isize + by).rem_euclid(p.shown.len() as isize) as usize;
            p.scroll.scroll_to_item(p.index, ScrollStrategy::Nearest);
            cx.notify();
        }
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.palette.take() {
            match p.before {
                Some(f) => window.focus(&f, cx),
                None => self.focus_tab(window, cx),
            }
            cx.notify();
        }
    }

    pub fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = &self.palette else { return };
        let text = self.palette_input.read(cx).value().trim().to_string();
        let mode = p.mode;
        let pick = p.shown.get(p.index).map(|i| p.all[*i].2.clone());
        self.dismiss(window, cx);
        match mode {
            Mode::Line => {
                let mut n = text.split([':', ',']).map(|x| x.trim().parse::<u32>().ok());
                if let (Some(l), Some(f)) = (n.next().flatten().filter(|l| *l > 0), self.cur().and_then(Project::file)) {
                    let c = n.next().flatten().unwrap_or(1).max(1) - 1;
                    f.editor.clone().update(cx, |e, cx| e.set_cursor_position(lsp_types::Position::new(l - 1, c), window, cx));
                }
            }
            Mode::Rename => self.rename(text, window, cx),
            Mode::NewFile => self.create(&text, window, cx),
            Mode::NewFolder => self.create_folder(&text, cx),
            Mode::RenameFile => self.rename_file(&text, window, cx),
            Mode::Market if !text.is_empty() => self.add_market(text, window, cx),
            Mode::Market => {}
            Mode::NewAccount if !text.is_empty() => self.new_account(&text, window, cx),
            Mode::NewAccount => {}
            Mode::NewBranch if !text.is_empty() => {
                let from = self.branch_from.take();
                self.git(cx, move |r| git::create_branch(r, &text, from.as_deref()));
            }
            Mode::NewBranch => {}
            Mode::ScanPull => {
                let Some(repo) = self.cur().map(|p| p.repo.clone()) else { return };
                match (malware::pull_number(&text), pick) {
                    (Some(n), _) => self.scan_malware(malware::Scope::Pull(repo, n), window, cx),
                    (None, Some(Pick::Branch(b, _))) => self.scan_malware(malware::Scope::Branch(repo, b), window, cx),
                    _ => self.say(t("Hãy gõ số pull request, dán địa chỉ của nó, hoặc chọn một nhánh"), true, cx),
                }
            }
            Mode::Pick | Mode::Files | Mode::Symbols => match pick {
                Some(Pick::File(f)) => self.open(&f, None, None, window, cx),
                Some(Pick::Location(f, l, c)) => self.open(&f, Some((l, c)), None, window, cx),
                Some(Pick::Account(a)) => self.set_profile(a, window, cx),
                Some(Pick::Github(id, a)) => self.use_github(id, a, cx),
                Some(Pick::Connect(p)) => self.connect_account(p, cx),
                Some(Pick::Task(t)) => self.terminal(Some(&t.command), &t.label, window, cx),
                Some(Pick::Branch(b, k)) => self.git(cx, move |r| git::switch(r, &b, k)),
                Some(Pick::Command(c)) => self.run(c, window, cx),
                Some(Pick::Debug(l, t)) => self.start_debug(l, t, cx),
                Some(Pick::Rewind(u)) => self.rewind(u, cx),
                Some(Pick::ClaudeMode(m)) => self.set_mode(m, cx),
                Some(Pick::Insert(x)) => self.insert_chat(&x, window, cx),
                Some(Pick::Send(x)) => drop(self.ask(x, cx)),
                Some(Pick::Ext(e, c)) => self.run_ext(&e, &c, window, cx),
                Some(Pick::Language(l)) => {
                    self.language = l;
                    self.apply_look(window, cx);
                    self.persist(cx);
                }
                Some(Pick::Theme(x)) => {
                    self.theme = x;
                    self.apply_look(window, cx);
                    self.persist(cx);
                }
                Some(Pick::OpenWith(f, w)) => self.open_with(&f, w, window, cx),
                Some(Pick::Diff(repo, path, commit)) => self.open_diff(DiffTab { repo, path, staged: false, commit, against: None, hunks: vec![] }, cx),
                Some(Pick::None) | None => {}
            },
        }
    }

    fn create(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        let inside = Path::new(name).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        if name.is_empty() || !inside {
            return self.say(t("Tên file phải nằm trong dự án"), true, cx);
        }
        let path = p.root.join(name);
        let r = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::File::create_new(&path));
        match r {
            Ok(_) => {
                for a in path.ancestors().skip(1).take_while(|a| *a != p.root) {
                    p.expanded.insert(a.into());
                }
                p.index = None;
                p.list();
                self.tree_pick = Some(path.clone());
                self.open(&path, None, None, window, cx);
            }
            Err(e) => self.say(tr!("Không tạo được {name}: {e}"), true, cx),
        }
    }

    // ---- Lệnh LSP ----

    pub(crate) fn lsp(&mut self, method: &'static str, extra: Value, window: &mut Window, cx: &mut Context<Self>, done: impl FnOnce(&mut Self, Value, &mut Window, &mut Context<Self>) + 'static) {
        let Some(f) = self.cur().and_then(Project::file) else { return };
        let Some(d) = f.doc.clone() else { return self.say(t("File này chưa có language server"), true, cx) };
        let e = f.editor.read(cx);
        d.sync(e.text());
        let mut params = json!({"textDocument":{"uri":lsp::uri(&f.path)},"position":e.cursor_position()});
        for (k, v) in extra.as_object().into_iter().flatten() {
            params[k] = v.clone();
        }
        let (tx, rx) = async_channel::bounded(1);
        d.client.request(method, params, move |r| drop(tx.send_blocking(r)));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(r) = rx.recv().await else { return };
            let _ = this.update_in(cx, |this, window, cx| match r {
                Ok(v) => done(this, v, window, cx),
                Err(e) => this.say(format!("{e:#}"), true, cx),
            });
        })
        .detach();
    }

    /// Áp các sửa đổi của LSP lên file: qua editor nếu đang mở, để còn hoàn tác được.
    fn apply(&mut self, path: &Path, edits: Vec<lsp_types::TextEdit>, window: &mut Window, cx: &mut Context<Self>) {
        self.open(path, None, None, window, cx);
        let ix = self.active;
        let Some(editor) = self.projects[ix].find(path).map(|f| f.editor.clone()) else { return };
        editor.update(cx, |e, cx| e.apply_lsp_edits(&edits, window, cx));
    }

    // ---- Lệnh ----

    pub fn run(&mut self, cmd: Cmd, window: &mut Window, cx: &mut Context<Self>) {
        let show = |this: &mut Self, s: Side| {
            this.side_open = !(this.side_open && this.side == s && s == Side::Explorer) || this.side != s;
            this.side = s;
        };
        match cmd {
            Cmd::Commands => {
                let mut all: Vec<_> = COMMANDS.iter().map(|(c, n, k)| (t(n).into(), pretty(k).into(), Pick::Command(*c))).collect();
                all.extend(self.ext_commands().into_iter().map(|(e, c, n)| (n.into(), "".into(), Pick::Ext(e, c))));
                self.pick(Mode::Pick, t("Gõ tên lệnh"), all, window, cx);
            }
            Cmd::QuickOpen => self.quick_open(window, cx),
            Cmd::OpenFolder => {
                let options = PathPromptOptions { files: false, directories: true, multiple: true, prompt: Some(t("Thêm dự án").into()) };
                self.choose_paths(options, window, cx, |this, paths, window, cx| paths.iter().for_each(|p| this.add(p, window, cx)));
            }
            Cmd::NewFile => self.pick(Mode::NewFile, t("Đường dẫn file mới, vd. src/a.rs"), vec![], window, cx),
            Cmd::Save => {
                if let Some(t) = self.cur().map(|p| p.tab) {
                    self.save(self.active, t, false, window, cx);
                }
            }
            Cmd::SaveAll => {
                for t in 0..self.cur().map_or(0, |p| p.tabs.len()) {
                    self.save(self.active, t, false, window, cx);
                }
            }
            Cmd::DeleteFile => self.trash(window, cx),
            Cmd::CloseTab => {
                if let Some(t) = self.cur().map(|p| p.tab) {
                    self.close(t, window, cx);
                }
            }
            Cmd::NextTab | Cmd::PrevTab => {
                if let Some(p) = self.cur_mut().filter(|p| !p.tabs.is_empty()) {
                    let n = p.tabs.len();
                    p.tab = if cmd == Cmd::NextTab { (p.tab + 1) % n } else { (p.tab + n - 1) % n };
                }
                self.focus_tab(window, cx);
            }
            Cmd::GotoLine => self.pick(Mode::Line, t("Dòng, hoặc dòng:cột"), vec![], window, cx),
            Cmd::Rename => self.ask_rename(window, cx),
            Cmd::UndoRename => self.undo_rename(window, cx),
            Cmd::LanguageServers => self.install_servers(window, cx),
            Cmd::AllSymbols => {
                if self.cur().is_none() { return }
                self.pick(Mode::Symbols, t("Tên hàm, lớp, biến trong dự án"), vec![], window, cx);
                self.filter(cx);
            }
            Cmd::Suggest => if let Some(e) = self.cur().and_then(Project::file).map(|f| f.editor.clone()) {
                // Phím gọi lệnh đến từ chính editor, nên mở bảng ở lượt sau.
                window.defer(cx, move |window, cx| e.update(cx, |e, cx| e.show_completions(window, cx)));
            },
            Cmd::Symbols if self.cur().and_then(Project::file).is_some_and(|f| f.doc.is_none()) => {
                let Some(f) = self.cur().and_then(Project::file) else { return };
                let (path, text) = (f.path.clone(), f.editor.read(cx).value());
                let out = esu_core::symbols::read(f.language, &path, &text).symbols.into_iter().map(|s| {
                    let name = if s.parent.is_empty() { s.name.to_string() } else { format!("  {}.{}", s.parent, s.name) };
                    (name.into(), tr!("dòng {}", s.line + 1).into(), Pick::Location(path.clone(), s.line, s.col))
                }).collect();
                self.pick(Mode::Pick, t("Ký hiệu trong file"), out, window, cx);
            }
            Cmd::References if self.cur().and_then(Project::file).is_some_and(|f| f.doc.is_none()) => self.uses(window, cx),
            Cmd::Symbols => self.lsp("textDocument/documentSymbol", json!({}), window, cx, |this, v, window, cx| {
                let Some(path) = this.cur().and_then(Project::file).map(|f| f.path.clone()) else { return };
                let mut out = vec![];
                fn add(v: &Value, depth: usize, path: &Path, out: &mut Vec<(SharedString, SharedString, Pick)>) {
                    for s in v.as_array().into_iter().flatten() {
                        let r = if s["selectionRange"].is_object() { &s["selectionRange"] } else { &s["location"]["range"] };
                        let at = |k: &str| r["start"][k].as_u64().unwrap_or(0) as u32;
                        let l = at("line");
                        out.push((format!("{}{}", "  ".repeat(depth), s["name"].as_str().unwrap_or("")).into(), tr!("dòng {}", l + 1).into(), Pick::Location(path.into(), l, at("character"))));
                        add(&s["children"], depth + 1, path, out);
                    }
                }
                add(&v, 0, &path, &mut out);
                this.pick(Mode::Pick, t("Ký hiệu trong file"), out, window, cx);
            }),
            Cmd::References => self.lsp("textDocument/references", json!({"context":{"includeDeclaration":true}}), window, cx, |this, v, window, cx| {
                let Some(p) = this.cur() else { return };
                let mut texts: std::collections::HashMap<PathBuf, Vec<String>> = Default::default();
                let out: Vec<_> = v.as_array().into_iter().flatten().take(2000).filter_map(|l| {
                    let path = lsp::from_uri(l["uri"].as_str()?)?;
                    let at = |k: &str| l["range"]["start"][k].as_u64().unwrap_or(0) as u32;
                    let (line, col) = (at("line"), at("character"));
                    let lines = texts.entry(path.clone()).or_insert_with(|| std::fs::read_to_string(&path).unwrap_or_default().lines().map(str::to_string).collect());
                    let text = lines.get(line as usize).map(|l| l.trim().chars().take(200).collect::<String>()).unwrap_or_default();
                    Some((text.into(), format!("{}:{}", p.rel(&path).display(), line + 1).into(), Pick::Location(path, line, col)))
                }).collect();
                this.pick(Mode::Pick, t("Mọi nơi dùng"), out, window, cx);
            }),
            Cmd::Format => self.lsp("textDocument/formatting", json!({"options":{"tabSize":4,"insertSpaces":true}}), window, cx, |this, v, window, cx| {
                let edits: Vec<lsp_types::TextEdit> = serde_json::from_value(v).unwrap_or_default();
                if let Some(path) = this.cur().and_then(Project::file).map(|f| f.path.clone()).filter(|_| !edits.is_empty()) {
                    this.apply(&path, edits, window, cx);
                }
            }),
            Cmd::Explorer => show(self, Side::Explorer),
            Cmd::Search => {
                (self.side, self.side_open) = (Side::Search, true);
                self.search_input.update(cx, |i, cx| i.focus(window, cx));
            }
            Cmd::Git => {
                show(self, Side::Git);
                self.scan_repos(cx);
            }
            Cmd::Debug => show(self, Side::Debug),
            Cmd::Security => {
                show(self, Side::Security);
                self.page(Page::Security, window, cx);
                if self.cur().is_some_and(|p| p.report.is_none()) {
                    self.scan(cx);
                }
            }
            Cmd::Processes => self.page(Page::Processes, window, cx),
            Cmd::Browse => {
                if !crate::web::HERE { return self.say(t("Trên Linux, link mở ở trình duyệt ngoài"), false, cx) }
                if self.cur().is_none() { return }
                self.open_web(String::new(), window, cx);
                self.focus_tab(window, cx);
                cx.notify();
            }
            Cmd::Simulator => { if self.simulator(window, cx).is_some() { self.focus_tab(window, cx) } }
            Cmd::Read | Cmd::ReadBeside => {
                let Some((path, now)) = self.cur().and_then(Project::file).map(|f| (f.path.clone(), f.view)) else { return };
                if !Kind::of(&path).is_some_and(Kind::source) { return self.say(t("File này không có bản đọc"), false, cx) }
                let to = if cmd == Cmd::Read { View::Read } else { View::Both };
                self.set_view(&path, if now == to { View::Source } else { to }, cx);
                self.focus_tab(window, cx);
            }
            Cmd::Overview => self.page(Page::Overview, window, cx),
            Cmd::Settings => self.page(Page::Settings, window, cx),
            Cmd::ToggleSide => self.side_open = !self.side_open,
            Cmd::TogglePanel => {
                self.panel_open = !self.panel_open;
                if self.panel_open && self.panel == Panel::Terminal {
                    match self.cur().and_then(|p| p.terms.get(p.term)).map(|t| t.1.clone()) {
                        Some(t) => {
                            window.focus(&t.focus_handle(cx), cx);
                            t.update(cx, |t, cx| t.refresh(cx));
                        }
                        None => self.terminal(None, &esu_core::os::shell_name(), window, cx),
                    }
                } else if !self.panel_open {
                    self.focus_tab(window, cx);
                }
            }
            Cmd::ToggleChat => {
                self.chat_open = !self.chat_open;
                if self.chat_open {
                    self.load_history(cx);
                    self.chat_input.update(cx, |i, cx| i.focus(window, cx));
                } else {
                    self.focus_tab(window, cx);
                }
            }
            Cmd::NewTerminal => self.terminal(None, &esu_core::os::shell_name(), window, cx),
            Cmd::CloseTerminal => {
                if let Some(t) = self.cur().map(|p| p.term) {
                    self.close_terminal(t, cx);
                }
            }
            Cmd::RunTask => {
                let all: Vec<_> = self.cur().into_iter().flat_map(|p| tasks::detect(&p.root)).map(|t| (t.label.clone().into(), t.command.clone().into(), Pick::Task(t))).collect();
                if all.is_empty() {
                    return self.say(t("Dự án này chưa khai báo lệnh nào"), false, cx);
                }
                self.pick(Mode::Pick, t("Chọn lệnh để chạy"), all, window, cx);
            }
            Cmd::ScanCves => {
                self.page(Page::Security, window, cx);
                self.scan(cx);
            }
            Cmd::UpdateCves => self.update_cves(false, window, cx),
            Cmd::AskClaudeCves => self.ask_cves(None, cx),
            Cmd::ScanCode => self.scan_code(codescan::Kind::Owasp, window, cx),
            Cmd::ScanSecrets => self.scan_code(codescan::Kind::Secrets, window, cx),
            Cmd::ScanMalware => self.scan_malware(malware::Scope::Project, window, cx),
            Cmd::ScanPull => {
                let Some(p) = self.cur().filter(|p| p.git.is_some()) else { return self.say(t("Thư mục này chưa phải kho git."), true, cx) };
                let all = git::refs(&p.repo_root()).unwrap_or_default().into_iter().filter(|r| r.kind != git::RefKind::Tag)
                    .map(|r| (r.name.clone().into(), if r.kind == git::RefKind::Remote { "remote" } else { "" }.into(), Pick::Branch(r.name, r.kind))).collect();
                self.pick(Mode::ScanPull, t("Số pull request, địa chỉ của nó, hoặc tên nhánh"), all, window, cx);
            }
            Cmd::NewChat => self.add_chat(None, window, cx),
            Cmd::History => self.act(crate::chat::Act::History, window, cx),
            Cmd::ClaudeMode => self.act(crate::chat::Act::Mode, window, cx),
            Cmd::OpenInDesktop => self.open_in_desktop(window, cx),
            Cmd::Extensions => self.page(Page::Extensions, window, cx),
            Cmd::Mcp => self.page(Page::Mcp, window, cx),
            Cmd::InstallExt => self.install_file(window, cx),
            Cmd::AddMarket => self.pick(Mode::Market, "https://…", vec![], window, cx),
            Cmd::Language => {
                let mut all: Vec<_> = vec![(t("Theo ngôn ngữ của máy").into(), "".into(), Pick::Language(String::new()))];
                all.extend(self.languages().into_iter().map(|(c, n)| (n.into(), c.clone().into(), Pick::Language(c))));
                self.pick(Mode::Pick, t("Ngôn ngữ giao diện"), all, window, cx);
            }
            Cmd::Theme => {
                let all = self.themes().into_iter().map(|n| (n.clone().into(), "".into(), Pick::Theme(n))).collect();
                self.pick(Mode::Pick, t("Bộ màu"), all, window, cx);
            }
            Cmd::StopClaude => {
                if let Some(a) = self.cur_mut().and_then(|p| p.chat.agent.as_mut()) {
                    let _ = a.interrupt();
                }
            }
            Cmd::Account => {
                let mut all: Vec<_> = self.profiles.iter().map(|p| (p.name.clone().into(), p.config_dir.display().to_string().into(), Pick::Account(Some(p.clone())))).collect();
                all.push((t("Không dùng Claude").into(), "".into(), Pick::Account(None)));
                for (name, c) in [(t("Đăng nhập tài khoản mới…"), Cmd::NewAccount), (t("Kết nối thư mục có sẵn…"), Cmd::AccountFolder), (t("Tìm trên máy này…"), Cmd::FindAccounts)] {
                    all.push((name.into(), "".into(), Pick::Command(c)));
                }
                self.pick(Mode::Pick, t("Tài khoản Claude cho dự án này"), all, window, cx);
            }
            Cmd::NewAccount => self.pick(Mode::NewAccount, t("Đặt tên cho tài khoản, vd. congty"), vec![], window, cx),
            Cmd::AccountFolder => self.choose_account_dir(window, cx),
            Cmd::FindAccounts => self.find_accounts(window, cx),
            Cmd::OpenInClaude => {
                let Some(p) = self.cur() else { return };
                let (Some(s), Some(a)) = (p.chat.session.clone(), p.profile.clone()) else { return self.say(t("Chưa có phiên Claude nào"), true, cx) };
                let c = self.claude_line(&a, &format!("--resume {}", tasks::quote(&s)));
                self.terminal(Some(&c), "claude", window, cx);
            }
            Cmd::Github => { if let Some(id) = self.cur().map(|p| p.id) { self.pick_github(id, window, cx) } }
            Cmd::GithubLogin => self.github_login(window, cx),
            Cmd::Branch => {
                let refs = self.cur().and_then(|p| git::refs(&p.repo_root()).ok()).unwrap_or_default();
                let mut all: Vec<_> = refs.into_iter().filter(|r| r.kind != git::RefKind::Tag && !r.head)
                    .map(|r| (r.name.clone().into(), if r.kind == git::RefKind::Remote { "remote" } else { "" }.into(), Pick::Branch(r.name, r.kind))).collect();
                all.push((t("Tạo nhánh mới…").into(), "".into(), Pick::Command(Cmd::NewBranch)));
                self.pick(Mode::Pick, t("Chuyển sang nhánh"), all, window, cx);
            }
            Cmd::NewBranch => self.new_branch(None, window, cx),
            Cmd::Graph => self.page(Page::Graph, window, cx),
            Cmd::Update => self.check_update(false, window, cx),
            Cmd::About => (self.about, self.about_copied) = (true, false),
            Cmd::Licenses => {
                self.about = false;
                self.page(Page::Report(t("Phần mềm đi kèm").into(), include_str!("../../../third-party/NOTICE.md").into()), window, cx);
            }
            Cmd::AgentGraph => self.page(Page::Agents, window, cx),
            Cmd::SleepProject => {
                if !self.projects.is_empty() {
                    self.sleep(self.active, cx);
                }
            }
            Cmd::RemoveProject => {
                if !self.projects.is_empty() {
                    self.close_project(self.projects[self.active].id, window, cx);
                }
            }
            Cmd::RefreshTree => {
                if let Some(p) = self.cur_mut() {
                    p.index = None;
                    p.list();
                }
            }
            Cmd::StartDebug => match self.cur().and_then(|p| p.debug.as_ref()) {
                Some(d) if d.thread.is_some() => self.step("continue", cx),
                Some(_) => {}
                None => {
                    let all = self.debug_targets();
                    if all.is_empty() {
                        return self.say(t("Chưa thấy chương trình để debug. Hãy build trước, hoặc mở một file Python."), true, cx);
                    }
                    self.pick(Mode::Pick, t("Chọn chương trình để debug"), all, window, cx);
                }
            },
            Cmd::StopDebug => {
                if !self.projects.is_empty() {
                    self.stop_debug(self.active, cx);
                }
            }
            Cmd::StepOver => self.step("next", cx),
            Cmd::StepIn => self.step("stepIn", cx),
            Cmd::StepOut => self.step("stepOut", cx),
            Cmd::Breakpoint => self.toggle_breakpoint(cx),
            Cmd::Dismiss if self.models_menu.is_some() => self.models_menu = None,
            Cmd::Dismiss if self.past.is_some() => self.close_past(window, cx),
            Cmd::Dismiss if self.menu.is_some() => self.menu = None,
            Cmd::Dismiss if self.about => self.about = false,
            Cmd::Dismiss => self.dismiss(window, cx),
        }
        cx.notify();
    }

    fn quick_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return self.run(Cmd::OpenFolder, window, cx) };
        let (root, id) = (p.root.clone(), p.id);
        let fill = |root: &Path, v: &[String]| v.iter().map(|f| (f.clone().into(), "".into(), Pick::File(root.join(f)))).collect();
        if let Some(v) = p.index.clone() {
            let all = fill(&root, &v);
            return self.pick(Mode::Files, t("Tên file"), all, window, cx);
        }
        self.pick(Mode::Files, t("Đang đọc danh sách file"), vec![], window, cx);
        let r2 = root.clone();
        let job = cx.background_executor().spawn(async move {
            files::walk(&r2, 100_000).into_iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let v = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let all = fill(&root, &v);
                if let Some(p) = this.by_id(id) {
                    p.index = Some(Rc::new(v));
                }
                if let Some(p) = this.palette.as_mut().filter(|p| p.mode == Mode::Files) {
                    p.all = all;
                    this.palette_input.update(cx, |i, cx| i.set_placeholder(t("Tên file"), window, cx));
                    this.filter(cx);
                }
            });
        })
        .detach();
    }

    fn trash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(path) = self.cur().and_then(Project::file).map(|f| f.path.clone()) { self.trash_path(path, window, cx) }
    }

    pub fn trash_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let id = p.id;
        let unsaved = p.tabs.iter().any(|t| matches!(t, Tab::File(f) if f.dirty && f.path.starts_with(&path)));
        let detail = unsaved.then(|| t("Có thay đổi chưa lưu trong đó, và phần chưa lưu sẽ mất."));
        let r = window.prompt(PromptLevel::Warning, &tr!("Chuyển {} vào Thùng rác?", p.rel(&path).display()), detail, &[t("Huỷ"), t("Chuyển")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if r.await != Ok(1) {
                return;
            }
            let gone = path.clone();
            let ok = cx.background_executor().spawn(async move { to_trash(&gone) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !ok {
                    return this.say(t("Không chuyển được vào Thùng rác"), true, cx);
                }
                let Some(ix) = this.projects.iter().position(|p| p.id == id) else { return };
                for i in (0..this.projects[ix].tabs.len()).rev() {
                    if this.projects[ix].tabs[i].path().is_some_and(|x| x.starts_with(&path)) { this.drop_tab(ix, i, window, cx) }
                }
                let p = &mut this.projects[ix];
                p.index = None;
                p.list();
                cx.notify();
            });
        })
        .detach();
    }
}

fn to_trash(path: &Path) -> bool {
    // Finder giữ được chỗ cũ để người dùng khôi phục. Đường dẫn đi qua tham số để chữ có dấu không bị đổi.
    #[cfg(target_os = "macos")]
    return std::process::Command::new("osascript")
        .args(["-e", "on run a", "-e", "tell application \"Finder\" to delete (POSIX file (item 1 of a) as alias)", "-e", "end run"])
        .arg(path).output().is_ok_and(|o| o.status.success());
    #[cfg(not(target_os = "macos"))]
    trash::delete(path).is_ok()
}

/// `cmd-shift-p` thành `⇧⌘P`.
pub fn pretty(keys: &str) -> String {
    if keys.is_empty() {
        return String::new();
    }
    let parts: Vec<_> = keys.split('-').collect();
    let (key, mods) = parts.split_last().unwrap();
    if !cfg!(target_os = "macos") {
        let name = |m: &str| match m { "ctrl" | "cmd" => "Ctrl+", "alt" => "Alt+", _ => "Shift+" };
        let mut all: Vec<_> = mods.iter().map(|m| name(m)).collect();
        all.sort_by_key(|m| ["Ctrl+", "Alt+", "Shift+"].iter().position(|x| x == m));
        return all.concat() + &if *key == "tab" { "Tab".into() } else { key.to_uppercase() };
    }
    let mut out: String = ["ctrl", "alt", "shift", "cmd"].iter().zip(['⌃', '⌥', '⇧', '⌘']).filter(|(m, _)| mods.contains(m)).map(|x| x.1).collect();
    out += &if *key == "tab" { "⇥".into() } else { key.to_uppercase() };
    out
}

#[cfg(test)]
mod tests {
    use super::shift;
    use std::collections::BTreeSet;

    #[test]
    fn breakpoints_follow_text() {
        let s = |v: &[u32]| v.iter().copied().collect::<BTreeSet<u32>>();
        // Enter ở đầu dòng 11: chữ của dòng 11 xuống dòng 12.
        assert_eq!(shift(&s(&[4, 11, 13]), 11, 16, 17, true), s(&[4, 12, 14]));
        // Enter ở cuối dòng 11: điểm dừng ở dòng 11 đứng yên.
        assert_eq!(shift(&s(&[4, 11, 13]), 11, 16, 17, false), s(&[4, 11, 14]));
        // Xoá 3 dòng, con trỏ về dòng 5: các điểm nằm trong đoạn xoá dồn về đó.
        assert_eq!(shift(&s(&[2, 6, 7, 12]), 4, 16, 13, false), s(&[2, 5, 9]));
    }
}
