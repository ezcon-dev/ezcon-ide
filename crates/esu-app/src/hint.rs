//! Nhắc prompt bằng AI: chữ mờ sau con trỏ trong ô nhập của Claude, Tab để nhận.
//! Một tiến trình Claude Code riêng, model nhỏ, không công cụ; chỉ sống khi đang gõ.
use crate::app::*;
use crate::i18n::{t, tr};
use crate::project::*;
use crate::ui::*;
use esu_core::account::Profile;
use esu_core::agent::{self, Event};
use esu_core::hint::{self, Around};
use esu_core::mcp;
use esu_core::recall::{self, Kind, Recall};
use gpui_kit::*;
use std::path::Path;
use std::time::{Duration, Instant};

/// Ngừng gõ chừng này mới hỏi, để không tốn một lần hỏi cho mỗi chữ.
const PAUSE: Duration = Duration::from_millis(600);
const TIMEOUT: Duration = Duration::from_secs(20);
/// Hết hạn mức, mất mạng…: nghỉ rồi mới thử lại.
const REST: Duration = Duration::from_secs(600);
/// Đọc lại phiên cũ, ghi chú và danh sách file sau chừng này.
const FRESH: Duration = Duration::from_secs(600);
const IDLE: Duration = Duration::from_secs(120);

#[derive(Default)]
pub struct Hint {
    pub on: bool,
    /// Chữ trong ô lúc có gợi ý, và phần gợi ý chưa gõ tới.
    ghost: Option<(String, String)>,
    /// Số dòng gợi ý tràn xuống dưới dòng con trỏ, đo ở lần vẽ trước.
    rows: usize,
    agent: Option<(agent::Agent, u64, Profile)>,
    /// Câu đang hỏi, và phần đã trả lời.
    asked: Option<(String, String)>,
    /// `/clear` đi trước mỗi câu cũng có một `Done` riêng.
    clearing: bool,
    again: bool,
    /// Vừa nhận gợi ý xong thì đợi người dùng gõ tiếp, không tự nhắc chồng lên.
    taken: String,
    wait: Option<Task<()>>,
    limit: Option<Task<()>>,
    used: Option<Instant>,
    resume_at: Option<Instant>,
    /// Những gì đã biết về dự án đang mở: dự án, tài khoản, lúc đọc.
    recall: Option<(u64, Profile, Instant, Recall)>,
    /// Dự án đang được đọc ở luồng nền.
    reading: Option<u64>,
}

impl Hint {
    pub fn new(on: bool) -> Self {
        Self { on, ..Default::default() }
    }

    pub fn pid(&self) -> Option<i32> {
        Some(self.agent.as_ref()?.0.pid())
    }

    /// Bỏ tiến trình và mọi việc đang chờ; trả về để dừng ở luồng nền.
    fn stop(&mut self) -> Option<agent::Agent> {
        (self.asked, self.clearing, self.again, self.limit) = (None, false, false, None);
        self.agent.take().map(|a| a.0)
    }
}

impl Esu {
    fn drop_hinter(&mut self, cx: &mut Context<Self>) {
        if let Some(a) = self.hint.stop() {
            cx.background_executor().spawn(async move { drop(a) }).detach();
        }
    }

    pub fn toggle_hint(&mut self, cx: &mut Context<Self>) {
        self.hint = Hint { agent: self.hint.agent.take(), ..Hint::new(!self.hint.on) };
        if self.hint.on {
            self.say(t("Nhắc prompt đã bật: ngừng gõ một chút là có gợi ý, bấm Tab để nhận. Chữ đang gõ được gửi tới Claude và tính vào hạn mức của tài khoản."), false, cx);
            self.hint_typed(cx);
        } else {
            self.drop_hinter(cx);
            self.say(t("Nhắc prompt đã tắt"), false, cx);
        }
        self.persist(cx);
        cx.notify();
    }

