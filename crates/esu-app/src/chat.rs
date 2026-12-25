//! Khung Claude Code: gửi, trả lời yêu cầu, đổi model, lịch sử, quay lại.
use crate::app::*;
use crate::i18n::{t, tr};
use crate::project::*;
use esu_core::agent::{self, Event};
use esu_core::sessions::{self, Line, Session};
use esu_core::touch::Touch;
use esu_core::{mcp, search};
use gpui_kit::component::input::{InputEvent, InputState, RopeExt as _};
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Chế độ quyền: mã của Claude Code, tên, giải thích. Cố ý không có chế độ bỏ qua mọi câu hỏi.
pub const MODES: [(&str, &str, &str); 4] = [
    ("default", "Hỏi trước khi sửa", "Claude hỏi trước mỗi lần sửa file hay chạy lệnh"),
    ("acceptEdits", "Tự sửa file", "Tự sửa file trong dự án, vẫn hỏi khi chạy lệnh"),
    ("plan", "Lập kế hoạch", "Chỉ đọc và đề xuất, chưa sửa gì"),
    ("auto", "Tự động", "Claude Code tự xét từng việc, chỉ hỏi khi thấy rủi ro"),
];

/// Một dòng trong menu `/` hoặc danh sách `@`.
#[derive(Clone)]
pub enum Entry {
    Group(&'static str),
    Act(Act, SharedString, SharedString),
    Slash(String, String),
    File(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Attach, Mention, Rewind, Fork, History, Bookmark, CopySession, SaveSession, NewTab, Clear, Model, Effort, Mode, Mcp, Agents, Memory, Shared, Extensions, Account, Terminal, Desktop,
}

/// Menu đang mở phía trên ô nhập.
pub struct Menu {
    /// Chữ đã gõ sau `/` hoặc `@`; vị trí bắt đầu của nó trong ô nhập.
    pub at: Option<usize>,
    pub entries: Vec<Entry>,
    pub index: usize,
    pub scroll: UniformListScrollHandle,
}

fn own(text: &str) -> Option<Act> {
    Some(match text {
        "/mcp" => Act::Mcp,
        "/model" => Act::Model,
        "/clear" | "/new" => Act::Clear,
        "/resume" => Act::History,
        "/rewind" => Act::Rewind,
        "/agents" => Act::Agents,
        "/memory" => Act::Memory,
        "/export" => Act::SaveSession,
        "/permissions" => Act::Mode,
        _ => return None,
    })
}

/// `/fork [việc]` và `/branch [tên]`: Claude Code chỉ có ở bản dòng lệnh, ở đây IDE làm bằng tab.
fn split(text: &str) -> Option<(bool, &str)> {
    let (cmd, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    Some((match cmd { "/fork" => true, "/branch" => false, _ => return None }, rest.trim()))
}

/// Cụm `@…` hoặc `/…` ngay trước con trỏ.
fn token(text: &str, cursor: usize) -> Option<(char, usize, &str)> {
    let head = text.get(..cursor)?;
    let from = head.rfind(char::is_whitespace).map_or(0, |i| i + head[i..].chars().next().unwrap().len_utf8());
    let w = &head[from..];
    let kind = w.chars().next()?;
    ((kind == '/' && from == 0 && !w[1..].contains('/')) || kind == '@').then(|| (kind, from, &w[1..]))
}

fn questions(input: &Value, window: &mut Window, cx: &mut Context<Esu>) -> Vec<Question> {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    input["questions"].as_array().into_iter().flatten().map(|q| Question {
        text: s(&q["question"]),
        header: s(&q["header"]),
        options: q["options"].as_array().into_iter().flatten().map(|o| (s(&o["label"]), s(&o["description"]))).collect(),
        multi: q["multiSelect"] == true,
        chosen: BTreeSet::new(),
        other: cx.new(|cx| InputState::new(window, cx).placeholder(t("Câu trả lời khác"))),
    }).collect()
}

pub struct Model {
    pub value: String,
    /// Tên đầy đủ của model đứng sau `value`.
    pub full: String,
    pub name: String,
    pub about: String,
    /// Bản cũ, nằm trong "Thêm model".
    pub old: bool,
}

/// Bảng lịch sử phiên, thả xuống từ nút đồng hồ.
pub struct Past {
    pub input: Entity<InputState>,
    pub cloud: bool,
    /// `None` là đang đọc. Phiên đã đánh dấu đứng trước.
    pub all: Option<Vec<Session>>,
    /// Phiên đang bận ở bất kỳ cửa sổ nào; `true` là chờ người dùng.
    pub live: HashMap<String, bool>,
    pub pick: usize,
    pub scroll: ScrollHandle,
    _events: Subscription,
}

impl Past {
    /// Các phiên khớp chữ đang tìm.
    pub fn found(&self, cx: &App) -> Vec<Session> {
        let q = self.input.read(cx).value().trim().to_lowercase();
        self.all.iter().flatten().filter(|s| s.title.to_lowercase().contains(&q)).cloned().collect()
    }
}

pub struct ModelMenu {
    pub more: bool,
    /// Dòng đang sáng.
    pub pick: String,
    pub scroll: ScrollHandle,
}

/// Tên mức suy nghĩ như Claude Code hiện.
pub fn effort_name(e: &str) -> String {
    if e == "xhigh" { return "Extra high".into() }
    let mut c = e.chars();
    c.next().map(|x| x.to_uppercase().chain(c).collect()).unwrap_or_default()
}

impl Esu {
    fn chat_mut(&mut self) -> Option<&mut Chat> {
        self.cur_mut().map(|p| &mut p.chat)
    }

    /// Bật Claude Code cho dự án này nếu chưa chạy. Bật không tốn hạn mức.
    pub fn wake_agent(&mut self, cx: &mut Context<Self>) -> bool {
        let (tx, binary, run) = (self.tx.clone(), self.claude.clone(), self.id());
        let state = self.store.dir().to_path_buf();
        let Some(p) = self.projects.get_mut(self.active) else { return false };
        if p.chat.agent.is_some() {
            return true;
        }
        let Some(profile) = p.profile.clone() else {
            self.say(t("Hãy chọn tài khoản Claude cho dự án này trước"), true, cx);
            return false;
        };
        let Some(binary) = binary else {
            self.say(t("Chưa cài Claude Code. Xem hướng dẫn ở code.claude.com"), true, cx);
            return false;
        };
        let set = &p.saved.claude;
        let env = esu_core::github::env(&p.root, &state);
        // Cho Claude thấy file đang mở và lỗi trong IDE, như trong VS Code.
        let ide = std::env::current_exe().ok().map(|e| json!({"mcpServers":{"esu-ide":{"command":e,"args":["mcp","--project",p.root]}}}).to_string());
        let mut extra = vec![];
        if let Some(c) = &ide {
            extra.extend(["--mcp-config", c, "--allowedTools", "mcp__esu-ide__ide_state,mcp__esu-ide__open_in_ide,mcp__esu-ide__security_scan,mcp__esu-ide__simulator_open,mcp__esu-ide__simulator_app,mcp__esu-ide__simulator_screen,mcp__esu-ide__simulator_act,mcp__esu-ide__simulator_log,mcp__esu-ide__simulator_report"]);
        }
        let o = agent::Options {
            binary: &binary, root: &p.root, profile: &profile, resume: p.chat.session.as_deref().or(p.chat.fork.as_ref().map(|f| f.session.as_str())), model: set.model.as_deref(), effort: set.effort.as_deref(),
            mode: set.mode.as_deref().filter(|m| *m != "default"), rewind_to: p.chat.rewind_to.as_deref(), fork: p.chat.session.is_none(), extra: &extra, env,
        };
        match agent::Agent::start(o, bridge(tx, p.id, move |e| Msg::Agent(run, e))) {
            Ok(mut a) => {
                for (id, r) in [("init", "initialize"), ("settings", "get_settings")] {
                    let _ = a.control(id, json!({"subtype": r}));
                }
                (p.chat.agent, p.chat.run) = (Some(a), run);
                true
            }
            Err(e) => {
                self.say(format!("{e:#}"), true, cx);
                false
            }
        }
    }

    pub fn control(&mut self, id: &str, request: Value, cx: &mut Context<Self>) {
        if self.wake_agent(cx) && self.chat_mut().and_then(|c| c.agent.as_mut()).is_some_and(|a| a.control(id, request).is_err()) {
            self.chat_mut().unwrap().agent = None;
            self.say(t("Claude Code đã đóng"), true, cx);
        }
    }

    pub fn send_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.chat_input.read(cx).value().trim().to_string();
        let Some(c) = self.chat_mut() else { return };
        if text.is_empty() && c.attached.is_empty() {
            return;
        }
        // Những lệnh mà bản dòng lệnh mở bảng chọn: ở đây mở bảng chọn của IDE.
        if let Some(a) = own(&text) {
            self.menu = None;
            self.chat_input.update(cx, |i, cx| i.set_value("", window, cx));
            return self.act(a, window, cx);
        }
        if let Some((stay, rest)) = split(&text) {
            let rest = rest.to_string();
            return self.fork(stay, &rest, window, cx);
        }
        let files = std::mem::take(&mut c.attached);
        let said = text.clone();
        if c.busy {
            c.queue.push((text, files));
        } else if !self.send(text, files.clone(), true, cx) {
            self.chat_mut().unwrap().attached = files;
            return;
        }
        if !said.is_empty() && !said.starts_with('/') { self.remember(esu_core::recall::Kind::Sent, said, cx) }
        self.menu = None;
        self.chat_input.update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    /// Gửi một câu cho Claude bằng đúng tài khoản của dự án.
    pub fn ask(&mut self, text: String, cx: &mut Context<Self>) -> bool {
        self.chat_open = true;
        if self.cur().is_some_and(|p| p.chat.busy) {
            self.chat_mut().unwrap().queue.push((text, vec![]));
            cx.notify();
            return true;
        }
        self.send(text, vec![], false, cx)
    }

    /// File đang mở và đoạn đang chọn, nếu người dùng không tắt chip đó.
    pub fn attached_file(&self, cx: &App) -> Option<(PathBuf, Option<(u32, u32, String)>)> {
        let p = self.cur()?;
        let f = p.file().filter(|f| self.include_file && !mcp::secret(p.rel(&f.path)))?;
        let e = f.editor.read(cx);
        let r = e.selected_range();
        let sel = (!r.is_empty()).then(|| {
            let line = |o: usize| e.text().offset_to_position(o.min(e.text().len())).line + 1;
            (line(r.start), line(r.end), e.selected_value().chars().take(20_000).collect())
        });
        Some((p.rel(&f.path).to_path_buf(), sel))
    }

    fn send(&mut self, text: String, files: Vec<Attached>, context: bool, cx: &mut Context<Self>) -> bool {
        self.chat_open = true;
        self.load_history(cx);
        let mut blocks: Vec<Value> = files.iter().map(|f| f.block.clone()).collect();
        // Lệnh `/…` phải đứng một mình mới được Claude Code nhận ra.
        if let Some((path, sel)) = self.attached_file(cx).filter(|_| context && !text.starts_with('/')) {
            let path = path.display();
            blocks.push(json!({"type":"text","text": match sel {
                Some((a, b, s)) => format!("<ide_selection>The user selected lines {a} to {b} of {path} in the IDE:\n{s}\n</ide_selection>"),
                None => format!("<ide_opened_file>The user has {path} open in the IDE. This may or may not be related to the request.</ide_opened_file>"),
            }}));
        }
        let content = if blocks.is_empty() { json!(text) } else {
            if !text.is_empty() {
                blocks.push(json!({"type":"text","text":text}));
            }
            json!(blocks)
        };
        if !self.wake_agent(cx) {
            return false;
        }
        let c = self.chat_mut().unwrap();
        if let Err(e) = c.agent.as_mut().unwrap().send_blocks(content) {
            c.agent = None;
            self.say(tr!("Claude Code đã đóng: {e}"), true, cx);
            return false;
        }
        if let Some(f) = c.fork.as_mut().filter(|f| f.name.is_none() && !text.is_empty() && !text.starts_with('/')) {
            c.title = sessions::short(&text);
            f.name = Some(c.title.clone());
        }
        if c.title.is_empty() && c.session.is_none() && !text.starts_with('/') {
            c.title = sessions::short(&text);
            // Claude Code đặt tên bằng model nhỏ rồi ghi vào phiên, như trong VS Code.
            let about: String = text.chars().take(2000).collect();
            let _ = c.agent.as_mut().unwrap().control("title", json!({"subtype":"generate_session_title","description":about,"persist":true}));
        }
        let before = c.last_reply.clone();
        c.items.push(Item::User { text, files: files.into_iter().map(|f| f.name).collect(), uuid: None, before });
        c.viewing = None;
        if !c.subs.iter().any(|s| s.running()) { c.subs_open = None }
        self.start_turn(cx);
        let c = self.chat_mut().unwrap();
        c.rewind_to = None;
        c.scroll.scroll_to_bottom();
        cx.notify();
        true
    }

    /// Đánh dấu tab đang hiện là bận và chạy đồng hồ: vẽ lại mỗi giây tới khi Claude và mọi agent xong.
    fn start_turn(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        let (id, since) = (p.id, Some(Instant::now()));
        (p.chat.busy, p.chat.since) = (true, since);
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let on = this.update(cx, |this, cx| {
                let on = this.projects.iter().any(|p| p.id == id && p.chats().any(|c| c.working() && c.since == since));
                if on && this.cur().is_some_and(|p| p.id == id && (this.chat_open || matches!(p.tabs.get(p.main_ix()), Some(Tab::Page(Page::Agents))))) { cx.notify() }
                on
            });
            if !on.unwrap_or(false) { return }
        })
        .detach();
    }

    pub fn unqueue(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.chat_mut().filter(|c| i < c.queue.len()) else { return };
        let (text, files) = c.queue.remove(i);
        c.attached.extend(files);
        // Trả chữ về ô nhập, không để mất câu đã gõ.
        let old = self.chat_input.read(cx).value();
        self.chat_input.update(cx, |i, cx| i.set_value(if old.is_empty() { text } else { format!("{old}\n{text}") }, window, cx));
        cx.notify();
    }

    // ---- Trả lời yêu cầu của Claude ----

    /// `always`: lưu quy tắc cho phép mà Claude Code đề nghị.
    pub fn answer(&mut self, item: usize, allow: bool, always: bool, cx: &mut Context<Self>) {
        let Some(Chat { items, agent: Some(agent), .. }) = self.chat_mut() else { return };
        if let Some(Item::Permission { id, input, always: rules, answer: a @ None, .. }) = items.get_mut(item)
            && agent.answer(id, input.clone(), allow, Some(&*rules).filter(|_| always)).is_ok()
        {
            *a = Some(allow);
        }
        cx.notify();
    }

    pub fn answer_plan(&mut self, item: usize, allow: bool, edits: bool, cx: &mut Context<Self>) {
        let Some(Chat { items, agent: Some(agent), .. }) = self.chat_mut() else { return };
        let mode = json!([{"type":"setMode","mode": if edits { "acceptEdits" } else { "default" },"destination":"session"}]);
        if let Some(Item::Plan { id, input, answer: a @ None, .. }) = items.get_mut(item)
            && agent.answer(id, input.clone(), allow, allow.then_some(&mode)).is_ok()
        {
            *a = Some(allow);
        }
        cx.notify();
    }

    pub fn choose(&mut self, item: usize, q: usize, option: usize, cx: &mut Context<Self>) {
        if let Some(Item::Question { questions, answer: None, .. }) = self.chat_mut().and_then(|c| c.items.get_mut(item))
            && let Some(q) = questions.get_mut(q)
        {
            if !q.chosen.remove(&option) {
                if !q.multi {
                    q.chosen.clear();
                }
                q.chosen.insert(option);
            }
        }
        cx.notify();
    }

    pub fn answer_question(&mut self, item: usize, allow: bool, cx: &mut Context<Self>) {
        let Some(Item::Question { id, input, questions, answer: None }) = self.cur().and_then(|p| p.chat.items.get(item)) else { return };
        let mut answers = serde_json::Map::new();
        for q in questions {
            let mut v: Vec<String> = q.chosen.iter().filter_map(|i| Some(q.options.get(*i)?.0.clone())).collect();
            let other = q.other.read(cx).value().trim().to_string();
            if !other.is_empty() {
                if q.multi { v.push(other) } else { v = vec![other] }
            }
            if allow && v.is_empty() {
                return self.say(tr!("Chưa trả lời: {}", q.text), true, cx);
            }
            answers.insert(q.text.clone(), if q.multi { json!(v) } else { json!(v.first()) });
        }
        let (id, mut input) = (id.clone(), input.clone());
        input["answers"] = answers.into();
        let Some(Chat { items, agent: Some(agent), .. }) = self.chat_mut() else { return };
        if agent.answer(&id, input, allow, None).is_ok()
            && let Some(Item::Question { answer, .. }) = items.get_mut(item)
        {
            *answer = Some(allow);
        }
        cx.notify();
    }

    // ---- Phiên ----

    pub fn set_profile(&mut self, profile: Option<esu_core::account::Profile>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        if p.profile != profile {
            let old = std::mem::replace(&mut p.profile, profile.clone());
            // Phiên thuộc về tài khoản cũ, không mang sang tài khoản khác.
            let gone: Vec<_> = p.drop_others().into_iter().filter_map(|c| c.agent).collect();
            cx.background_executor().spawn(async move { drop(gone) }).detach();
            self.new_chat(None, cx);
            if let (Some(a), Some(b)) = (old, profile) { self.offer_memory(a, b, window, cx) }
        }
        self.persist(cx);
        cx.notify();
    }

    /// Bỏ phiên đang hiện, chuyển sang `session` hoặc phiên trống. Lịch sử vẫn ở Claude Code.
    pub fn new_chat(&mut self, session: Option<String>, cx: &mut Context<Self>) {
        let Some(c) = self.chat_mut() else { return };
        // Tài khoản và lựa chọn vẫn thế, nên tên model và mức suy nghĩ không cần hỏi lại.
        let (info, model, effort) = (c.info.take(), std::mem::take(&mut c.model), std::mem::take(&mut c.effort));
        let old = std::mem::replace(c, Chat { session, info, model, effort, ..Default::default() });
        cx.background_executor().spawn(async move { drop(old.agent) }).detach();
        (self.chat_open, self.menu) = (true, None);
        self.load_history(cx);
        self.name_chats(self.active, cx);
        self.persist(cx);
        cx.notify();
    }

    // ---- Tab ----

    /// Cất chữ đang gõ vào tab đang hiện, trước khi chuyển đi chỗ khác.
    pub fn stash(&mut self, cx: &mut Context<Self>) {
        let text = self.chat_input.read(cx).value().to_string();
        if let Some(c) = self.chat_mut() {
            (c.draft, c.last) = (text, Some(Instant::now()));
        }
    }

    pub fn unstash(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.chat_mut().map(|c| std::mem::take(&mut c.draft)).unwrap_or_default();
        self.chat_input.update(cx, |i, cx| i.set_value(text, window, cx));
    }

    pub fn show_chat(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.stash(cx);
        if let Some(p) = self.cur_mut() { p.show_chat(i) }
        self.unstash(window, cx);
        (self.chat_open, self.menu, self.models_menu, self.past) = (true, None, None, None);
        self.chat_tabs.scroll_to_item(i);
        self.load_history(cx);
        self.persist(cx);
        self.chat_input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    /// Mở `session` hoặc một phiên trống trong tab riêng. Phiên đang làm việc vẫn chạy tiếp.
    pub fn add_chat(&mut self, session: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        // Một phiên chỉ mở ở một tab: hai tiến trình không được cùng ghi một file.
        let open = p.chats().position(|c| if session.is_some() { c.session == session } else { c.blank() });
        let at = open.or_else(|| p.chats().position(Chat::blank)).unwrap_or_else(|| {
            let (info, model, effort) = (p.chat.info.clone(), p.chat.model.clone(), p.chat.effort.clone());
            p.others.push(Chat { info, model, effort, ..Default::default() });
            p.others.len()
        });
        self.show_chat(at, window, cx);
        if open.is_none() && session.is_some() {
            self.open_chat(session, window, cx);
        }
    }

    /// Chép hội thoại đang hiện sang tab mới; phiên gốc còn nguyên và vẫn chạy tiếp nếu đang bận.
    /// `/fork <việc>` giao việc cho bản chép rồi ở lại đây; còn lại thì chuyển sang bản chép, `rest` là tên của nó.
    fn fork(&mut self, stay: bool, rest: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let (c, back) = (&p.chat, p.slot);
        let Some(session) = c.session.clone().or_else(|| c.fork.as_ref().map(|f| f.session.clone())) else {
            return self.say(t("Phiên này chưa có nội dung để chép"), false, cx);
        };
        let stay = stay && !rest.is_empty();
        let name = (!stay && !rest.is_empty()).then(|| sessions::short(rest));
        let title = name.clone().unwrap_or_else(|| tr!("Bản chép của {}", crate::chat_view::name_of_chat(c)));
        let copy = Chat { title, rewind_to: c.rewind_to.clone(), info: c.info.clone(), model: c.model.clone(), effort: c.effort.clone(), fork: Some(Fork { session, name }), ..Default::default() };
        self.chat_input.update(cx, |i, cx| i.set_value("", window, cx));
        let files = self.chat_mut().map(|c| std::mem::take(&mut c.attached)).unwrap_or_default();
        let Some(p) = self.cur_mut() else { return };
        p.others.push(copy);
        let at = p.others.len();
        p.show_chat(at);
        // Claude Code đọc hội thoại lúc khởi động, nên bật ngay: phiên gốc đi tiếp cũng không lẫn sang.
        let ok = self.wake_agent(cx) && {
            self.load_history(cx);
            if stay { self.send(rest.into(), files.clone(), false, cx) } else { true }
        };
        let Some(p) = self.cur_mut() else { return };
        p.show_chat(back);
        if !ok {
            p.others.pop();
            p.chat.attached = files;
            self.chat_input.update(cx, |i, cx| i.set_value(format!("/fork {rest}"), window, cx));
            return;
        }
        (self.menu, self.models_menu, self.past) = (None, None, None);
        if stay {
            self.say(t("Bản chép đang làm việc ở tab bên cạnh"), false, cx);
        } else {
            self.show_chat(at, window, cx);
            if let Some(c) = self.chat_mut() { c.attached = files }
        }
        cx.notify();
    }

    pub fn close_chat(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let Some(c) = p.chats().nth(i) else { return };
        if !c.working() {
            return self.drop_chat(i, window, cx);
        }
        let (id, run) = (p.id, c.run);
        let r = window.prompt(PromptLevel::Warning, t("Claude đang làm việc trong tab này. Dừng và đóng?"), Some(t("Phần đã làm vẫn nằm trong lịch sử phiên.")), &[t("Huỷ"), t("Dừng và đóng")], cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(1) = r.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                // Trong lúc hỏi, thứ tự tab có thể đã đổi.
                let at = this.cur().filter(|p| p.id == id).and_then(|p| p.chats().position(|c| c.run == run));
                if let Some(i) = at { this.drop_chat(i, window, cx) }
            });
        })
        .detach();
    }

    fn drop_chat(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let (slot, n) = (p.slot, p.others.len());
        if n == 0 {
            self.chat_input.update(cx, |i, cx| i.set_value("", window, cx));
            return self.open_chat(None, window, cx);
        }
        if i == slot {
            self.show_chat(if i == n { i - 1 } else { i + 1 }, window, cx);
        }
        let p = self.cur_mut().unwrap();
        let old = p.others.remove(if i > p.slot { i - 1 } else { i });
        if i < p.slot { p.slot -= 1 }
        cx.background_executor().spawn(async move { drop(old.agent) }).detach();
        self.persist(cx);
        cx.notify();
    }

    /// Đọc tên các phiên đang mở mà chưa biết tên.
    pub fn name_chats(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(p) = self.projects.get(ix) else { return };
        let ids: Vec<_> = p.chats().filter(|c| c.title.is_empty()).filter_map(|c| c.session.clone()).collect();
        self.read_titles(ix, ids, cx);
    }

    fn read_titles(&self, ix: usize, ids: Vec<String>, cx: &mut Context<Self>) {
        let p = &self.projects[ix];
        let Some(a) = p.profile.clone().filter(|_| !ids.is_empty()) else { return };
        let root = p.root.clone();
        self.background(p.id, cx, move || ids.into_iter().filter_map(|id| Some((sessions::title(&a, &root, &id)?, id))).collect::<Vec<_>>(), |this, ix, all, _| {
            for (title, id) in all {
                if let Some(c) = this.projects[ix].chats_mut().find(|c| c.session.as_ref() == Some(&id)) { c.title = title }
            }
        });
    }

    /// Lệnh `claude` cho terminal, đúng bản và đúng tài khoản mà IDE đang dùng.
    pub fn claude_line(&self, a: &esu_core::account::Profile, args: &str) -> String {
        let bin = self.claude.as_ref().map_or("claude".into(), |c| c.display().to_string());
        esu_core::os::line(&[("CLAUDE_CONFIG_DIR", &a.config_dir.display().to_string())], &bin, args)
    }

    /// Như `new_chat`, rồi đặt con trỏ vào ô nhập để gõ được ngay.
    pub fn open_chat(&mut self, session: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.new_chat(session, cx);
        self.chat_input.update(cx, |i, cx| i.focus(window, cx));
    }

    /// Hiện lại hội thoại cũ, một lần cho mỗi phiên.
    pub fn load_history(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        // Bản chép chưa có phiên riêng thì đọc phiên gốc, và nhận ra tab bằng lần chạy vì mã phiên sắp đổi.
        let copy = p.chat.fork.as_ref().filter(|_| p.chat.session.is_none()).map(|f| (f.session.clone(), p.chat.run, p.chat.rewind_to.clone()));
        let (Some(id), Some(profile)) = (p.chat.session.clone().or_else(|| Some(copy.as_ref()?.0.clone())), p.profile.clone()) else { return };
        if std::mem::replace(&mut p.chat.loaded, true) || !p.chat.items.is_empty() {
            return;
        }
        let (root, id2, at) = (p.root.clone(), id.clone(), p.id);
        self.background(at, cx, move || (sessions::load(&profile, &root, &id2, 300), sessions::agents(&profile, &root, &id2, 100)), move |this, ix, (mut lines, mut subs), _| {
            let Some(c) = this.projects[ix].chats_mut().find(|c| copy.as_ref().map_or(c.session.as_ref() == Some(&id), |x| c.run == x.1)) else { return };
            if let Some((_, _, cut)) = &copy {
                // Agent của phiên gốc vẫn thuộc về phiên gốc.
                subs.clear();
                if let Some(i) = lines.iter().position(|l| matches!(l, Line::Event(Event::Reply { uuid }) if Some(uuid) == cut.as_ref())) { lines.truncate(i + 1) }
            }
            let new = std::mem::take(&mut c.items);
            let live = std::mem::take(&mut c.subs);
            c.subs = subs.into_iter().filter(|s| !live.iter().any(|l| l.task.id == s.task.id)).map(Into::into).collect();
            c.subs.extend(live);
            for l in lines {
                match l {
                    Line::User { uuid, text } => {
                        let before = c.last_reply.clone();
                        c.items.push(Item::User { text, files: vec![], uuid: Some(uuid), before });
                    }
                    Line::Event(Event::Tool { name, .. }) if name == "AskUserQuestion" => {}
                    Line::Event(Event::Reply { uuid }) => c.last_reply = Some(uuid),
                    Line::Event(e) => add_item(&mut c.items, e),
                }
            }
            let last = c.last_reply.clone();
            c.items.extend(new.into_iter().map(|i| match i {
                Item::User { text, files, uuid, before: None } => Item::User { text, files, uuid, before: last.clone() },
                i => i,
            }));
            c.scroll.scroll_to_bottom();
        });
    }

    /// Mở hoặc đóng bảng lịch sử phiên.
    fn show_past(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.past.is_some() {
            return self.close_past(window, cx);
        }
        let Some((p, a)) = self.cur().and_then(|p| Some((p, p.profile.clone()?))) else { return self.say(t("Hãy chọn tài khoản Claude cho dự án này trước"), true, cx) };
        let (id, root, marks) = (p.id, p.root.clone(), p.saved.bookmarks.clone());
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("Tìm phiên…")));
        let events = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, _, cx| if let (InputEvent::Change, Some(m)) = (e, &mut this.past) {
            m.pick = 0;
            cx.notify();
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        (self.chat_open, self.menu, self.models_menu) = (true, None, None);
        self.past = Some(Past { input, cloud: false, all: None, live: HashMap::new(), pick: 0, scroll: ScrollHandle::new(), _events: events });
        self.background(id, cx, move || {
            let mut all = sessions::list(&a, &root, 200);
            all.sort_by_key(|s| !marks.contains(&s.id));
            (all, sessions::live(&a).into_iter().map(|l| (l.session, l.waiting)).collect())
        }, move |this, ix, (all, live), _| {
            if ix == this.active && let Some(m) = &mut this.past { (m.all, m.live) = (Some(all), live) }
        });
        cx.notify();
    }

    pub fn close_past(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.past = None;
        self.chat_input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    pub fn move_past(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(n) = self.past.as_ref().map(|m| m.found(cx).len()).filter(|n| *n > 0) else { return };
        let m = self.past.as_mut().unwrap();
        m.pick = (m.pick as isize + by).rem_euclid(n as isize) as usize;
        m.scroll.scroll_to_item(m.pick);
        cx.notify();
    }

    pub fn accept_past(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pick = self.past.as_ref().filter(|m| !m.cloud).and_then(|m| m.found(cx).into_iter().nth(m.pick));
        if let Some(s) = pick { self.add_chat(Some(s.id), window, cx) }
    }

    /// Phiên trên cloud do chính Claude Code liệt kê: IDE không đọc mã đăng nhập nên không tự hỏi máy chủ được.
    pub fn teleport(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.past = None;
        let Some(a) = self.cur().and_then(|p| p.profile.clone()) else { return };
        let c = self.claude_line(&a, "--teleport");
        self.terminal(Some(&c), "claude cloud", window, cx);
    }

    pub fn bookmarked(&self) -> bool {
        self.cur().is_some_and(|p| p.chat.session.as_ref().is_some_and(|s| p.saved.bookmarks.contains(s)))
    }

    fn bookmark(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        let Some(s) = p.chat.session.clone() else { return self.say(t("Chưa có phiên Claude nào"), true, cx) };
        let on = !p.saved.bookmarks.contains(&s);
        if on { p.saved.bookmarks.push(s) } else { p.saved.bookmarks.retain(|x| *x != s) }
        self.say(if on { t("Đã đánh dấu phiên này") } else { t("Đã bỏ đánh dấu") }, false, cx);
        self.persist(cx);
    }

    /// Hội thoại đang hiện, dạng Markdown.
    fn transcript(&self) -> String {
        let mut out = String::new();
        for i in self.cur().map_or(&[][..], |p| &p.chat.items) {
            match i {
                Item::User { text, files, .. } => {
                    let f: String = files.iter().map(|f| format!("\n\n[{f}]")).collect();
                    out += &format!("## {}\n\n{text}{f}\n\n", t("Bạn"));
                }
                Item::Text(x) => out += &format!("## Claude\n\n{x}\n\n"),
                Item::Tool { name, detail, .. } => out += &format!("- {name}: `{}`\n\n", detail.lines().next().unwrap_or("").replace('`', "'")),
                Item::Plan { plan, .. } => out += &format!("## {}\n\n{plan}\n\n", t("Kế hoạch")),
                _ => {}
            }
        }
        out
    }

    fn save_transcript(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let (text, dir) = (self.transcript(), p.root.clone());
        if text.is_empty() {
            return self.say(t("Phiên này chưa có nội dung"), false, cx);
        }
        if self.replaced(cx) {
            return;
        }
        let r = cx.prompt_for_new_path(&dir, Some("claude.md"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = r.await else { return };
            let done = std::fs::write(&path, text);
            let _ = this.update(cx, |this, cx| match done {
                Ok(()) => this.say(tr!("Đã lưu {}", path.display()), false, cx),
                Err(e) => this.say(tr!("Không lưu được {}: {e:#}", path.display()), true, cx),
            });
        })
        .detach();
    }

    // ---- Quay lại ----

    /// Hỏi Claude Code sẽ khôi phục những file nào, rồi mới hỏi người dùng.
    pub fn rewind(&mut self, uuid: String, cx: &mut Context<Self>) {
        if self.cur().is_some_and(|p| p.chat.busy) {
            return self.say(t("Hãy dừng Claude trước khi quay lại"), true, cx);
        }
        self.control(&format!("dry:{uuid}"), json!({"subtype":"rewind_files","user_message_id":uuid,"dry_run":true}), cx);
    }

    fn confirm_rewind(&mut self, id: u64, uuid: String, plan: Result<Value, String>, window: &mut Window, cx: &mut Context<Self>) {
        let files: Vec<String> = plan.as_ref().ok().filter(|p| p["canRewind"] != false).and_then(|p| p["filesChanged"].as_array()).into_iter().flatten().filter_map(Value::as_str)
            .map(|f| self.by_id(id).map_or(f.into(), |p| p.rel(Path::new(f)).display().to_string())).collect();
        let detail = if files.is_empty() {
            t("Không có file nào để khôi phục: Claude chưa sửa file sau câu này, hoặc bản cũ không còn. File sửa bằng lệnh terminal không khôi phục được.").to_string()
        } else {
            let more = files.len().saturating_sub(12);
            let list = files.iter().take(12).map(|f| format!("\n• {f}")).collect::<String>();
            tr!("Khôi phục {} file:{list}{}\nFile sửa bằng lệnh terminal không khôi phục được.", files.len(), if more > 0 { format!("\n… +{more}") } else { String::new() })
        };
        let buttons = if files.is_empty() { vec![t("Huỷ"), t("Chỉ hội thoại")] } else { vec![t("Huỷ"), t("Chỉ hội thoại"), t("Chỉ code"), t("Code và hội thoại")] };
        let run = self.by_id(id).map(|p| p.chat.run);
        let r = window.prompt(PromptLevel::Warning, t("Quay lại trước câu này?"), Some(&detail), &buttons, cx);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(a @ 1..) = r.await else { return };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.cur().is_none_or(|p| p.id != id || p.chat.busy || Some(p.chat.run) != run) {
                    return;
                }
                if a >= 2 {
                    let tag = if a == 3 { "both" } else { "code" };
                    this.control(&format!("{tag}:{uuid}"), json!({"subtype":"rewind_files","user_message_id":uuid}), cx);
                } else {
                    this.cut(&uuid, window, cx);
                }
            });
        })
        .detach();
    }

    /// Bỏ câu `uuid` và mọi thứ sau đó khỏi hội thoại; câu ấy trở lại ô nhập.
    fn cut(&mut self, uuid: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(c) = self.chat_mut() else { return };
        let Some(i) = c.items.iter().position(|x| matches!(x, Item::User { uuid: Some(u), .. } if u == uuid)) else { return };
        let Item::User { text, before, .. } = c.items.drain(i..).next().unwrap() else { return };
        let gone = c.agent.take();
        c.queue.clear();
        c.last_reply = before.clone();
        // Phiên cũ còn nguyên trong lịch sử; phần sau đây là một nhánh mới.
        match before {
            Some(b) => c.rewind_to = Some(b),
            None => (c.session, c.fork) = (None, None),
        }
        cx.background_executor().spawn(async move { drop(gone) }).detach();
        self.chat_input.update(cx, |i, cx| {
            i.set_value(text, window, cx);
            i.focus(window, cx);
        });
        cx.notify();
    }

    // ---- Menu và lựa chọn ----

    pub fn typed(&mut self, cx: &mut Context<Self>) {
        let i = self.chat_input.read(cx);
        let (text, cursor) = (i.value(), i.cursor());
        match token(&text, cursor) {
            Some(('/', at, q)) => self.show_menu(Some(at), q, cx),
            Some(('@', at, q)) => {
                let Some(p) = self.cur() else { return };
                let Some(index) = p.index.clone() else { return self.build_index(cx) };
                let mut v: Vec<(i32, &String)> = index.iter().filter_map(|f| Some((search::fuzzy(q, f)?, f))).collect();
                v.sort_by_key(|x| std::cmp::Reverse(x.0));
                let entries: Vec<_> = v.into_iter().take(50).map(|x| Entry::File(x.1.clone())).collect();
                self.menu = (!entries.is_empty()).then(|| Menu { at: Some(at), entries, index: 0, scroll: UniformListScrollHandle::new() });
            }
            _ => self.menu = None,
        }
        self.hint_typed(cx);
        cx.notify();
    }

    fn build_index(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let root = p.root.clone();
        self.background(p.id, cx, move || esu_core::files::walk(&root, 100_000).into_iter().map(|p| p.to_string_lossy().into_owned()).collect::<Vec<_>>(), |this, ix, v, cx| {
            this.projects[ix].index = Some(Rc::new(v));
            this.typed(cx);
        });
    }

    /// Menu đầy đủ của Claude, lọc theo `q`.
    pub fn show_menu(&mut self, at: Option<usize>, q: &str, cx: &mut Context<Self>) {
        // Danh sách lệnh do Claude Code trả về, nên cần nó đang chạy.
        if self.cur().is_some_and(|p| p.chat.info.is_none() && p.profile.is_some()) && self.claude.is_some() {
            self.wake_agent(cx);
        }
        let Some(p) = self.cur() else { return };
        let c = &p.chat;
        let model = self.model_name();
        let mode = t(MODES.iter().find(|m| m.0 == self.mode()).map_or("", |m| m.1));
        let mark = if self.bookmarked() { t("Bỏ đánh dấu phiên này") } else { t("Đánh dấu phiên này") };
        let groups: [(&'static str, Vec<(Act, &'static str, String)>); 5] = [
            (t("Ngữ cảnh"), vec![(Act::Attach, t("Đính kèm file…"), String::new()), (Act::Mention, t("Nhắc tới file trong dự án…"), "@".into())]),
            (t("Phiên"), vec![
                (Act::Rewind, t("Quay lại code và hội thoại…"), String::new()), (Act::Fork, t("Chép hội thoại sang tab mới"), "/branch".into()), (Act::History, t("Lịch sử và phiên đã đánh dấu…"), String::new()), (Act::Bookmark, mark, String::new()),
                (Act::CopySession, t("Sao chép phiên"), String::new()), (Act::SaveSession, t("Lưu phiên thành file…"), String::new()), (Act::NewTab, t("Phiên mới"), String::new()), (Act::Clear, t("Bắt đầu lại trong tab này"), "/clear".into()),
            ]),
            (t("Model"), vec![(Act::Model, t("Đổi model…"), model), (Act::Effort, t("Mức suy nghĩ"), self.effort()), (Act::Mode, t("Chế độ quyền…"), mode.into())]),
            (t("Tuỳ chỉnh"), vec![
                (Act::Mcp, t("MCP server…"), String::new()), (Act::Agents, t("Agent…"), String::new()), (Act::Memory, t("Ghi nhớ của dự án (CLAUDE.md)"), String::new()), (Act::Shared, t("Ngữ cảnh chung cho gợi ý (.esu/context.md)"), String::new()),
                (Act::Extensions, "Extension", String::new()), (Act::Account, t("Đổi tài khoản…"), p.profile.as_ref().map(|a| a.name.clone()).unwrap_or_default()),
            ]),
            (t("Chuyển sang"), vec![(Act::Terminal, t("Tiếp tục trong terminal"), String::new()), (Act::Desktop, t("Tiếp tục trong Claude Desktop"), String::new())]),
        ];
        let hit = |s: &str| q.is_empty() || search::fuzzy(q, s).is_some();
        let mut entries = vec![];
        for (g, v) in groups {
            let v: Vec<_> = v.into_iter().filter(|x| hit(x.1)).collect();
            if !v.is_empty() {
                entries.push(Entry::Group(g));
                entries.extend(v.into_iter().map(|(a, n, d)| Entry::Act(a, n.into(), d.into())));
            }
        }
        let mut slash: Vec<_> = c.info.iter().flat_map(|i| i["commands"].as_array()).flatten().filter_map(|x| {
            let n = x["name"].as_str()?;
            let score = if q.is_empty() { 0 } else { search::fuzzy(q, n)? + if n.starts_with(q) { 1000 } else { 0 } };
            Some((score, Entry::Slash(n.into(), x["description"].as_str().unwrap_or("").lines().next().unwrap_or("").into())))
        }).collect();
        for (n, about) in [("fork", t("Giao việc cho một bản chép của hội thoại, bạn ở lại đây")), ("branch", t("Chép hội thoại rồi chuyển sang bản chép để thử hướng khác"))] {
            let score = if q.is_empty() { Some(0) } else { search::fuzzy(q, n).map(|s| s + if n.starts_with(q) { 1000 } else { 0 }) };
            if let Some(s) = score.filter(|_| !slash.iter().any(|x| matches!(&x.1, Entry::Slash(m, _) if m == n))) { slash.push((s, Entry::Slash(n.into(), about.into()))) }
        }
        slash.sort_by_key(|x| std::cmp::Reverse(x.0));
        // Đã gõ tên thì lệnh của Claude lên trước: đó là thứ người dùng quen gõ sau dấu `/`.
        let mut commands = vec![];
        if !slash.is_empty() {
            commands.push(Entry::Group(t("Lệnh của Claude Code")));
            commands.extend(slash.into_iter().map(|x| x.1));
        }
        if q.is_empty() { entries.extend(commands) } else { entries.splice(0..0, commands); }
        let index = entries.iter().position(|e| !matches!(e, Entry::Group(_))).unwrap_or(0);
        self.menu = (!entries.is_empty()).then(|| Menu { at, entries, index, scroll: UniformListScrollHandle::new() });
        cx.notify();
    }

    pub fn move_menu(&mut self, by: isize, cx: &mut Context<Self>) {
        let Some(m) = &mut self.menu else { return };
        let n = m.entries.len() as isize;
        for _ in 0..n {
            m.index = (m.index as isize + by).rem_euclid(n) as usize;
            if !matches!(m.entries[m.index], Entry::Group(_)) { break }
        }
        m.scroll.scroll_to_item(m.index, ScrollStrategy::Nearest);
        cx.notify();
    }

    pub fn accept_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = self.menu.take() else { return };
        // Bỏ phần `/…` hoặc `@…` đang gõ; các lựa chọn sẽ tự điền lại nếu cần.
        let mut replace = |this: &mut Self, with: &str| {
            this.chat_input.update(cx, |i, cx| {
                let (text, cursor) = (i.value().to_string(), i.cursor());
                let from = m.at.unwrap_or(cursor);
                i.set_value(format!("{}{with}{}", &text[..from], &text[cursor..]), window, cx);
                i.set_selected_range(from + with.len()..from + with.len(), cx);
                i.focus(window, cx);
            });
        };
        match m.entries.get(m.index) {
            Some(Entry::File(f)) => replace(self, &format!("@{f} ")),
            Some(Entry::Slash(n, _)) => replace(self, &format!("/{n} ")),
            Some(Entry::Act(Act::Mention, ..)) => {
                replace(self, "@");
                self.typed(cx);
            }
            Some(Entry::Act(Act::Effort, ..)) => {
                self.next_effort(cx);
                self.menu = Some(m);
                self.refresh_menu();
            }
            Some(Entry::Act(a, ..)) => {
                let a = *a;
                if m.at.is_some() { replace(self, "") }
                self.act(a, window, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn refresh_menu(&mut self) {
        let e = self.effort();
        if let Some(m) = &mut self.menu {
            for x in &mut m.entries {
                if let Entry::Act(Act::Effort, _, d) = x { *d = e.clone().into() }
            }
        }
    }

    pub fn act(&mut self, a: Act, window: &mut Window, cx: &mut Context<Self>) {
        match a {
            Act::Attach => {
                let options = PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some(t("Đính kèm").into()) };
                self.choose_paths(options, window, cx, |this, v, window, cx| this.attach_files(&v, window, cx));
            }
            Act::Mention | Act::Effort => {}
            Act::Rewind => {
                let all: Vec<_> = self.cur().into_iter().flat_map(|p| p.chat.items.iter().rev()).filter_map(|i| match i {
                    Item::User { text, uuid: Some(u), .. } => Some((text.lines().next().unwrap_or("").chars().take(120).collect::<String>().into(), "".into(), Pick::Rewind(u.clone()))),
                    _ => None,
                }).collect();
                if all.is_empty() {
                    return self.say(t("Phiên này chưa có nội dung"), false, cx);
                }
                self.pick(Mode::Pick, t("Quay lại trước câu nào?"), all, window, cx);
            }
            Act::Fork => self.fork(false, "", window, cx),
            Act::History => self.show_past(window, cx),
            Act::Bookmark => self.bookmark(cx),
            Act::CopySession => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.transcript()));
                self.say(t("Đã sao chép phiên"), false, cx);
            }
            Act::SaveSession => self.save_transcript(cx),
            Act::NewTab => self.add_chat(None, window, cx),
            Act::Clear => self.open_chat(None, window, cx),
            Act::Model => {
                // Danh sách do Claude Code trả về; nếu vừa bật thì bảng tự đầy khi có.
                if !self.wake_agent(cx) { return }
                (self.menu, self.chat_open) = (None, true);
                let now = self.chosen_model();
                let old = self.models().iter().any(|m| m.old && m.value == now);
                self.models_menu = Some(ModelMenu { more: old, pick: now, scroll: ScrollHandle::new() });
                self.chat_input.update(cx, |i, cx| i.focus(window, cx));
                cx.notify();
            }
            Act::Mode => {
                let all = MODES.iter().map(|(v, n, d)| (t(n).into(), t(d).into(), Pick::ClaudeMode(v))).collect();
                self.pick(Mode::Pick, t("Chế độ quyền"), all, window, cx);
            }
            Act::Mcp => self.control("mcp", json!({"subtype":"mcp_status"}), cx),
            Act::Agents => {
                if !self.wake_agent(cx) { return }
                let all: Vec<_> = self.cur().and_then(|p| p.chat.info.as_ref()).and_then(|i| i["agents"].as_array()).into_iter().flatten().filter_map(|a| {
                    let n = a["name"].as_str()?;
                    Some((n.to_string().into(), a["description"].as_str().unwrap_or("").lines().next().unwrap_or("").to_string().into(), Pick::Insert(format!("@agent-{n} "))))
                }).collect();
                if all.is_empty() {
                    return self.say(t("Claude Code đang khởi động, hãy thử lại sau giây lát"), false, cx);
                }
                self.pick(Mode::Pick, t("Giao việc cho agent"), all, window, cx);
            }
            Act::Memory => {
                let Some(p) = self.cur() else { return };
                let f = p.root.join("CLAUDE.md");
                if f.exists() { self.open(&f, None, None, window, cx) } else { self.say(t("Dự án chưa có CLAUDE.md. Gõ /init để Claude tạo."), false, cx) }
            }
            Act::Shared => {
                let Some(p) = self.cur() else { return };
                let f = p.root.join(esu_core::recall::SHARED);
                if f.exists() { return self.open(&f, None, None, window, cx) }
                // Để người dùng đọc, sửa rồi tự gửi: file này cả nhóm dùng chung.
                let ask = t("Đọc dự án rồi tạo `.esu/context.md`, dài không quá một trang, để gợi ý prompt cho cả nhóm. Gồm: mục tiêu của dự án, thuật ngữ hay dùng, quy ước phải giữ, và thế nào là làm xong một việc. Chỉ ghi điều thấy được trong dự án, không ghi khoá hay thông tin cá nhân. Xong thì hỏi tôi có muốn thêm dòng `@.esu/context.md` vào CLAUDE.md để ai dùng Claude Code ngoài Esu IDE cũng đọc được không.");
                self.chat_input.update(cx, |i, cx| { i.set_value(ask, window, cx); i.focus(window, cx) });
            }
            Act::Extensions => self.run(Cmd::Extensions, window, cx),
            Act::Account => self.run(Cmd::Account, window, cx),
            Act::Terminal => self.run(Cmd::OpenInClaude, window, cx),
            Act::Desktop => self.run(Cmd::OpenInDesktop, window, cx),
        }
    }

    pub fn attach_files(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        let mut mention = String::new();
        for path in paths {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            // Chỉ đọc nội dung khi là ảnh hoặc PDF; file khác thì Claude tự đọc theo đường dẫn.
            let image = path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["png", "jpg", "jpeg", "gif", "webp", "pdf"].contains(&e.to_lowercase().as_str()));
            if !image {
                let Some(p) = self.cur() else { return };
                mention += &format!("@{} ", p.rel(path).display());
            } else if path.metadata().is_ok_and(|m| m.len() > 24 << 20) {
                self.say(tr!("{name} lớn hơn 24 MB"), true, cx);
            } else if let Some(block) = std::fs::read(path).ok().and_then(|b| agent::attachment(&b, &name)) {
                self.chat_mut().unwrap().attached.push(Attached { name, block });
            } else {
                self.say(tr!("Không đọc được {name}"), true, cx);
            }
        }
        if !mention.is_empty() {
            self.insert_chat(&mention, window, cx);
        }
        cx.notify();
    }

    pub fn insert_chat(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.chat_open = true;
        self.chat_input.update(cx, |i, cx| {
            i.insert(text.to_string(), window, cx);
            i.focus(window, cx);
        });
    }

    /// Dán ảnh hoặc file; trả `false` thì để ô nhập tự dán chữ.
    pub fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(item) = cx.read_from_clipboard() else { return false };
        for e in item.entries() {
            match e {
                ClipboardEntry::Image(i) => {
                    if let (Some(block), Some(c)) = (agent::attachment(&i.bytes, "image"), self.chat_mut()) {
                        c.attached.push(Attached { name: tr!("Ảnh {}", c.attached.len() + 1), block });
                        cx.notify();
                        return true;
                    }
                }
                ClipboardEntry::ExternalPaths(p) => {
                    let v = p.paths().to_vec();
                    self.attach_files(&v, window, cx);
                    return true;
                }
                ClipboardEntry::String(_) => {}
            }
        }
        false
    }

    pub fn models(&self) -> Vec<Model> {
        let s = |v: &Value| v.as_str().unwrap_or("").to_string();
        self.cur().and_then(|p| p.chat.info.as_ref()).and_then(|i| i["models"].as_array()).into_iter().flatten()
            .map(|m| Model { value: s(&m["value"]), full: s(&m["resolvedModel"]), name: s(&m["displayName"]), about: s(&m["description"]), old: m["overflow"] == true }).collect()
    }

    /// Giá trị đang chọn, `default` nếu để Claude Code tự chọn.
    pub fn chosen_model(&self) -> String {
        self.cur().and_then(|p| p.saved.claude.model.clone()).unwrap_or_else(|| "default".into())
    }

    /// Đi lên hoặc xuống trong bảng chọn model.
    pub fn move_model(&mut self, by: isize, cx: &mut Context<Self>) {
        let all = self.models();
        let Some(m) = &mut self.models_menu else { return };
        let all: Vec<_> = all.into_iter().filter(|x| m.more || !x.old).collect();
        if all.is_empty() { return }
        let at = all.iter().position(|x| x.value == m.pick).unwrap_or(0) as isize;
        let at = (at + by).rem_euclid(all.len() as isize) as usize;
        m.pick = all[at].value.clone();
        // Dòng "Thêm model" nằm giữa hai nhóm.
        m.scroll.scroll_to_item(at + usize::from(all[at].old));
        cx.notify();
    }

    pub fn accept_model(&mut self, value: Option<String>, cx: &mut Context<Self>) {
        let Some(m) = self.models_menu.take() else { return };
        let v = value.unwrap_or(m.pick);
        if v != self.chosen_model() && self.models().iter().any(|x| x.value == v) { self.set_model(v, cx) }
        cx.notify();
    }

    pub fn model_name(&self) -> String {
        let Some(p) = self.cur() else { return String::new() };
        match &p.saved.claude.model {
            Some(m) => self.models().into_iter().find(|x| x.value == *m).map_or(m.clone(), |x| x.name),
            None if p.chat.model.is_empty() => t("Model mặc định").into(),
            None => self.models().into_iter().find(|x| x.value != "default" && x.full == p.chat.model).map_or_else(|| p.chat.model.trim_start_matches("claude-").into(), |x| x.name),
        }
    }

    pub fn set_model(&mut self, value: String, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        p.saved.claude.model = (value != "default").then(|| value.clone());
        // Lựa chọn áp cho cả dự án, nên các tab khác đang chạy cũng đổi theo.
        for a in p.others.iter_mut().filter_map(|c| c.agent.as_mut()) {
            let _ = a.control("model", json!({"subtype":"set_model","model":value}));
            let _ = a.control("settings", json!({"subtype":"get_settings"}));
        }
        self.control("model", json!({"subtype":"set_model","model":value}), cx);
        self.control("settings", json!({"subtype":"get_settings"}), cx);
        self.persist(cx);
    }

    pub fn efforts(&self) -> Vec<String> {
        let Some(p) = self.cur() else { return vec![] };
        let want = p.saved.claude.model.as_deref().unwrap_or("default");
        let all = p.chat.info.as_ref().and_then(|i| i["models"].as_array().cloned()).unwrap_or_default();
        all.iter().find(|m| m["value"] == want).and_then(|m| m["supportedEffortLevels"].as_array()).into_iter().flatten().filter_map(|v| Some(v.as_str()?.to_string())).collect()
    }

    pub fn effort(&self) -> String {
        self.cur().map_or(String::new(), |p| p.saved.claude.effort.clone().unwrap_or_else(|| p.chat.effort.clone()))
    }

    fn next_effort(&mut self, cx: &mut Context<Self>) {
        let (all, now) = (self.efforts(), self.effort());
        if let Some(e) = all.iter().position(|e| *e == now).map_or(all.first(), |i| all.get((i + 1) % all.len())) {
            self.set_effort(e.clone(), cx);
        }
    }

    pub fn set_effort(&mut self, e: String, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        p.saved.claude.effort = Some(e.clone());
        for a in p.others.iter_mut().filter_map(|c| c.agent.as_mut()) {
            let _ = a.control("effort", json!({"subtype":"apply_flag_settings","settings":{"effortLevel":e}}));
        }
        self.control("effort", json!({"subtype":"apply_flag_settings","settings":{"effortLevel":e}}), cx);
        self.refresh_menu();
        self.persist(cx);
        cx.notify();
    }

    pub fn mode(&self) -> &str {
        self.cur().map_or("default", |p| if p.chat.mode.is_empty() { p.saved.claude.mode.as_deref().unwrap_or("default") } else { &p.chat.mode })
    }

    pub fn set_mode(&mut self, m: &'static str, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        p.saved.claude.mode = Some(m.into());
        if p.chat.agent.is_some() {
            self.control(&format!("mode:{m}"), json!({"subtype":"set_permission_mode","mode":m}), cx);
        } else {
            p.chat.mode = m.into();
        }
        self.persist(cx);
        cx.notify();
    }

    /// Đổi nhanh bằng ⇧Tab như trong Claude Code.
    pub fn next_mode(&mut self, cx: &mut Context<Self>) {
        let i = MODES.iter().position(|m| m.0 == self.mode()).unwrap_or(0);
        self.set_mode(MODES[(i + 1) % MODES.len()].0, cx);
    }

    pub fn show_context(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.cur().and_then(|p| p.chat.context.clone()) else { return };
        let k = |v: &Value| format!("{}k", v.as_u64().unwrap_or(0) / 1000);
        let mut all: Vec<(SharedString, SharedString, Pick)> = vec![(t("Nén hội thoại để lấy lại chỗ").into(), "/compact".into(), Pick::Send("/compact".into()))];
        all.extend(v["categories"].as_array().into_iter().flatten().map(|x| (x["name"].as_str().unwrap_or("").to_string().into(), k(&x["tokens"]).into(), Pick::None)));
        self.pick(Mode::Pick, &tr!("Ngữ cảnh: {} trên {} token", k(&v["totalTokens"]), k(&v["maxTokens"])), all, window, cx);
    }

    fn show_mcp(&mut self, v: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let mut all: Vec<(SharedString, SharedString, Pick)> = vec![];
        for s in v["mcpServers"].as_array().into_iter().flatten() {
            let (name, status) = (s["name"].as_str().unwrap_or("").to_string(), s["status"].as_str().unwrap_or(""));
            let label = match status {
                "connected" => tr!("đã nối, {} công cụ", s["tools"].as_array().map_or(0, Vec::len)),
                "failed" => t("lỗi, chọn để nối lại").into(),
                "needs-auth" => t("cần đăng nhập, mở trong terminal").into(),
                "disabled" => t("đang tắt, chọn để bật").into(),
                _ => t("đang nối…").into(),
            };
            let label = if status == "connected" { format!("{label}{}", t(", chọn để tắt")) } else { label };
            all.push((name.clone().into(), label.into(), Pick::Mcp(name, status.into())));
        }
        if all.is_empty() {
            return self.say(if v["connectorsPending"] == true { t("MCP server đang nối, hãy thử lại sau giây lát") } else { t("Chưa có MCP server nào") }, false, cx);
        }
        self.pick(Mode::Pick, "MCP server", all, window, cx);
    }

    pub fn mcp(&mut self, name: String, status: &str, window: &mut Window, cx: &mut Context<Self>) {
        match status {
            "needs-auth" => {
                let Some(a) = self.cur().and_then(|p| p.profile.clone()) else { return };
                let c = self.claude_line(&a, "/mcp");
                self.terminal(Some(&c), "claude mcp", window, cx);
            }
            "failed" => self.control("mcp-set", json!({"subtype":"mcp_reconnect","serverName":name}), cx),
            _ => self.control("mcp-set", json!({"subtype":"mcp_toggle","serverName":name,"enabled": status == "disabled"}), cx),
        }
    }

    // ---- Sự kiện ----

    /// Sự kiện của `projects[ix].chat`. `front`: tab đó đang hiện, không phải tab nền.
    pub fn on_agent(&mut self, ix: usize, front: bool, e: Event, window: &mut Window, cx: &mut Context<Self>) {
        let here = ix == self.active;
        let shown = here && front;
        let seen = shown && self.chat_open;
        let p = &mut self.projects[ix];
        let (id, name) = (p.id, if here { p.chat.title.clone() } else { p.name.clone() });
        let typing = matches!(e, Event::Delta(_));
        let c = &mut p.chat;
        let follow = !matches!(e, Event::Control { .. } | Event::Mode(_));
        let Some(e) = c.on_sub(e) else {
            if here { cx.notify() }
            return;
        };
        match e {
            Event::Started { session, model } => {
                (c.session, c.model, c.loaded, c.rewind_to) = (Some(session), model, true, None);
                if let (Some(n), Some(a)) = (c.fork.take().and_then(|f| f.name), &mut c.agent) {
                    let _ = a.control("name", json!({"subtype":"rename_session","title":n}));
                }
                // Agent nền vừa xong đánh thức Claude làm tiếp, không phải do người dùng gửi câu mới.
                if !c.busy && !c.items.is_empty() {
                    let back = std::mem::replace(&mut self.active, ix);
                    self.start_turn(cx);
                    self.active = back;
                }
            }
            Event::Delta(d) => c.delta += &d,
            Event::Text(t) => {
                c.delta.clear();
                c.items.push(Item::Text(t));
            }
            Event::User { uuid } => {
                if let Some(Item::User { uuid: u, .. }) = c.items.iter_mut().find(|i| matches!(i, Item::User { uuid: None, .. })) {
                    *u = Some(uuid);
                }
            }
            Event::Reply { uuid } => c.last_reply = Some(uuid),
            // Đã có thẻ riêng để trả lời.
            Event::Tool { name, .. } if ["AskUserQuestion", "ExitPlanMode"].contains(&name.as_str()) => {}
            e @ (Event::Thinking(_) | Event::Tool { .. } | Event::ToolResult { .. }) => add_item(&mut c.items, e),
            Event::Task(_) | Event::TaskNow { .. } | Event::TaskState { .. } | Event::Sub { .. } => {}
            Event::Permission { id, agent, tool, detail, input, always } => {
                let item = match tool.as_str() {
                    "AskUserQuestion" => Item::Question { id, questions: questions(&input, window, cx), input, answer: None },
                    "ExitPlanMode" => Item::Plan { id, plan: input["plan"].as_str().unwrap_or("").into(), input, answer: None },
                    _ => Item::Permission { id, agent, tool, detail, input, always, answer: None },
                };
                let c = &mut self.projects[ix].chat;
                c.items.push(item);
                c.unread = !seen;
                if !seen {
                    self.say(tr!("Claude trong {name} đang chờ bạn"), false, cx);
                }
            }
            Event::Mode(m) => c.mode = m,
            Event::Compacted => c.items.push(Item::Note(t("Hội thoại đã được nén để lấy lại chỗ").into())),
            Event::Control { id: tag, result } => self.on_control(ix, shown, &tag, result, window, cx),
            Event::Done { error, cost } => {
                c.busy = false;
                (c.unread, c.last) = (!seen, Some(Instant::now()));
                c.cost = cost;
                c.delta.clear();
                c.items.extend(error.map(Item::Error));
                if let Some(a) = &mut c.agent {
                    let _ = a.control("context", json!({"subtype":"get_context_usage"}));
                }
                let next = (!c.queue.is_empty()).then(|| c.queue.remove(0));
                let session = c.session.clone();
                p.list();
                self.read_titles(ix, session.into_iter().collect(), cx);
                self.check_disk(ix, window, cx);
                self.reindex(ix, cx);
                self.scan_repos(cx);
                if let Some((text, files)) = next {
                    let back = std::mem::replace(&mut self.active, ix);
                    let open = self.chat_open;
                    self.send(text, files, shown, cx);
                    (self.active, self.chat_open) = (back, open);
                }
            }
            Event::Exited { detail } => {
                c.agent = None;
                c.delta.clear();
                c.subs.iter_mut().filter(|s| s.running()).for_each(|s| s.set(agent::TaskState::Stopped));
                for i in &mut c.items {
                    // Không còn ai nhận câu trả lời.
                    if let Item::Permission { answer: a @ None, .. } | Item::Question { answer: a @ None, .. } | Item::Plan { answer: a @ None, .. } = i { *a = Some(false) }
                }
                if std::mem::take(&mut c.busy) || !detail.is_empty() {
                    c.unread = !seen;
                    c.items.push(Item::Error(if detail.is_empty() { t("Claude Code đã dừng giữa chừng").into() } else { detail }));
                }
            }
        }
        // Dòng cũ nhất rời RAM; phiên đầy đủ vẫn nằm trong lịch sử của Claude Code.
        let Some(c) = self.by_id(id).map(|p| &mut p.chat) else { return };
        if c.items.len() > 400 {
            c.items.drain(..100);
        }
        if follow {
            c.scroll.scroll_to_bottom();
        }
        // Tab nền chỉ đổi dấu trạng thái, không cần vẽ lại theo từng chữ.
        if shown || (here && !typing) {
            cx.notify();
        }
    }

    fn on_control(&mut self, ix: usize, shown: bool, tag: &str, r: Result<Value, String>, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.projects[ix].id;
        let c = &mut self.projects[ix].chat;
        match (tag.split_once(':').unwrap_or((tag, "")), r) {
            (("init", _), Ok(v)) => {
                if let Some(m) = v["current_permission_mode"].as_str() { c.mode = m.into() }
                // Chỉ giữ phần dùng tới; phần còn lại có thể có thông tin tài khoản.
                c.info = Some(Rc::new(json!({"commands": v["commands"], "agents": v["agents"], "models": v["models"]})));
                if shown && let Some(at) = self.menu.as_ref().map(|m| m.at) {
                    if at.is_some() { self.typed(cx) } else { self.show_menu(None, "", cx) }
                }
            }
            (("settings", _), Ok(v)) => {
                if let Some(e) = v["applied"]["effort"].as_str() { c.effort = e.into() }
                if let Some(m) = v["applied"]["model"].as_str() { c.model = m.into() }
            }
            (("context", _), Ok(v)) => c.context = Some(json!({"totalTokens": v["totalTokens"], "maxTokens": v["maxTokens"], "percentage": v["percentage"], "categories": v["categories"]})),
            (("mode", m), Ok(_)) => c.mode = m.into(),
            (("mcp", _), Ok(v)) if shown => self.show_mcp(&v, window, cx),
            (("mcp-set", _), Ok(_)) => self.say(t("Đã đổi MCP server"), false, cx),
            (("title", _), r) => if let Some(x) = r.ok().and_then(|v| Some(v["title"].as_str()?.trim().to_string())).filter(|x| !x.is_empty()) { c.title = x },
            (("dry", uuid), r) if shown => self.confirm_rewind(id, uuid.into(), r, window, cx),
            (("both" | "code", _), Ok(v)) if v["canRewind"] == false => self.say(tr!("Không khôi phục được file: {}", v["error"].as_str().unwrap_or("")), true, cx),
            (("both", uuid), Ok(_)) if shown => {
                self.cut(uuid, window, cx);
                self.after_restore(ix, window, cx);
            }
            (("both" | "code", _), Ok(_)) => self.after_restore(ix, window, cx),
            (("both" | "code", _), Err(e)) => self.say(tr!("Không khôi phục được file: {}", e), true, cx),
            (("stop" | "dry", _), _) | (("stop-task", _), Ok(_)) => {}
            (_, Err(e)) => self.say(format!("Claude Code: {e}"), true, cx),
            _ => {}
        }
    }

    fn after_restore(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.projects[ix].list();
        self.check_disk(ix, window, cx);
        self.scan_repos(cx);
        self.say(t("Đã khôi phục file về trước câu đó"), false, cx);
    }
}

