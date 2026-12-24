//! Vẽ khung Claude Code.
use crate::app::*;
use crate::chat::{Act, Entry, MODES, Model, effort_name};
use crate::i18n::{t, tr};
use crate::project::*;
use crate::file_icon::file_icon;
use crate::ui::*;
use crate::view::faint;
use esu_core::touch::{self, Touch};
use gpui_kit::assets::IconName as I;
use gpui_kit::component::input::{Enter, Escape, IndentInline, Input, MoveDown, MoveToNextWord, MoveUp, OutdentInline, Paste, Textarea};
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
    div().id(id).max_h(px(260.)).overflow_y_scroll().p(px(8.)).rounded(px(5.)).bg(c(DEEP)).font_family(mono()).text_size(px(12.)).child(coloured(text))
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

/// Một bước trong hội thoại: chấm trạng thái ở lề, nội dung bên phải.
pub fn step(colour: u32, running: bool) -> Div {
    div().flex_none().w_full().flex().items_start().gap(px(9.)).child(div().flex_none().size(px(13.)).mt(px(4.)).rounded_full().flex().items_center().justify_center()
        .when(running, |d| d.bg(c(colour).opacity(0.3))).child(div().size(px(7.)).rounded_full().bg(c(colour))))
}

/// Dấu của một phiên: vòng rỗng là đang chạy, chấm đặc là cần xem.
fn mark(busy: bool, ask: bool) -> Option<Div> {
    (busy || ask).then(|| div().flex_none().size(px(8.)).rounded_full().map(|d| if ask { d.bg(c(ACC)) } else { d.border_2().border_color(c(ACC)) }))
}

pub fn name_of_chat(x: &Chat) -> String {
    if x.title.is_empty() { if x.session.is_some() { t("Phiên trước") } else { t("Phiên mới") }.into() } else { x.title.clone() }
}