    /// Gợi ý đang hiện: chỉ khi con trỏ ở cuối và chữ trong ô vẫn đúng như lúc hỏi.
    pub fn ghost(&self, cx: &App) -> Option<&str> {
        let (base, text) = self.hint.ghost.as_ref()?;
        let i = self.chat_input.read(cx);
        (self.menu.is_none() && i.selected_range().is_empty() && i.cursor() == base.len() && i.value() == base.as_str()).then_some(text.as_str())
    }

    pub fn hint_typed(&mut self, cx: &mut Context<Self>) {
        if !self.hint.on {
            return;
        }
        let i = self.chat_input.read(cx);
        let (text, cursor) = (i.value().to_string(), i.cursor());
        let h = &mut self.hint;
        h.wait = None;
        // Gõ đúng theo gợi ý thì giữ phần còn lại, không hỏi lại.
        if let Some((base, ghost)) = h.ghost.take()
            && let Some(rest) = text.strip_prefix(base.as_str()).and_then(|x| ghost.strip_prefix(x)).filter(|r| !r.is_empty())
        {
            h.ghost = Some((text, rest.into()));
            return;
        }
        if cursor < text.len() || self.menu.is_some() || text == h.taken || !hint::worth(&text) || h.resume_at.is_some_and(|t| t > Instant::now()) {
            return;
        }
        h.wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            let _ = this.update(cx, |this, cx| this.ask_hint(cx));
        }));
    }

    fn ask_hint(&mut self, cx: &mut Context<Self>) {
        let text = self.chat_input.read(cx).value().to_string();
        if !self.hint.on || !hint::worth(&text) {
            return;
        }
        if let Some((old, _)) = &self.hint.asked {
            // Đang trả lời cho chữ cũ: ngắt, xong thì hỏi lại bằng chữ mới.
            if *old != text && !std::mem::replace(&mut self.hint.again, true) && let Some(a) = &mut self.hint.agent {
                let _ = a.0.interrupt();
            }
            return;
        }
        let (tx, Some(binary), Some(p)) = (self.tx.clone(), self.claude.clone(), self.cur()) else { return };
        let Some(profile) = p.profile.clone() else { return };
        let (id, root) = (p.id, p.root.clone());
        let old = self.hint.recall.as_ref().filter(|r| r.0 == id && r.1 == profile).map(|r| r.2.elapsed() > FRESH);
        if old != Some(false) && self.hint.reading.replace(id) != Some(id) {
            let who = profile.clone();
            self.background(id, cx, move || Recall::load(&who, &root), move |this, _, r, cx| {
                this.hint.reading = None;
                if !this.hint.on { return }
                this.hint.recall = Some((id, profile, Instant::now(), r));
                if old.is_none() { this.ask_hint(cx) }
            });
            if old.is_none() { return }
        }
        // Lần đầu ở dự án này: đọc xong sẽ tự hỏi lại.
        if old.is_none() { return }
        let Some(p) = self.cur() else { return };
        let Some(profile) = p.profile.clone() else { return };
        let found = self.hint.recall.as_ref().map(|r| r.3.find(&text)).unwrap_or_default();
        let ask = hint::prompt(&around(p, found, self.attached_file(cx).map(|f| f.0.display().to_string())), &text);
        if self.hint.agent.as_ref().is_some_and(|a| a.2 != profile) {
            self.drop_hinter(cx);
        }
        if self.hint.agent.is_none() {
            let run = self.id();
            // Chạy ở thư mục của IDE: không phải một phiên làm việc trong dự án.
            let root = self.store.dir().to_path_buf();
            // Đưa bằng file: `claude.cmd` trên Windows không nhận tham số có xuống dòng.
            let file = root.join("hint.txt");
            if let Err(e) = std::fs::write(&file, hint::SYSTEM) { return self.rest_hint(e.to_string(), cx) }
            let file = file.to_string_lossy();
            let extra = ["--tools", "", "--safe-mode", "--strict-mcp-config", "--no-session-persistence", "--system-prompt-file", &file];
            let o = agent::Options { binary: &binary, root: &root, profile: &profile, resume: None, model: Some("haiku"), effort: Some("low"), mode: None, rewind_to: None, fork: false, extra: &extra, env: vec![] };
            match agent::Agent::start(o, bridge(tx, 0, move |e| Msg::Hint(run, e))) {
                Ok(a) => self.hint.agent = Some((a, run, profile)),
                Err(e) => return self.rest_hint(format!("{e:#}"), cx),
            }
        }
        let h = &mut self.hint;
        let a = &mut h.agent.as_mut().unwrap().0;
        // Câu trước không được ảnh hưởng câu này, nên xoá ngữ cảnh mỗi lần.
        if let Err(e) = a.send("/clear").and_then(|_| a.send(&ask)) {
            return self.rest_hint(format!("{e:#}"), cx);
        }
        (h.asked, h.clearing, h.again, h.used) = (Some((text, String::new())), true, false, Some(Instant::now()));
        h.limit = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TIMEOUT).await;
            let _ = this.update(cx, |this, cx| this.drop_hinter(cx));
        }));
    }

    pub fn on_hint(&mut self, run: u64, e: Event, cx: &mut Context<Self>) {
        let h = &mut self.hint;
        if h.agent.as_ref().is_none_or(|a| a.1 != run) {
            return;
        }
        match e {
            Event::Text(s) if !h.clearing => if let Some(a) = &mut h.asked { a.1 += &s },
            Event::Done { .. } if std::mem::take(&mut h.clearing) => {}
            Event::Done { error, .. } => {
                h.limit = None;
                let Some((draft, reply)) = h.asked.take() else { return };
                if std::mem::take(&mut h.again) {
                    return self.ask_hint(cx);
                }
                if let Some(e) = error {
                    return self.rest_hint(e, cx);
                }
                let text = self.chat_input.read(cx).value().to_string();
                let Some(rest) = hint::rest(&draft, &reply).filter(|r| self.hint.recall.as_ref().is_none_or(|x| !x.3.refused(r))) else { return };
                // Trong lúc chờ có thể đã gõ thêm vài chữ đúng như gợi ý.
                if let Some(left) = text.strip_prefix(draft.as_str()).and_then(|x| rest.strip_prefix(x)).filter(|r| !r.is_empty()) {
                    self.hint.ghost = Some((text.clone(), left.into()));
                    self.hint.wait = None;
                    cx.notify();
                }
            }
            Event::Exited { detail } => {
                let asked = h.asked.is_some();
                self.drop_hinter(cx);
                if asked { self.rest_hint(detail, cx) }
            }
            _ => {}
        }
    }

    fn rest_hint(&mut self, why: String, cx: &mut Context<Self>) {
        self.drop_hinter(cx);
        self.hint.resume_at = Some(Instant::now() + REST);
        let why = why.lines().next().unwrap_or_default().to_string();
        self.say(tr!("Nhắc prompt nghỉ {} phút: {why}", REST.as_secs() / 60), true, cx);
    }

    /// Không gõ một lúc thì tắt tiến trình cho nhẹ máy.
    pub fn cool_hint(&mut self, cx: &mut Context<Self>) {
        if self.hint.used.is_some_and(|t| t.elapsed() > IDLE) {
            self.drop_hinter(cx);
            (self.hint.used, self.hint.recall) = (None, None);
        }
    }

    /// Nhớ một câu cho những lần gợi ý sau. Chỉ khi đang bật, và chỉ trên máy này.
    pub fn remember(&mut self, kind: Kind, text: String, cx: &mut Context<Self>) {
        let Some(p) = self.cur().filter(|_| self.hint.on) else { return };
        let (id, root) = (p.id, p.root.clone());
        if let Some(r) = self.hint.recall.as_mut().filter(|r| r.0 == id) { r.3.add(kind, &text) }
        self.background(id, cx, move || recall::record(&root, kind, &text), |this, _, r, cx| if let Err(e) = r { this.say(tr!("Không ghi được vào .esu: {e:#}"), true, cx) });
    }

    /// Nhận cả gợi ý, hoặc chỉ một từ. `false` khi không có gì để nhận.
    pub fn take_hint(&mut self, one: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(g) = self.ghost(cx) else { return false };
        let part = if one { hint::word(g) } else { g }.to_string();
        if part.len() == g.len() {
            self.hint.taken = format!("{}{part}", self.chat_input.read(cx).value());
        }
        self.chat_input.update(cx, |i, cx| i.insert(part, window, cx));
        cx.notify();
        true
    }

    pub fn drop_ghost(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(g) = self.ghost(cx).map(str::to_string) else { return false };
        self.hint.ghost = None;
        self.remember(Kind::Skipped, g, cx);
        cx.notify();
        true
    }

    /// Lớp vẽ chữ mờ, đặt chồng lên ô nhập. Tự xuống dòng ở mép phải của ô.
    pub fn ghost_layer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let text = format!("{}  ⇥ Tab", self.ghost(cx)?);
        let (input, this) = (self.chat_input.clone(), cx.entity());
        Some(canvas(|_, _, _| (), move |_, _, window, cx| {
            let i = input.read(cx);
            let (Some((at, line)), Some(area)) = (i.cursor_layout(), i.text_bounds()) else { return };
            if !i.focus_handle(cx).is_focused(window) { return }
            // Vị trí con trỏ tính từ đầu nội dung, chưa trừ phần đã cuộn.
            let top = at.top() + i.scroll_offset().y;
            let style = window.text_style();
            let size = style.font_size.to_pixels(window.rem_size());
            let (mut x, mut row) = (at.right(), 0);
            for word in text.split_inclusive(' ') {
                let run = TextRun { len: word.len(), font: style.font(), color: Hsla::from(c(MUT)).opacity(0.7), background_color: None, underline: None, strikethrough: None };
                let s = window.text_system().shape_line(word.to_string().into(), size, &[run], None);
                if x + s.width() > area.right() && x > area.left() { (x, row) = (area.left(), row + 1) }
                let _ = s.paint(point(x, top + line * row as f32), line, TextAlign::Left, None, window, cx);
                x += s.width();
            }
            // Ô tự cao thêm cho vừa gợi ý; ô có sẵn hai dòng.
            let used = ((at.top() - area.top()) / line).round().max(0.) as usize;
            let extra = (used + row).saturating_sub(used.max(1));
            this.update(cx, |this, cx| if this.hint.rows != extra {
                this.hint.rows = extra;
                cx.on_next_frame(window, |_, _, cx| cx.notify());
            });
        }).absolute().size_full().into_any_element())
    }

    /// Khoảng thêm dưới chữ trong ô nhập để đủ chỗ cho gợi ý.
    pub fn ghost_room(&self, cx: &App) -> usize {
        if self.ghost(cx).is_some() { self.hint.rows } else { 0 }
    }
}

fn around(p: &Project, found: recall::Found, open: Option<String>) -> Around<'_> {
    let mut talk: Vec<_> = p.chat.items.iter().rev().filter_map(|i| match i {
        Item::User { text, .. } => Some((true, text.as_str())),
        Item::Text(t) => Some((false, t.as_str())),
        _ => None,
    }).take(4).collect();
    talk.reverse();
    let changed = p.git.iter().flat_map(|g| &g.files).map(|c| c.path.as_path()).filter(|f: &&Path| !mcp::secret(f)).take(12).map(|f| f.display().to_string()).collect();
    Around { project: p.root.file_name().and_then(|n| n.to_str()).unwrap_or_default(), open, changed, talk, found }
}