/// Thêm một bước vào hội thoại chính hoặc vào danh sách bước của agent.
pub fn add_item(items: &mut Vec<Item>, e: Event) {
    match e {
        Event::Text(x) => items.push(Item::Text(x)),
        Event::Thinking(text) => items.push(Item::Thinking { text, open: false }),
        Event::Tool { id, name, detail, about, touches } => items.push(Item::Tool { id, name, detail, about, touches, lines: 0, result: None, open: false }),
        Event::ToolResult { id, text, error, lines, touches } => result(items, &id, (text, error), lines, touches),
        _ => {}
    }
}

fn result(items: &mut [Item], id: &str, got: (String, bool), n: usize, places: Vec<Touch>) {
    if let Some(Item::Tool { result, lines, touches, .. }) = items.iter_mut().rev().find(|i| matches!(i, Item::Tool { id: x, .. } if x == id)) {
        (*result, *lines) = (Some(got), n);
        // Kết quả nói đúng dòng hơn tham số.
        if !places.is_empty() {
            *touches = places;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{split, token};

    #[test]
    fn reads_fork_and_branch() {
        assert_eq!(split("/fork viết test\ncho a.rs"), Some((true, "viết test\ncho a.rs")));
        assert_eq!(split("/branch"), Some((false, "")));
        assert_eq!(split("/forks x"), None);
        assert_eq!(split("xem /fork"), None);
    }

    #[test]
    fn finds_token_before_cursor() {
        assert_eq!(token("/com", 4), Some(('/', 0, "com")));
        assert_eq!(token("xem /com", 8), None);
        assert_eq!(token("/tmp/a", 6), None);
        assert_eq!(token("sửa @src/m", 12), Some(('@', 6, "src/m")));
        assert_eq!(token("a@b", 3), None);
        assert_eq!(token("/com x", 6), None);
    }
}
