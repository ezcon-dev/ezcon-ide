//! Vẽ khung Claude Code.
use crate::app::*;
use crate::chat::{Act, Entry, MODES};
use crate::i18n::{t, tr};
use crate::project::*;
use crate::file_icon::file_icon;
use crate::ui::*;
use crate::view::faint;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::input::{Enter, Escape, IndentInline, Input, MoveDown, MoveUp, OutdentInline, Paste, Textarea};
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

type Cx<'a> = Context<'a, Esu>;

/// Tô dòng thêm và dòng bỏ; không lược chữ nào.
fn coloured(text: &str) -> StyledText {
    let (mut at, mut marks) = (0, vec![]);
    for l in text.split_inclusive('\n') {
        let k = if l.starts_with("+ ") { Some(GRN) } else if l.starts_with("- ") { Some(RED) } else { None };
        if let Some(k) = k {
            marks.push((at..at + l.len(), HighlightStyle { color: Some(c(k)), ..Default::default() }));
        }
        at += l.len();
    }
    StyledText::new(text.to_string()).with_highlights(marks)
}

fn code(id: impl Into<ElementId>, text: &str) -> Stateful<Div> {
    div().id(id).max_h(px(260.)).overflow_y_scroll().p(px(8.)).rounded(px(5.)).bg(c(DEEP)).font_family(MONO).text_size(px(12.)).child(coloured(text))
}

fn card(open: bool) -> Div {
    div().flex_none().p(px(12.)).rounded(px(8.)).border_1().border_color(c(if open { ACC } else { LINE })).flex().flex_col().gap(px(8.))
}

fn chip(id: impl Into<ElementId>, i: I, text: impl Into<SharedString>) -> Stateful<Div> {
    chip_with(id, icon(i, 11., MUT), text)
}

fn file_chip(id: impl Into<ElementId>, name: &str) -> Stateful<Div> {
    chip_with(id, file_icon(std::path::Path::new(name), 12.), name.to_string())
}

fn chip_with(id: impl Into<ElementId>, mark: impl IntoElement, text: impl Into<SharedString>) -> Stateful<Div> {
    div().id(id).h(px(22.)).max_w(px(220.)).flex().items_center().gap(px(5.)).px(px(7.)).rounded(px(5.)).bg(c(0x2a2e34)).text_size(px(11.)).child(mark).child(div().min_w_0().truncate().child(text.into()))
}

fn small_x(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    icon_button(id, I::X, label).size(px(16.))
}