fn short_age(s: u64) -> String {
    match s {
        ..60 => t("vừa xong").into(),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

pub fn clock(s: u64) -> String {
    if s < 60 { format!("{s}s") } else { format!("{}m {}s", s / 60, s % 60) }
}

impl Esu {
    pub fn chat_item(&self, i: usize, x: &Item, busy: bool, cx: &mut Cx) -> AnyElement {
        match x {
            Item::User { text, files, uuid, .. } => div().id(("user", i)).flex_none().p(px(10.)).rounded(px(8.)).bg(c(0x2a2e34)).flex().items_start().gap(px(6.))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(6.)).child(text.clone())
                    .when(!files.is_empty(), |d| d.child(div().flex().flex_wrap().gap(px(4.)).children(files.iter().enumerate().map(|(n, f)| file_chip(("sent", i * 100 + n), f))))))
                .children(uuid.clone().filter(|_| !busy).map(|u| icon_button(("rewind", i), I::Undo2, t("Quay lại trước câu này")).size(px(20.)).on_click(cx.listener(move |this, _, _, cx| this.rewind(u.clone(), cx)))))
                .into_any_element(),
            Item::Text(x) => step(MUT, false).child(div().flex_1().min_w_0().child(TextView::markdown(("md", i), x.clone()).on_link_click(crate::view::link(cx)).selectable(true))).into_any_element(),
            Item::Thinking { text, open } => step(MUT, false).child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.))
                .child(self.fold(("think", i), t("Suy nghĩ").into(), text.lines().next().unwrap_or("").into(), *open, i, cx))
                .when(*open, |d| d.child(div().text_color(c(MUT)).text_size(px(12.)).child(text.clone()))))
                .into_any_element(),
            Item::Tool { id, name, detail, about, touches, lines, result, open } => {
                let agent = self.cur().and_then(|p| p.chat.subs.iter().find(|s| s.task.call == *id));
                let bad = result.as_ref().is_some_and(|r| r.1);
                let running = result.is_none() && busy;
                let colour = if bad { RED } else if running { ACC } else if result.is_some() { GRN } else { MUT };
                // Công cụ làm việc trên file thì hiện file; còn lại hiện mô tả, rồi tới các file bị đổi.
                let main = touches.first().filter(|_| about.is_empty());
                let line = detail.lines().next().unwrap_or("");
                let (added, removed) = touches.iter().fold((0, 0), |n, x| (n.0 + x.added, n.1 + x.removed));
                let right = if added + removed > 0 {
                    div().flex().gap(px(5.)).when(added > 0, |d| d.child(div().text_color(c(GRN)).child(format!("+{added}")))).when(removed > 0, |d| d.child(div().text_color(c(RED)).child(format!("−{removed}"))))
                } else {
                    div().when(*lines > 0 && !bad, |d| d.child(tr!("{lines} dòng"))).when(bad, |d| d.child(t("Lỗi")))
                };
                let rest = if main.is_some() { &touches[1..] } else { &touches[..] };
                let more = rest.len().saturating_sub(if *open { 50 } else { 4 });
                let head = div().id(("tool", i)).role(Role::Button).aria_label(name.clone()).w_full().flex().items_center().gap(px(7.)).cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.unfold(i, cx)))
                    .child(div().flex_none().text_color(c(MUT)).child(name.clone()))
                    .child(match main {
                        Some(x) => div().flex_1().min_w_0().child(self.touch_link(i * 100, x, cx)),
                        None if about.is_empty() => div().flex_1().min_w_0().truncate().font_family(mono()).text_size(px(12.)).text_color(c(MUT)).child(line.to_string()),
                        None => div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(about.clone()),
                    })
                    .child(right.flex_none().text_size(px(11.)).text_color(c(MUT)))
                    .child(icon(if *open { I::ChevronDown } else { I::ChevronRight }, 12., MUT));
                step(colour, running).child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.)).child(head)
                    .children(rest.iter().take(rest.len() - more).enumerate().map(|(n, x)| self.touch_link(i * 100 + n + 1, x, cx)))
                    .when(more > 0, |d| d.child(faint(tr!("và {more} chỗ khác"))))
                    .children(agent.map(|s| {
                        let id = s.task.id.clone();
                        div().id(("tool-agent", i)).role(Role::Link).aria_label(t("Xem agent này làm gì")).flex().items_center().gap(px(5.)).text_color(c(BLUE)).cursor_pointer().hover(|s| s.underline())
                            .on_click(cx.listener(move |this, _, _, cx| this.view_agent(id.clone(), cx))).child(icon(I::Bot, 13., BLUE)).child(t("Xem agent này làm gì"))
                    }))
                    .when(*open, |d| d.child(code(("tool-in", i), detail)).children(result.as_ref().filter(|r| !r.0.is_empty()).map(|r| code(("tool-out", i), &r.0).when(r.1, |d| d.text_color(c(RED)))))))
                    .into_any_element()
            }
            Item::Note(x) => div().flex_none().flex().justify_center().child(faint(x.clone())).into_any_element(),
            Item::Error(x) => div().flex_none().p(px(10.)).rounded(px(8.)).bg(c(0x3a2422)).text_color(c(RED)).child(x.clone()).into_any_element(),
            Item::Permission { agent, tool, detail, input, always, answer, .. } => card(answer.is_none())
                .child(div().font_weight(FontWeight::SEMIBOLD).child(match self.cur().and_then(|p| p.chat.subs.iter().find(|s| s.task.id == *agent)) {
                    Some(s) => tr!("Agent “{}” muốn dùng {tool}", s.name()),
                    None => tr!("Claude muốn dùng {tool}"),
                }))
                .children(touch::planned(input).first().map(|x| self.touch_link(i * 100, x, cx)))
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
                .child(div().child(TextView::markdown(("plan", i), plan.clone()).on_link_click(crate::view::link(cx)).selectable(true)))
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

    fn unfold(&mut self, at: usize, cx: &mut Cx) {
        if let Some(Item::Tool { open, .. } | Item::Thinking { open, .. }) = self.cur_mut().and_then(|p| p.chat.shown_items().get_mut(at)) { *open = !*open }
        cx.notify();
    }

    fn fold(&self, id: (&'static str, usize), name: String, line: String, open: bool, at: usize, cx: &mut Cx) -> impl IntoElement {
        div().id(id).role(Role::Button).aria_label(name.clone()).flex().items_center().gap(px(8.)).text_color(c(MUT)).cursor_pointer().hover(|s| s.text_color(c(INK)))
            .on_click(cx.listener(move |this, _, _, cx| this.unfold(at, cx)))
            .child(div().flex_none().child(name)).child(div().flex_1().min_w_0().truncate().text_size(px(12.)).child(line)).child(icon(if open { I::ChevronDown } else { I::ChevronRight }, 12., MUT))
    }

    /// Tên file bấm được, mở ra đúng chỗ Claude đã đọc hoặc sửa.
    fn touch_link(&self, id: usize, x: &Touch, cx: &mut Cx) -> Div {
        let path = self.cur().map_or(x.path.clone(), |p| p.rel(&x.path).to_path_buf());
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let at = match (x.from, x.to) {
            (0, _) | (1, 0) => String::new(),
            (a, b) if b > a => format!(":{a}-{b}"),
            (a, _) => format!(":{a}"),
        };
        let (label, touch) = (SharedString::from(format!("{name}{at}")), x.clone());
        div().w_full().min_w_0().flex().items_center().gap(px(6.)).child(file_icon(&path, 13.))
            .child(div().id(("touch", id)).role(Role::Link).aria_label(label.clone()).flex_none().max_w(relative(0.7)).truncate().text_color(c(BLUE)).cursor_pointer().hover(|s| s.underline())
                .tooltip(|w, cx| component::tooltip::Tooltip::new(t("Mở file ở đúng chỗ này")).build(w, cx))
                .on_click(cx.listener(move |this, _, w, cx| { cx.stop_propagation(); this.show_touch(&touch, w, cx) })).child(label))
            .child(faint(path.parent().map(|d| d.display().to_string()).unwrap_or_default()).flex_1())
    }

    /// Thanh trượt mức suy nghĩ: bấm vào một nấc, hoặc giữ chuột và kéo.
    fn effort_slider(&self, cx: &mut Cx) -> impl IntoElement {
        let (all, now) = (self.efforts(), self.effort());
        let (n, at) = (all.len(), all.iter().position(|e| *e == now));
        const STEP: f32 = 15.;
        div().id("effort").role(Role::RadioGroup).aria_label("Effort").relative().flex_none().h(px(18.)).w(px(STEP * n as f32 + 4.)).px(px(2.)).rounded_full().bg(c(0x3a4048)).flex()
            .children(at.map(|a| div().absolute().left_0().top_0().h_full().w(px(STEP * (a + 1) as f32 + 4.)).rounded_full().bg(c(BLUE).opacity(0.7))))
            .children(all.into_iter().enumerate().map(|(i, e)| {
                let (label, drag, on) = (SharedString::from(effort_name(&e)), e.clone(), at == Some(i));
                div().id(("effort", i)).role(Role::RadioButton).aria_label(label.clone()).w(px(STEP)).h_full().flex().items_center().justify_center().cursor_pointer()
                    .tooltip(move |w, cx| component::tooltip::Tooltip::new(label.clone()).build(w, cx))
                    .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); if this.effort() != e { this.set_effort(e.clone(), cx) } }))
                    .on_mouse_move(cx.listener(move |this, m: &MouseMoveEvent, _, cx| if m.dragging() && this.effort() != drag { this.set_effort(drag.clone(), cx) }))
                    .child(if on { div().size(px(15.)).flex_none().rounded_full().bg(rgb(0xffffff)).shadow_sm() } else { div().size(px(4.)).rounded_full().bg(c(INK).opacity(0.35)) })
            }))
    }

    /// Bảng chọn model và mức suy nghĩ, nổi ngay trên ô nhập.
    fn model_menu(&self, cx: &mut Cx) -> Option<AnyElement> {
        let m = self.models_menu.as_ref()?;
        let (all, now) = (self.models(), self.chosen_model());
        let old = all.iter().any(|x| x.old);
        let line = |x: Model, cx: &mut Cx| {
            let (v, on) = (x.value.clone(), x.value == now);
            div().id(SharedString::from(format!("model-{}", x.value))).role(Role::MenuItemRadio).aria_label(x.name.clone()).flex_none().mx(px(6.)).px(px(8.)).py(px(5.)).rounded(px(5.)).flex().items_center().gap(px(8.)).cursor_pointer()
                .when(x.value == m.pick, |d| d.bg(c(SELECT))).hover(|s| s.bg(c(HOVER)))
                .on_click(cx.listener(move |this, _, _, cx| this.accept_model(Some(v.clone()), cx)))
                .child(div().flex_1().min_w_0().child(div().truncate().child(x.name)).child(faint(x.about).text_size(px(12.))))
                .when(on, |d| d.child(icon(I::Check, 15., INK)))
        };
        let (older, main): (Vec<_>, Vec<_>) = all.into_iter().partition(|x| x.old);
        let empty = main.is_empty();
        let effort = !self.efforts().is_empty();
        let more = m.more;
        let mut list = div().id("models").flex_1().min_h_0().overflow_y_scroll().track_scroll(&m.scroll).flex().flex_col().pb(px(4.));
        for x in main { list = list.child(line(x, cx)) }
        if old {
            list = list.child(div().id("models-more").role(Role::Button).aria_label(t("Thêm model")).flex_none().mx(px(6.)).px(px(8.)).h(px(28.)).rounded(px(5.)).flex().items_center().gap(px(6.)).text_color(c(MUT)).cursor_pointer().hover(|s| s.bg(c(HOVER)))
                .on_click(cx.listener(|this, _, _, cx| { if let Some(m) = &mut this.models_menu { m.more = !m.more } cx.notify() }))
                .child(t("Thêm model")).child(icon(if more { I::ChevronUp } else { I::ChevronDown }, 12., MUT)));
        }
        if more { for x in older { list = list.child(line(x, cx)) } }
        // Bấm ra ngoài chỉ để đóng bảng, không kích hoạt thứ nằm dưới con trỏ.
        let menu = div().id("model-menu").role(Role::Menu).aria_label("Model").occlude().w_full().max_w(px(380.)).max_h(px(440.)).flex().flex_col().rounded(px(8.)).bg(c(SIDE)).border_1().border_color(c(0x474d55)).shadow_lg().overflow_hidden()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| { this.models_menu = None; cx.stop_propagation(); cx.notify() }))
            .child(heading("Model"))
            .when(empty, |d| d.child(note(t("Claude Code đang khởi động…"))))
            .child(list)
            .when(effort, |d| d.child(div().flex_none().mx(px(14.)).py(px(9.)).border_t_1().border_color(c(LINE)).flex().items_center().justify_between()
                .child(div().flex().gap(px(5.)).child("Effort").child(div().text_color(c(MUT)).child(format!("({})", effort_name(&self.effort())))))
                .child(self.effort_slider(cx))));
        Some(deferred(div().absolute().left(px(12.)).right(px(12.)).bottom(relative(1.)).pb(px(6.)).child(menu)).with_priority(1).into_any_element())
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
                            .when(*a == Act::Effort && !this.efforts().is_empty(), |d| d.child(this.effort_slider(cx))),
                        Entry::Slash(name, about) => go(line, name.clone().into(), cx).child(div().flex_none().child(format!("/{name}"))).child(faint(about.clone()).flex_1()),
                        Entry::File(f) => go(line, f.clone().into(), cx).child(file_icon(std::path::Path::new(f), 13.)).child(div().min_w_0().truncate().child(f.clone())),
                    })
                }).collect()
            })).track_scroll(&m.scroll).h(px((n as f32 * 26.).min(364.))))
            .into_any_element())
    }

    /// Bảng lịch sử phiên, ngay dưới nút đồng hồ.
    fn past_menu(&self, cx: &mut Cx) -> Option<AnyElement> {
        let m = self.past.as_ref()?;
        let p = self.cur()?;
        let tab = |id: &'static str, name: &'static str, cloud: bool, cx: &mut Cx| {
            let on = m.cloud == cloud;
            div().id(id).role(Role::Tab).aria_label(name).h_full().flex_none().px(px(10.)).flex().items_center().cursor_pointer().relative().text_color(c(if on { INK } else { MUT })).when(on, |d| d.font_weight(FontWeight::SEMIBOLD).child(div().absolute().left_0().right_0().bottom(px(-1.)).h(px(2.)).bg(c(BLUE))))
                .on_click(cx.listener(move |this, _, _, cx| { if let Some(m) = &mut this.past { m.cloud = cloud } cx.notify() })).child(name)
        };
        let bar = div().h(px(38.)).flex_none().flex().items_center().px(px(6.)).border_b_1().border_color(c(LINE)).child(tab("past-local", t("Trên máy"), false, cx)).child(tab("past-cloud", "Cloud", true, cx))
            .when(!m.cloud, |d| d.child(div().flex_1().min_w_0().pl(px(8.)).flex().items_center().child(icon(I::Search, 14., MUT)).child(div().flex_1().min_w_0().child(Input::new(&m.input).appearance(false).bordered(false)))));
        let body = if m.cloud {
            div().flex().flex_col().pb(px(12.)).child(note(t("Phiên chạy trên claude.ai/code. Esu IDE không đọc mã đăng nhập của bạn, nên Claude Code sẽ hiện danh sách trong terminal. Phiên bạn chọn sẽ tải về và có trong mục Trên máy.")))
                .child(div().px(px(14.)).pt(px(4.)).flex().flex_wrap().gap(px(8.))
                    .child(button("past-teleport", t("Chọn phiên trên cloud"), true).on_click(cx.listener(|this, _, w, cx| this.teleport(w, cx))))
                    .child(button("past-web", t("Mở claude.ai/code"), false).on_click(cx.listener(|this, _, w, cx| { this.close_past(w, cx); cx.open_url("https://claude.ai/code") }))))
                .into_any_element()
        } else if m.all.is_none() {
            note(t("Đang đọc…")).py(px(12.)).into_any_element()
        } else {
            let found = m.found(cx);
            let now = std::time::SystemTime::now();
            if found.is_empty() {
                note(if m.all.as_ref().is_some_and(Vec::is_empty) { t("Chưa có phiên Claude nào") } else { t("Không có phiên nào khớp") }).py(px(12.)).into_any_element()
            } else {
                div().id("past-list").min_h_0().overflow_y_scroll().track_scroll(&m.scroll).p(px(6.)).flex().flex_col().children(found.into_iter().enumerate().map(|(i, s)| {
                    // Tab trong IDE này biết rõ hơn file trạng thái: cả việc đã xong mà chưa xem.
                    let state = p.chats().find(|c| c.session.as_ref() == Some(&s.id)).map(|c| (c.working(), c.waiting() || c.unread)).or_else(|| m.live.get(&s.id).map(|w| (true, *w)));
                    let age = short_age(now.duration_since(s.modified).map_or(0, |d| d.as_secs()));
                    let id = s.id.clone();
                    div().id(("past", i)).role(Role::MenuItem).aria_label(s.title.clone()).flex_none().h(px(30.)).px(px(8.)).rounded(px(5.)).flex().items_center().gap(px(8.)).cursor_pointer()
                        .when(i == m.pick, |d| d.bg(c(SELECT))).hover(|s| s.bg(c(HOVER)))
                        .on_click(cx.listener(move |this, _, w, cx| this.add_chat(Some(id.clone()), w, cx)))
                        .when(p.saved.bookmarks.contains(&s.id), |d| d.child(icon(I::BookmarkCheck, 13., MUT)))
                        .child(div().flex_1().min_w_0().truncate().child(s.title))
                        .children(state.and_then(|(a, b)| mark(a, b)))
                        .child(div().flex_none().text_size(px(12.)).text_color(c(MUT)).child(age))
                })).into_any_element()
            }
        };
        let menu = div().id("past-menu").occlude().w_full().max_w(px(420.)).max_h(px(400.)).flex().flex_col().rounded(px(8.)).bg(c(SIDE)).border_1().border_color(c(0x474d55)).shadow_lg().overflow_hidden()
            .on_mouse_down_out(cx.listener(|this, _, w, cx| { this.close_past(w, cx); cx.stop_propagation() }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| { cx.stop_propagation(); this.move_past(-1, cx) }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| { cx.stop_propagation(); this.move_past(1, cx) }))
            .capture_action(cx.listener(|this, _: &Escape, w, cx| { cx.stop_propagation(); this.close_past(w, cx) }))
            .capture_action(cx.listener(|this, _: &Enter, w, cx| { cx.stop_propagation(); this.accept_past(w, cx) }))
            .child(bar).child(body);
        Some(deferred(div().absolute().left(px(10.)).right(px(10.)).top(relative(1.)).pt(px(4.)).flex().justify_end().child(menu)).with_priority(1).into_any_element())
    }

    pub fn chat(&mut self, cx: &mut Cx) -> AnyElement {
        if let Some(p) = self.cur_mut() { p.chat.unread = false }
        let Some(p) = self.cur() else { return div().into_any_element() };
        let ch = &p.chat;
        let account = match (&p.profile, self.account_colour(p)) {
            (Some(a), Some(k)) => div().flex().items_center().gap(px(6.)).child(dot(k)).child(a.name.clone()),
            _ => div().text_color(c(ACC)).child(t("Chọn tài khoản")),
        };
        let marked = self.bookmarked();
        let act = |id: &'static str, i: I, l: &'static str, a: Act, cx: &mut Cx| icon_button(id, i, l).on_click(cx.listener(move |this, _, w, cx| this.act(a, w, cx)));
        let tabs = div().id("chat-tabs").role(Role::TabList).h(px(36.)).flex_none().flex().bg(c(DEEP)).border_b_1().border_color(c(LINE)).overflow_x_scroll().track_scroll(&self.chat_tabs).children(p.chats().enumerate().map(|(i, x)| {
            let (on, name) = (i == p.slot, SharedString::from(name_of_chat(x)));
            div().id(("chat-tab", i)).role(Role::Tab).aria_label(name.clone()).group("chat-tab").h_full().flex_none().max_w(px(200.)).flex().items_center().gap(px(7.)).pl(px(12.)).pr(px(4.)).border_r_1().border_color(c(LINE)).cursor_pointer().relative()
                .when(on, |d| d.child(div().absolute().left_0().right_0().top_0().h(px(2.)).bg(c(ACC))))
                .map(|d| if on { d.bg(c(SIDE)) } else { d.text_color(c(MUT)).hover(|s| s.bg(c(SIDE))) })
                .tooltip({ let name = name.clone(); move |w, cx| component::tooltip::Tooltip::new(name.clone()).build(w, cx) })
                .on_click(cx.listener(move |this, _, w, cx| if this.cur().is_some_and(|p| p.slot != i) { this.show_chat(i, w, cx) }))
                .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, w, cx| this.close_chat(i, w, cx)))
                .children(mark(x.working(), x.waiting() || x.unread))
                .child(div().min_w_0().truncate().child(name))
                .child(icon_button(("chat-close", i), I::X, t("Đóng")).size(px(20.)).on_click(cx.listener(move |this, _, w, cx| { cx.stop_propagation(); this.close_chat(i, w, cx) })))
        }));
        let head = div().relative().h(px(36.)).flex_none().flex().items_center().gap(px(2.)).px(px(12.)).border_b_1().border_color(c(LINE)).child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name_of_chat(ch)))
            .child(div().id("account").role(Role::Button).aria_label(t("Chọn tài khoản Claude")).flex_none().px(px(8.)).h(px(24.)).flex().items_center().rounded(px(5.)).cursor_pointer().hover(|s| s.bg(c(SELECT)))
                .on_click(cx.listener(|this, _, w, cx| this.run(Cmd::Account, w, cx))).child(account))
            .child(div().flex_1())
            .child(act("chat-mark", if marked { I::BookmarkCheck } else { I::Bookmark }, if marked { t("Bỏ đánh dấu phiên này") } else { t("Đánh dấu phiên này") }, Act::Bookmark, cx))
            .child(act("chat-hist", I::RotateCcwClock, t("Lịch sử phiên"), Act::History, cx).when(self.past.is_some(), |d| d.bg(c(SELECT))))
            .child(act("chat-new", I::Plus, t("Phiên mới"), Act::NewTab, cx))
            .children(self.past_menu(cx));
        let mut list = div().id("chat-list").flex_1().min_h_0().overflow_y_scroll().track_scroll(&ch.scroll).p(px(14.)).flex().flex_col().gap(px(12.));
        if ch.items.is_empty() && !ch.busy {
            list = list.child(note(if ch.session.is_some() { t("Phiên trước đã được giữ lại. Câu tiếp theo sẽ nối vào phiên đó.") } else { t("Claude chạy trong thư mục dự án này, bằng tài khoản đã chọn. Mỗi lần cần sửa file hay chạy lệnh, Claude sẽ hỏi bạn ở đây.") }).px(px(0.)));
        }
        for (i, x) in ch.items.iter().enumerate() {
            list = list.child(self.chat_item(i, x, ch.busy, cx));
        }
        if !ch.delta.is_empty() {
            list = list.child(step(MUT, false).child(div().flex_1().min_w_0().child(TextView::markdown("md-live", ch.delta.clone()).on_link_click(crate::view::link(cx)))));
        }
        if ch.busy && !ch.items.iter().any(Item::waiting) {
            let time = ch.since.map(|s| clock(s.elapsed().as_secs())).unwrap_or_default();
            list = list.child(step(ACC, false).child(div().font_weight(FontWeight::SEMIBOLD).child(t("Claude đang làm việc…"))).child(faint(time).text_size(px(12.))));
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
        let on = self.hint.on;
        let hint = tinted_button("c-hint", I::Sparkles, t("Nhắc phần tiếp theo của prompt bằng AI. Bấm để bật hoặc tắt."), if on { ACC } else { MUT }).role(Role::Switch).when(on, |d| d.bg(c(SELECT)))
            .on_click(cx.listener(|this, _, w, cx| { this.toggle_hint(cx); this.chat_input.update(cx, |i, cx| i.focus(w, cx)) }));
        let (room, line) = (self.ghost_room(cx), self.chat_input.read(cx).line_height().unwrap_or(px(20.)));
        let bar = div().flex().items_center().gap(px(2.))
            .child(act("c-attach", I::Plus, t("Đính kèm file"), Act::Attach, cx))
            .child(icon_button("c-menu", I::SquareSlash, t("Mọi lệnh")).on_click(cx.listener(|this, _, w, cx| {
                if this.menu.take().is_none() { this.show_menu(None, "", cx) }
                this.chat_input.update(cx, |i, cx| i.focus(w, cx));
                cx.notify();
            })))
            .child(act("c-agents", I::Bot, t("Giao việc cho agent"), Act::Agents, cx))
            .child(hint)
            .children(pct.map(|n| word("c-ctx", format!("{n:.0}%"), t("Đã dùng bao nhiêu chỗ nhớ của phiên")).when(n >= 80., |d| d.text_color(c(RED))).on_click(cx.listener(|this, _, w, cx| this.show_context(w, cx)))))
            .child(div().flex_1().min_w(px(4.)))
            .child(word("c-model", if effort.is_empty() { model } else { format!("{model} {}", effort_name(&effort)) }, t("Đổi model")).when(self.models_menu.is_some(), |d| d.bg(c(SELECT)).text_color(c(INK))).on_click(cx.listener(|this, _, w, cx| this.act(Act::Model, w, cx))))
            .child(word("c-mode", mode.map_or(self.mode().to_string(), |m| t(m.1).into()), t("Chế độ quyền, đổi nhanh bằng ⇧Tab")).text_color(c(if self.mode() == "default" { MUT } else { ACC })).on_click(cx.listener(|this, _, w, cx| this.act(Act::Mode, w, cx))))
            .when(ch.busy, |d| d.child(button("chat-stop", t("Dừng"), false).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::StopClaude, w, cx)))))
            .when(!ch.busy, |d| d.child(button("chat-send", t("Gửi"), true).on_click(cx.listener(|this, _, w, cx| this.send_chat(w, cx)))));
        div().id("claude").size_full().flex().flex_col().bg(c(SIDE)).border_l_1().border_color(c(LINE)).child(tabs).child(head).map(|d| match self.agent_page(cx) { Some(a) => d.child(a), None => d.child(list) }).children(self.agent_list(cx)).children(self.chat_menu(cx))
            .on_drop(cx.listener(|this, p: &ExternalPaths, w, cx| this.attach_files(p.paths(), w, cx)))
            .child(div().relative().flex_none().p(px(12.)).border_t_1().border_color(c(LINE)).flex().flex_col().gap(px(8.))
                .capture_action(cx.listener(|this, _: &MoveUp, _, cx| if this.models_menu.is_some() { cx.stop_propagation(); this.move_model(-1, cx) }))
                .capture_action(cx.listener(|this, _: &MoveDown, _, cx| if this.models_menu.is_some() { cx.stop_propagation(); this.move_model(1, cx) }))
                .capture_action(cx.listener(|this, _: &Escape, _, cx| if this.models_menu.take().is_some() { cx.stop_propagation(); cx.notify() }))
                .capture_action(cx.listener(|this, _: &MoveUp, _, cx| if this.menu.is_some() { cx.stop_propagation(); this.move_menu(-1, cx) }))
                .capture_action(cx.listener(|this, _: &MoveDown, _, cx| if this.menu.is_some() { cx.stop_propagation(); this.move_menu(1, cx) }))
                .capture_action(cx.listener(|this, _: &IndentInline, w, cx| if this.menu.is_some() { cx.stop_propagation(); this.accept_menu(w, cx) } else if this.take_hint(false, w, cx) { cx.stop_propagation() }))
                .capture_action(cx.listener(|this, _: &MoveToNextWord, w, cx| if this.take_hint(true, w, cx) { cx.stop_propagation() }))
                .capture_action(cx.listener(|this, _: &OutdentInline, _, cx| { cx.stop_propagation(); this.next_mode(cx) }))
                .capture_action(cx.listener(|this, _: &Escape, _, cx| if this.menu.take().is_some() { cx.stop_propagation(); cx.notify() } else if this.drop_ghost(cx) { cx.stop_propagation() }))
                .capture_action(cx.listener(|this, _: &Paste, w, cx| if this.paste(w, cx) { cx.stop_propagation() }))
                .capture_action(cx.listener(|this, _: &Enter, w, cx| {
                    if this.models_menu.is_some() {
                        cx.stop_propagation();
                        return this.accept_model(None, cx);
                    }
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
                .child(chips).children(queue).child(div().relative().text_sm().child(Textarea::new(&self.chat_input).when(room > 0, |d| d.pb(line * room as f32 + px(8.)))).children(self.ghost_layer(cx))).child(bar).children(self.model_menu(cx)))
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