impl Esu {
    fn chat_item(&self, i: usize, x: &Item, busy: bool, cx: &mut Cx) -> AnyElement {
        match x {
            Item::User { text, files, uuid, .. } => div().id(("user", i)).flex_none().p(px(10.)).rounded(px(8.)).bg(c(0x2a2e34)).flex().items_start().gap(px(6.))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(6.)).child(text.clone())
                    .when(!files.is_empty(), |d| d.child(div().flex().flex_wrap().gap(px(4.)).children(files.iter().enumerate().map(|(n, f)| file_chip(("sent", i * 100 + n), f))))))
                .children(uuid.clone().filter(|_| !busy).map(|u| icon_button(("rewind", i), I::Undo2, t("Quay lại trước câu này")).size(px(20.)).on_click(cx.listener(move |this, _, _, cx| this.rewind(u.clone(), cx)))))
                .into_any_element(),
            Item::Text(x) => div().flex_none().child(TextView::markdown(("md", i), x.clone()).selectable(true)).into_any_element(),
            Item::Thinking { text, open } => div().flex_none().flex().flex_col().gap(px(4.))
                .child(self.fold(("think", i), I::Brain, t("Suy nghĩ").into(), text.lines().next().unwrap_or("").into(), *open, i, cx))
                .when(*open, |d| d.child(div().pl(px(18.)).text_color(c(MUT)).text_size(px(12.)).child(text.clone())))
                .into_any_element(),
            Item::Tool { name, detail, result, open, .. } => {
                let bad = result.as_ref().is_some_and(|r| r.1);
                let line = detail.lines().next().unwrap_or("");
                let line = self.cur().map_or(line.into(), |p| p.rel(std::path::Path::new(line)).display().to_string());
                div().flex_none().flex().flex_col().gap(px(4.))
                    .child(self.fold(("tool", i), if bad { I::CircleX } else { I::Wrench }, name.clone(), line, *open, i, cx))
                    .when(*open, |d| d.child(code(("tool-in", i), detail)).children(result.as_ref().filter(|r| !r.0.is_empty()).map(|r| code(("tool-out", i), &r.0).when(r.1, |d| d.text_color(c(RED))))))
                    .into_any_element()
            }
            Item::Note(x) => div().flex_none().flex().justify_center().child(faint(x.clone())).into_any_element(),
            Item::Error(x) => div().flex_none().p(px(10.)).rounded(px(8.)).bg(c(0x3a2422)).text_color(c(RED)).child(x.clone()).into_any_element(),
            Item::Permission { tool, detail, always, answer, .. } => card(answer.is_none())
                .child(div().font_weight(FontWeight::SEMIBOLD).child(tr!("Claude muốn dùng {tool}")))
                // Hiện đủ lệnh: người dùng phải thấy hết thứ mình cho phép.
                .child(code(("perm", i), detail))
                .map(|d| match answer {
                    None => {
                        let rules = always.as_array().filter(|a| !a.is_empty());
                        d.child(div().flex().flex_wrap().gap(px(8.))
                            .child(button(("allow", i), t("Cho phép"), true).on_click(cx.listener(move |this, _, _, cx| this.answer(i, true, false, cx))))
                            .when(rules.is_some(), |d| d.child(button(("always", i), t("Luôn cho phép ở dự án này"), false).on_click(cx.listener(move |this, _, _, cx| this.answer(i, true, true, cx)))))
                            .child(button(("deny", i), t("Từ chối"), false).on_click(cx.listener(move |this, _, _, cx| this.answer(i, false, false, cx)))))
                            .children(rules.map(|r| faint(tr!("Luôn cho phép: {}", rule_text(r))).whitespace_normal()))
                    }
                    Some(a) => d.child(faint(if *a { t("Đã cho phép") } else { t("Đã từ chối") })),
                })
                .into_any_element(),
            Item::Plan { plan, answer, .. } => card(answer.is_none())
                .child(div().font_weight(FontWeight::SEMIBOLD).child(t("Kế hoạch của Claude")))
                .child(div().child(TextView::markdown(("plan", i), plan.clone()).selectable(true)))
                .map(|d| match answer {
                    None => d.child(div().flex().flex_wrap().gap(px(8.))
                        .child(button(("plan-go", i), t("Duyệt, tự sửa file"), true).on_click(cx.listener(move |this, _, _, cx| this.answer_plan(i, true, true, cx))))
                        .child(button(("plan-ask", i), t("Duyệt, hỏi từng lần sửa"), false).on_click(cx.listener(move |this, _, _, cx| this.answer_plan(i, true, false, cx))))
                        .child(button(("plan-no", i), t("Lập lại kế hoạch"), false).on_click(cx.listener(move |this, _, _, cx| this.answer_plan(i, false, false, cx))))),
                    Some(a) => d.child(faint(if *a { t("Đã duyệt") } else { t("Chưa duyệt") })),
                })
                .into_any_element(),
            Item::Question { questions, answer, .. } => {
                let mut d = card(answer.is_none());
                for (qi, q) in questions.iter().enumerate() {
                    d = d.child(div().flex().flex_col().gap(px(6.))
                        .when(!q.header.is_empty(), |d| d.child(faint(q.header.clone())))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(q.text.clone()))
                        .children(q.options.iter().enumerate().map(|(oi, (label, about))| {
                            let on = q.chosen.contains(&oi);
                            let mark = match (q.multi, on) { (true, true) => I::SquareCheck, (true, false) => I::Square, (false, true) => I::CircleDot, _ => I::Circle };
                            div().id(("option", i * 1000 + qi * 50 + oi)).role(if q.multi { Role::CheckBox } else { Role::RadioButton }).aria_label(label.clone()).flex().gap(px(8.)).p(px(8.)).rounded(px(6.)).border_1().border_color(c(if on { ACC } else { LINE }))
                                .when(answer.is_none(), |d| d.cursor_pointer().hover(|s| s.bg(c(HOVER))).on_click(cx.listener(move |this, _, _, cx| this.choose(i, qi, oi, cx))))
                                .child(icon(mark, 14., if on { ACC } else { MUT }))
                                .child(div().flex_1().min_w_0().child(label.clone()).when(!about.is_empty(), |d| d.child(div().text_size(px(12.)).text_color(c(MUT)).child(about.clone()))))
                        }))
                        .when(answer.is_none(), |d| d.child(Input::new(&q.other))));
                }
                match answer {
                    None => d.child(div().flex().gap(px(8.))
                        .child(button(("q-send", i), t("Trả lời"), true).on_click(cx.listener(move |this, _, _, cx| this.answer_question(i, true, cx))))
                        .child(button(("q-skip", i), t("Bỏ qua"), false).on_click(cx.listener(move |this, _, _, cx| this.answer_question(i, false, cx))))),
                    Some(a) => d.child(faint(if *a { t("Đã trả lời") } else { t("Đã bỏ qua") })),
                }
                .into_any_element()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fold(&self, id: (&'static str, usize), i: I, name: String, line: String, open: bool, at: usize, cx: &mut Cx) -> impl IntoElement {
        div().id(id).role(Role::Button).aria_label(name.clone()).flex().items_center().gap(px(8.)).text_size(px(12.)).text_color(c(MUT)).cursor_pointer().hover(|s| s.text_color(c(INK)))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(Item::Tool { open, .. } | Item::Thinking { open, .. }) = this.cur_mut().and_then(|p| p.chat.items.get_mut(at)) { *open = !*open }
                cx.notify();
            }))
            .child(icon(if open { I::ChevronDown } else { I::ChevronRight }, 11., MUT)).child(icon(i, 12., MUT)).child(div().flex_none().child(name)).child(div().min_w_0().truncate().font_family(MONO).child(line))
    }

    fn effort_slider(&self, cx: &mut Cx) -> impl IntoElement {
        let (all, now) = (self.efforts(), self.effort());
        let at = all.iter().position(|e| *e == now);
        div().flex().items_center().gap(px(3.)).children(all.into_iter().enumerate().map(|(i, e)| {
            let label = SharedString::from(e.clone());
            div().id(("effort", i)).role(Role::RadioButton).aria_label(label.clone()).w(px(16.)).h(px(14.)).flex().items_center().cursor_pointer()
                .tooltip(move |w, cx| component::tooltip::Tooltip::new(label.clone()).build(w, cx))
                .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.set_effort(e.clone(), cx) }))
                .child(div().w_full().h(px(5.)).rounded(px(2.)).bg(c(if at.is_some_and(|a| i <= a) { ACC } else { 0x474d55 })))
        }))
    }

    fn chat_menu(&self, cx: &mut Cx) -> Option<AnyElement> {
        let m = self.menu.as_ref()?;
        let n = m.entries.len();
        Some(div().id("claude-menu").role(Role::Menu).flex_none().mx(px(12.)).mb(px(-4.)).rounded(px(8.)).bg(c(SIDE)).border_1().border_color(c(0x474d55)).shadow_lg().overflow_hidden()
            .child(uniform_list("claude-menu-list", n, cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let Some(m) = &this.menu else { return vec![] };
                range.filter_map(|i| {
                    let line = div().id(("cm", i)).h(px(26.)).w_full().px(px(12.)).flex().items_center().gap(px(8.)).text_size(px(12.));
                    let go = |d: Stateful<Div>, label: SharedString, cx: &mut Cx| {
                        d.role(Role::MenuItem).aria_label(label).cursor_pointer().when(i == m.index, |d| d.bg(c(SELECT))).hover(|s| s.bg(c(HOVER))).on_click(cx.listener(move |this, _, w, cx| {
                            if let Some(m) = &mut this.menu { m.index = i }
                            this.accept_menu(w, cx);
                        }))
                    };
                    Some(match m.entries.get(i)? {
                        Entry::Group(g) => line.text_size(px(11.)).text_color(c(MUT)).font_weight(FontWeight::SEMIBOLD).child(*g),
                        Entry::Act(a, name, detail) => go(line, name.clone(), cx).child(div().flex_1().min_w_0().truncate().child(name.clone())).child(faint(detail.clone()).flex_none().max_w(px(150.)))
                            .when(*a == Act::Effort, |d| d.child(this.effort_slider(cx))),
                        Entry::Slash(name, about) => go(line, name.clone().into(), cx).child(div().flex_none().child(format!("/{name}"))).child(faint(about.clone()).flex_1()),
                        Entry::File(f) => go(line, f.clone().into(), cx).child(file_icon(std::path::Path::new(f), 13.)).child(div().min_w_0().truncate().child(f.clone())),
                    })
                }).collect()
            })).track_scroll(&m.scroll).h(px((n as f32 * 26.).min(364.))))
            .into_any_element())
    }

    pub fn chat(&mut self, cx: &mut Cx) -> AnyElement {
        let Some(p) = self.cur() else { return div().into_any_element() };
        let ch = &p.chat;
        let account = match (&p.profile, self.account_colour(p)) {
            (Some(a), Some(k)) => div().flex().items_center().gap(px(6.)).child(dot(k)).child(a.name.clone()),
            _ => div().text_color(c(ACC)).child(t("Chọn tài khoản")),
        };
        let marked = self.bookmarked();
        let act = |id: &'static str, i: I, l: &'static str, a: Act, cx: &mut Cx| icon_button(id, i, l).on_click(cx.listener(move |this, _, w, cx| this.act(a, w, cx)));
        let head = div().h(px(36.)).flex_none().flex().items_center().gap(px(2.)).px(px(12.)).border_b_1().border_color(c(LINE)).child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child("Claude Code"))
            .child(div().id("account").role(Role::Button).aria_label(t("Chọn tài khoản Claude")).px(px(8.)).h(px(24.)).flex().items_center().rounded(px(5.)).cursor_pointer().hover(|s| s.bg(c(SELECT)))
                .on_click(cx.listener(|this, _, w, cx| this.run(Cmd::Account, w, cx))).child(account))
            .child(div().flex_1())
            .child(act("chat-mark", if marked { I::BookmarkCheck } else { I::Bookmark }, if marked { t("Bỏ đánh dấu phiên này") } else { t("Đánh dấu phiên này") }, Act::Bookmark, cx))
            .child(act("chat-hist", I::RotateCcwClock, t("Lịch sử phiên"), Act::History, cx))
            .child(act("chat-new", I::Plus, t("Phiên mới"), Act::Clear, cx));
        let mut list = div().id("chat-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&ch.scroll).p(px(14.)).flex().flex_col().gap(px(12.));
        if ch.items.is_empty() && !ch.busy {
            list = list.child(note(if ch.session.is_some() { t("Phiên trước đã được giữ lại. Câu tiếp theo sẽ nối vào phiên đó.") } else { t("Claude chạy trong thư mục dự án này, bằng tài khoản đã chọn. Mỗi lần cần sửa file hay chạy lệnh, Claude sẽ hỏi bạn ở đây.") }).px(px(0.)));
        }
        for (i, x) in ch.items.iter().enumerate() {
            list = list.child(self.chat_item(i, x, ch.busy, cx));
        }
        if !ch.delta.is_empty() {
            list = list.child(div().flex_none().child(TextView::markdown("md-live", ch.delta.clone())));
        } else if ch.busy && !ch.items.iter().any(Item::waiting) {
            list = list.child(faint(t("Claude đang làm việc…")).flex_none());
        }
        let file = p.file().filter(|f| !esu_core::mcp::secret(p.rel(&f.path)));
        let chips = div().flex().flex_wrap().gap(px(4.))
            .children(file.map(|f| {
                let name = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let on = self.include_file;
                let name = match self.attached_file(cx).and_then(|x| x.1) { Some((a, b, _)) => format!("{name}:{a}-{b}"), None => name };
                chip("chip-file", if on { I::Eye } else { I::EyeOff }, name).role(Role::CheckBox).aria_label(t("Cho Claude biết file đang mở")).cursor_pointer().when(!on, |d| d.opacity(0.5))
                    .tooltip(|w, cx| component::tooltip::Tooltip::new(t("Cho Claude biết file đang mở và đoạn đang chọn. Bấm để bật hoặc tắt.")).build(w, cx))
                    .on_click(cx.listener(|this, _, _, cx| { this.include_file = !this.include_file; cx.notify() }))
            }))
            .children(ch.attached.iter().enumerate().map(|(i, a)| file_chip(("att", i), &a.name).child(small_x(("att-x", i), t("Bỏ")).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(p) = this.cur_mut().filter(|p| i < p.chat.attached.len()) { p.chat.attached.remove(i); }
                cx.notify();
            })))));
        let queue = ch.queue.iter().enumerate().map(|(i, (q, _))| {
            div().id(("queue", i)).flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(c(MUT)).child(icon(I::Clock, 11., MUT)).child(div().flex_1().min_w_0().truncate().child(q.clone()))
                .child(small_x(("queue-x", i), t("Lấy lại câu này")).on_click(cx.listener(move |this, _, w, cx| this.unqueue(i, w, cx))))
        }).collect::<Vec<_>>();
        let pct = ch.context.as_ref().and_then(|v| v["percentage"].as_f64());
        let mode = MODES.iter().find(|m| m.0 == self.mode());
        let word = |id: &'static str, text: String, label: &'static str| {
            div().id(id).role(Role::Button).aria_label(label).h(px(22.)).max_w(px(150.)).min_w_0().px(px(6.)).flex().items_center().rounded(px(4.)).text_size(px(11.)).text_color(c(MUT)).cursor_pointer().hover(|s| s.bg(c(SELECT)))
                .tooltip(move |w, cx| component::tooltip::Tooltip::new(label).build(w, cx)).child(div().truncate().child(text))
        };
        let model = self.model_name();
        let effort = self.effort();
        let bar = div().flex().items_center().gap(px(2.))
            .child(act("c-attach", I::Plus, t("Đính kèm file"), Act::Attach, cx))
            .child(icon_button("c-menu", I::SquareSlash, t("Mọi lệnh")).on_click(cx.listener(|this, _, w, cx| {
                if this.menu.take().is_none() { this.show_menu(None, "", cx) }
                this.chat_input.update(cx, |i, cx| i.focus(w, cx));
                cx.notify();
            })))
            .child(act("c-agents", I::Bot, t("Giao việc cho agent"), Act::Agents, cx))
            .children(pct.map(|n| word("c-ctx", format!("{n:.0}%"), t("Đã dùng bao nhiêu chỗ nhớ của phiên")).when(n >= 80., |d| d.text_color(c(RED))).on_click(cx.listener(|this, _, w, cx| this.show_context(w, cx)))))
            .child(div().flex_1().min_w(px(4.)))
            .child(word("c-model", if effort.is_empty() { model } else { format!("{model} · {effort}") }, t("Đổi model")).on_click(cx.listener(|this, _, w, cx| this.act(Act::Model, w, cx))))
            .child(word("c-mode", mode.map_or(self.mode().to_string(), |m| t(m.1).into()), t("Chế độ quyền, đổi nhanh bằng ⇧Tab")).text_color(c(if self.mode() == "default" { MUT } else { ACC })).on_click(cx.listener(|this, _, w, cx| this.act(Act::Mode, w, cx))))
            .when(ch.busy, |d| d.child(button("chat-stop", t("Dừng"), false).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::StopClaude, w, cx)))))
            .when(!ch.busy, |d| d.child(button("chat-send", t("Gửi"), true).on_click(cx.listener(|this, _, w, cx| this.send_chat(w, cx)))));
        div().id("claude").size_full().flex().flex_col().bg(c(SIDE)).border_l_1().border_color(c(LINE)).child(head).child(list).children(self.chat_menu(cx))
            .on_drop(cx.listener(|this, p: &ExternalPaths, w, cx| this.attach_files(p.paths(), w, cx)))
            .child(div().flex_none().p(px(12.)).border_t_1().border_color(c(LINE)).flex().flex_col().gap(px(8.))
                .capture_action(cx.listener(|this, _: &MoveUp, _, cx| if this.menu.is_some() { cx.stop_propagation(); this.move_menu(-1, cx) }))
                .capture_action(cx.listener(|this, _: &MoveDown, _, cx| if this.menu.is_some() { cx.stop_propagation(); this.move_menu(1, cx) }))
                .capture_action(cx.listener(|this, _: &IndentInline, w, cx| if this.menu.is_some() { cx.stop_propagation(); this.accept_menu(w, cx) }))
                .capture_action(cx.listener(|this, _: &OutdentInline, _, cx| { cx.stop_propagation(); this.next_mode(cx) }))
                .capture_action(cx.listener(|this, _: &Escape, _, cx| if this.menu.take().is_some() { cx.stop_propagation(); cx.notify() }))
                .capture_action(cx.listener(|this, _: &Paste, w, cx| if this.paste(w, cx) { cx.stop_propagation() }))
                .capture_action(cx.listener(|this, _: &Enter, w, cx| {
                    let Some(m) = &this.menu else { return };
                    // Đã gõ đủ tên lệnh thì Enter là gửi luôn.
                    let text = this.chat_input.read(cx).value();
                    if matches!(m.entries.get(m.index), Some(Entry::Slash(n, _)) if text.strip_prefix('/') == Some(n)) {
                        this.menu = None;
                    } else {
                        cx.stop_propagation();
                        this.accept_menu(w, cx);
                    }
                }))
                .child(chips).children(queue).child(Textarea::new(&self.chat_input)).child(bar))
            .into_any_element()
    }
}

/// Các quy tắc sắp được lưu, viết như trong file cài đặt của Claude Code.
fn rule_text(rules: &[Value]) -> String {
    rules.iter().map(|r| {
        let list: Vec<_> = r["rules"].as_array().into_iter().flatten().map(|x| {
            let tool = x["toolName"].as_str().unwrap_or("");
            x["ruleContent"].as_str().map_or(tool.to_string(), |c| format!("{tool}({c})"))
        }).collect();
        if list.is_empty() { r.to_string() } else { list.join(", ") }
    }).collect::<Vec<_>>().join("; ")
}
