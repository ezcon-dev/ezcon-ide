//! Các agent mà Claude sinh ra trong một phiên: danh sách, việc đang làm, và từng bước của mỗi agent.
use crate::app::*;
use crate::chat_view::{clock, name_of_chat, step};
use crate::i18n::{t, tr};
use crate::project::*;
use crate::ui::*;
use crate::view::{Cx, faint};
use esu_core::agent::{Event, Task, TaskState};
use esu_core::sessions::{self, Spawned};
use gpui_kit::assets::IconName as I;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::json;
use std::time::{Duration, Instant};

/// Số bước giữ trong RAM cho mỗi agent; bản đầy đủ nằm trong lịch sử của Claude Code.
const KEEP: usize = 200;

pub struct Sub {
    pub task: Task,
    pub state: TaskState,
    pub since: Instant,
    /// Có khi đã xong.
    pub took: Option<Duration>,
    /// Việc đang làm, một dòng.
    pub now: String,
    pub tools: usize,
    pub items: Vec<Item>,
}

impl Sub {
    pub fn running(&self) -> bool {
        self.state == TaskState::Running
    }

    pub fn name(&self) -> String {
        if self.task.about.is_empty() { self.task.kind.clone() } else { self.task.about.clone() }
    }

    fn time(&self) -> String {
        clock(self.took.unwrap_or_else(|| self.since.elapsed()).as_secs())
    }

    pub fn set(&mut self, state: TaskState) {
        // Xong được báo hai lần; lần sau không được tính thêm giờ.
        if self.state != state {
            self.took = (state != TaskState::Running).then(|| self.since.elapsed());
            self.state = state;
        }
    }
}

impl From<Spawned> for Sub {
    fn from(s: Spawned) -> Self {
        Self { task: s.task, state: s.state, since: Instant::now(), took: Some(s.took), now: String::new(), tools: 0, items: vec![] }
    }
}

impl Chat {
    /// Nhận sự kiện của agent; trả lại sự kiện nếu nó thuộc hội thoại chính.
    pub fn on_sub(&mut self, e: Event) -> Option<Event> {
        match e {
            Event::Task(task) => {
                // Mở ra và để yên tới câu hỏi sau, trừ khi người dùng tự gập.
                self.subs_open.get_or_insert(true);
                self.list_scroll.scroll_to_bottom();
                match self.subs.iter_mut().find(|s| s.task.id == task.id) {
                // Claude gọi tiếp agent cũ.
                Some(s) => (s.state, s.took, s.since, s.task.call) = (TaskState::Running, None, Instant::now(), task.call),
                None => self.subs.push(Sub { task, state: TaskState::Running, since: Instant::now(), took: None, now: String::new(), tools: 0, items: vec![] }),
                }
            }
            Event::TaskNow { id, text } => if let Some(s) = self.subs.iter_mut().find(|s| s.task.id == id) { s.now = text },
            Event::TaskState { id, state } => {
                if let Some(s) = self.subs.iter_mut().find(|s| s.task.id == id) { s.set(state) }
                // Agent dừng rồi thì không còn gì để cho phép.
                if state != TaskState::Running {
                    for i in &mut self.items {
                        if let Item::Permission { agent, answer: a @ None, .. } = i && *agent == id { *a = Some(false) }
                    }
                }
            }
            Event::Sub { id, call, events } => {
                let Some(s) = self.subs.iter_mut().rev().find(|s| if id.is_empty() { s.task.call == call } else { s.task.id == id }) else { return None };
                for e in events {
                    s.tools += usize::from(matches!(e, Event::Tool { .. }));
                    crate::chat::add_item(&mut s.items, e);
                }
                if s.items.len() > KEEP { s.items.drain(..KEEP / 4); }
                if self.viewing.as_ref() == Some(&s.task.id) { self.sub_scroll.scroll_to_bottom() }
            }
            e => return Some(e),
        }
        None
    }

    fn parents(&self) -> Vec<Option<usize>> {
        parents(&self.subs.iter().map(|s| (s.task.id.as_str(), s.task.parent.as_str())).collect::<Vec<_>>())
    }

    /// Agent này đang chờ người dùng cho phép.
    fn asks(&self, id: &str) -> bool {
        self.items.iter().any(|i| matches!(i, Item::Permission { agent, answer: None, .. } if agent == id))
    }

    /// Các bước đang hiện: của agent đang xem, hoặc hội thoại chính.
    pub fn shown_items(&mut self) -> &mut Vec<Item> {
        match self.viewing.as_ref().and_then(|v| self.subs.iter_mut().find(|s| s.task.id == *v)) { Some(s) => &mut s.items, None => &mut self.items }
    }

    pub fn viewed(&self) -> Option<&Sub> {
        self.viewing.as_ref().and_then(|v| self.subs.iter().find(|s| s.task.id == *v))
    }
}

fn state_mark(s: TaskState) -> AnyElement {
    match s {
        TaskState::Running => div().flex_none().size(px(9.)).rounded_full().border_2().border_color(c(ACC)).into_any_element(),
        TaskState::Done => dot(GRN).into_any_element(),
        TaskState::Failed => dot(RED).into_any_element(),
        TaskState::Stopped => dot(MUT).into_any_element(),
    }
}

fn state_name(s: TaskState) -> &'static str {
    match s { TaskState::Running => t("đang chạy"), TaskState::Done => t("xong"), TaskState::Failed => t("lỗi"), TaskState::Stopped => t("đã dừng") }
}

/// Ô rộng nhất và hẹp nhất; hẹp hơn nữa thì cuộn ngang.
const NODE_W: (f32, f32) = (150., 250.);
const GAP_X: f32 = 44.;
const GAP_Y: f32 = 12.;
const PAD: f32 = 24.;

/// Vị trí của agent cha; `None` là Claude. Chỉ nhận cha đứng trước con, nên không bao giờ thành vòng.
fn parents(all: &[(&str, &str)]) -> Vec<Option<usize>> {
    all.iter().enumerate().map(|(i, (_, up))| if up.is_empty() { None } else { all[..i].iter().position(|(id, _)| id == up) }).collect()
}

/// Thứ tự hiện trong danh sách kèm độ sâu: cha rồi tới các con của nó.
fn tree(up: &[Option<usize>]) -> Vec<(usize, usize)> {
    fn go(at: Option<usize>, depth: usize, up: &[Option<usize>], out: &mut Vec<(usize, usize)>) {
        for i in (0..up.len()).filter(|&i| up[i] == at) {
            out.push((i, depth));
            go(Some(i), depth + 1, up, out);
        }
    }
    let mut out = vec![];
    go(None, 0, up, &mut out);
    out
}

/// Xếp cây: mỗi agent không có con chiếm một hàng, cha nằm giữa các con.
/// Trả về (cột, hàng) của Claude rồi của từng agent, và tổng số hàng.
fn place(up: &[Option<usize>]) -> (Vec<(usize, f32)>, f32) {
    fn go(i: usize, column: usize, kids: &[Vec<usize>], out: &mut [(usize, f32)], rows: &mut f32) {
        for &k in &kids[i] { go(k, column + 1, kids, out, rows) }
        let row = match (kids[i].first(), kids[i].last()) {
            (Some(&a), Some(&b)) => (out[a].1 + out[b].1) / 2.,
            _ => { *rows += 1.; *rows - 1. }
        };
        out[i] = (column, row);
    }
    let mut kids = vec![vec![]; up.len() + 1];
    for (i, u) in up.iter().enumerate() { kids[u.map_or(0, |x| x + 1)].push(i + 1) }
    let (mut out, mut rows) = (vec![(0, 0.); up.len() + 1], 0.);
    go(0, 0, &kids, &mut out, &mut rows);
    (out, rows)
}

impl Esu {
    pub fn view_agent(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        let ch = &mut p.chat;
        let Some(s) = ch.subs.iter().find(|s| s.task.id == id) else { return };
        ch.viewing = Some(id.clone());
        ch.sub_scroll.scroll_to_bottom();
        // Agent của phiên mở lại: đọc các bước khi cần xem.
        if s.items.is_empty() && !s.running() && let (Some(session), Some(a)) = (ch.session.clone(), p.profile.clone()) {
            let (root, id2, at) = (p.root.clone(), id.clone(), p.id);
            self.background(at, cx, move || sessions::agent_log(&a, &root, &session, &id2, KEEP), move |this, ix, all, _| {
                let Some(s) = this.projects[ix].chats_mut().flat_map(|c| &mut c.subs).find(|s| s.task.id == id && s.items.is_empty()) else { return };
                s.tools = all.iter().filter(|e| matches!(e, Event::Tool { .. })).count();
                all.into_iter().for_each(|e| crate::chat::add_item(&mut s.items, e));
            });
        }
        cx.notify();
    }

    pub fn leave_agent(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.cur_mut() { p.chat.viewing = None }
        cx.notify();
    }

    fn stop_agent(&mut self, id: &str, cx: &mut Context<Self>) {
        self.control("stop-task", json!({"subtype":"stop_task","task_id":id}), cx);
    }

    /// Danh sách agent, nằm ngay trên ô nhập.
    pub fn agent_list(&self, cx: &mut Cx) -> Option<AnyElement> {
        let ch = &self.cur()?.chat;
        if ch.subs.is_empty() { return None }
        let live = ch.subs.iter().filter(|s| s.running()).count();
        let open = ch.subs_open.unwrap_or(live > 0);
        let label = SharedString::from(if live > 0 { tr!("AGENT ({}), {live} đang chạy", ch.subs.len()) } else { format!("AGENT ({})", ch.subs.len()) });
        let head = div().id("agents-fold").role(Role::Button).aria_label(label.clone()).h(px(28.)).flex_none().px(px(12.)).flex().items_center().gap(px(5.)).cursor_pointer().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(c(MUT)).hover(|s| s.text_color(c(INK)))
            .on_click(cx.listener(move |this, _, _, cx| { if let Some(p) = this.cur_mut() { p.chat.subs_open = Some(!open); p.chat.list_scroll.scroll_to_bottom() } cx.notify() }))
            .child(icon(if open { I::ChevronDown } else { I::ChevronRight }, 12., MUT)).child(icon(I::Bot, 13., if live > 0 { ACC } else { MUT })).child(div().flex_1().child(label))
            .child(icon_button("agent-graph", I::Network, t("Xem sơ đồ agent")).size(px(22.)).on_click(cx.listener(|this, _, w, cx| { cx.stop_propagation(); this.page(Page::Agents, w, cx) })));
        // Con nằm ngay dưới cha, theo thứ tự sinh ra. Không xếp theo trạng thái: hàng nhảy chỗ thì dễ bấm nhầm nút dừng của agent khác.
        let order = tree(&ch.parents());
        let rows = order[order.len().saturating_sub(100)..].iter().map(|&(i, depth)| (i, depth, &ch.subs[i])).map(|(i, depth, s)| {
            let (id, stop) = (s.task.id.clone(), s.task.id.clone());
            let (name, asks) = (s.name(), ch.asks(&s.task.id));
            let mut more = vec![s.task.kind.clone()];
            if asks { more.push(t("chờ bạn cho phép").into()) } else if !s.running() { more.push(state_name(s.state).into()) }
            if s.tools > 0 { more.push(tr!("{} bước", s.tools)) }
            // Để cuối: dòng này dài, bị cắt cũng không mất số bước.
            if s.running() && !asks && !s.now.is_empty() { more.push(s.now.clone()) }
            div().id(("agent", i)).role(Role::ListItem).aria_label(name.clone()).flex_none().px(px(12.)).py(px(5.)).pl(px(12. + 14. * depth.min(4) as f32)).flex().items_center().gap(px(9.)).cursor_pointer().hover(|s| s.bg(c(HOVER)))
                .when(ch.viewing.as_ref() == Some(&s.task.id), |d| d.bg(c(SELECT)))
                .on_click(cx.listener(move |this, _, _, cx| this.view_agent(id.clone(), cx)))
                .child(if asks { dot(ACC).into_any_element() } else { state_mark(s.state) })
                .child(div().flex_1().min_w_0().child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(name)).child(faint(more.join(" · "))))
                .child(faint(s.time()).flex_none())
                .when(s.running(), |d| d.child(icon_button(("agent-stop", i), I::CircleStop, t("Dừng agent này")).size(px(22.)).on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.stop_agent(&stop, cx) }))))
        }).collect::<Vec<_>>();
        Some(div().flex_none().flex().flex_col().border_t_1().border_color(c(LINE)).child(head)
            .when(open, |d| d.child(div().id("agents").max_h(px(220.)).overflow_y_scroll().track_scroll(&ch.list_scroll).pb(px(4.)).flex().flex_col().children(rows)))
            .into_any_element())
    }

    /// Sơ đồ: Claude ở bên trái, agent nào do ai sinh ra thì nối từ người đó.
    pub fn agent_graph(&self, width: f32, cx: &mut Cx) -> AnyElement {
        let Some(p) = self.cur() else { return div().into_any_element() };
        let ch = &p.chat;
        let live = ch.subs.iter().filter(|s| s.running()).count();
        let count = if live > 0 { tr!("AGENT ({}), {live} đang chạy", ch.subs.len()) } else { format!("AGENT ({})", ch.subs.len()) };
        let head = div().flex_none().h(px(40.)).px(px(16.)).flex().items_center().gap(px(10.)).border_b_1().border_color(c(LINE))
            .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name_of_chat(ch))).child(faint(count).flex_none());
        let page = div().size_full().flex().flex_col().bg(c(BG)).child(head);
        if ch.subs.is_empty() {
            return page.child(note(t("Phiên này chưa có agent nào. Khi Claude sinh agent, chúng sẽ hiện ở đây."))).into_any_element();
        }
        let up = ch.parents();
        let (spots, rows) = place(&up);
        let columns = spots.iter().map(|s| s.0).max().unwrap_or(0) as f32 + 1.;
        let wide = ((width - PAD * 2. + GAP_X) / columns - GAP_X).clamp(NODE_W.0, NODE_W.1);
        // Ô hẹp thì tên xuống hai dòng.
        let (tall, names) = if wide < 210. { (70., 2) } else { (52., 1) };
        // Ô 0 là Claude, ô i + 1 là agent thứ i.
        let at = |i: usize| (PAD + spots[i].0 as f32 * (wide + GAP_X), PAD + spots[i].1 * (tall + GAP_Y));
        let (w, h) = (PAD * 2. + columns * (wide + GAP_X) - GAP_X, PAD * 2. + rows * (tall + GAP_Y) - GAP_Y);
        let mut lines: Vec<_> = up.iter().enumerate().map(|(i, from)| {
            let (a, b, s) = (at(from.map_or(0, |x| x + 1)), at(i + 1), &ch.subs[i]);
            let colour = match s.state { _ if ch.asks(&s.task.id) => ACC, TaskState::Running => ACC, TaskState::Done => GRN, TaskState::Failed => RED, TaskState::Stopped => MUT };
            ((a.0 + wide, a.1 + tall / 2.), (b.0, b.1 + tall / 2.), c(colour).opacity(if s.running() { 1. } else { 0.45 }), s.running())
        }).collect();
        // Đường đang chạy vẽ sau để không bị che.
        lines.sort_by_key(|l| l.3);
        let edges = canvas(|_, _, _| (), move |b, _, window, _| for (from, to, colour, live) in &lines {
            let at = |x: f32, y: f32| point(b.origin.x + px(x), b.origin.y + px(y));
            let mid = (from.0 + to.0) / 2.;
            let mut p = PathBuilder::stroke(px(if *live { 2.5 } else { 1.5 }));
            p.move_to(at(from.0, from.1));
            p.cubic_bezier_to(at(to.0, to.1), at(mid, from.1), at(mid, to.1));
            if let Ok(p) = p.build() { window.paint_path(p, *colour) }
        }).absolute().size_full();

        let node = |i: usize, on: bool, edge: u32| {
            let (x, y) = at(i);
            div().id(("node", i)).role(Role::Button).absolute().left(px(x)).top(px(y)).w(px(wide)).h(px(tall)).px(px(12.)).flex().items_center().gap(px(9.)).rounded(px(8.)).border_1().border_color(c(edge)).bg(c(if on { SELECT } else { SIDE })).cursor_pointer().hover(|s| s.bg(c(HOVER)))
        };
        let text = |name: String, more: String| div().flex_1().min_w_0().child(div().line_clamp(names).text_ellipsis().line_height(px(18.)).font_weight(FontWeight::SEMIBOLD).child(name)).child(faint(more));
        let state = if ch.waiting() { t("chờ bạn trả lời") } else if ch.busy { t("đang chạy") } else if live > 0 { t("đang chờ agent") } else { t("đang rảnh") };
        let root = node(0, ch.viewing.is_none(), if ch.busy { ACC } else { LINE }).aria_label("Claude").child(icon(I::Bot, 18., ACC)).child(text("Claude".into(), format!("{state} · {}", t("hội thoại chính"))))
            .on_click(cx.listener(|this, _, _, cx| { this.chat_open = true; this.leave_agent(cx) }));
        let nodes = ch.subs.iter().enumerate().map(|(i, s)| {
            let (id, asks) = (s.task.id.clone(), ch.asks(&s.task.id));
            let mut more = vec![if asks { t("chờ bạn cho phép") } else { state_name(s.state) }.into(), s.time(), s.task.kind.clone()];
            if s.tools > 0 { more.push(tr!("{} bước", s.tools)) }
            let edge = match s.state { TaskState::Running => ACC, TaskState::Failed => RED, _ => LINE };
            node(i + 1, ch.viewing.as_ref() == Some(&s.task.id), edge).aria_label(s.name())
                .tooltip({ let all = SharedString::from(format!("{}\n{}", s.name(), more.join(" · "))); move |w, cx| component::tooltip::Tooltip::new(all.clone()).build(w, cx) })
                .child(if asks { dot(ACC).into_any_element() } else { state_mark(s.state) }).child(text(s.name(), more.join(" · ")))
                .on_click(cx.listener(move |this, _, _, cx| { this.chat_open = true; this.view_agent(id.clone(), cx) }))
        }).collect::<Vec<_>>();
        page.child(div().id("agent-graph-page").flex_1().min_h_0().overflow_scroll().child(div().relative().flex_none().w(px(w)).h(px(h)).child(edges).child(root).children(nodes))).into_any_element()
    }

    /// Từng bước của agent đang xem, thay chỗ hội thoại chính.
    pub fn agent_page(&self, cx: &mut Cx) -> Option<AnyElement> {
        let ch = &self.cur()?.chat;
        let s = ch.viewed()?;
        let head = div().flex_none().px(px(8.)).py(px(6.)).flex().items_center().gap(px(8.)).border_b_1().border_color(c(LINE))
            .child(icon_button("agent-back", I::ArrowLeft, t("Về hội thoại chính")).on_click(cx.listener(|this, _, _, cx| this.leave_agent(cx))))
            .child(state_mark(s.state))
            .child(div().flex_1().min_w_0().child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(s.name()))
                .child(faint(format!("{} · {} · {} · {}", s.task.kind, state_name(s.state), s.time(), tr!("{} bước", s.tools)))));
        let mut list = div().id("agent-steps").flex_1().min_h_0().overflow_y_scroll().track_scroll(&ch.sub_scroll).p(px(14.)).flex().flex_col().gap(px(12.));
        if s.items.is_empty() {
            list = list.child(note(if s.running() { t("Agent đang bắt đầu…") } else { t("Không có bước nào được lưu.") }).px(px(0.)));
        }
        for (i, x) in s.items.iter().enumerate() {
            list = list.child(self.chat_item(i, x, s.running(), cx));
        }
        if s.running() {
            list = list.child(step(ACC, false).child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(if s.now.is_empty() { t("Agent đang làm việc…").to_string() } else { s.now.clone() })));
        }
        // Câu hỏi và thẻ xin quyền nằm ở hội thoại chính, không được để khuất.
        let ask = ch.waiting().then(|| div().flex_none().px(px(12.)).py(px(8.)).border_t_1().border_color(c(LINE)).flex().items_center().gap(px(8.)).child(dot(ACC)).child(div().flex_1().child(t("Claude đang chờ bạn trả lời")))
            .child(button("agent-ask", t("Xem"), true).on_click(cx.listener(|this, _, _, cx| this.leave_agent(cx)))));
        Some(div().flex_1().min_h_0().flex().flex_col().child(head).child(list).children(ask).into_any_element())
    }
}

#[cfg(test)]
mod tests {
    use super::{parents, place, tree};

    #[test]
    fn graph_follows_who_spawned_whom() {
        // Cha không có trong danh sách, hoặc đứng sau con, thì nối thẳng vào Claude.
        let up = parents(&[("a", ""), ("b", "a"), ("c", ""), ("d", "a"), ("e", "mất"), ("f", "g"), ("g", "f")]);
        assert_eq!(up, [None, Some(0), None, Some(0), None, None, Some(5)]);
        let (at, rows) = place(&up[..4]);
        assert_eq!(rows, 3.);
        assert_eq!(at, [(0, 1.25), (1, 0.5), (2, 0.), (1, 2.), (2, 1.)]);
        assert_eq!(tree(&up[..4]), [(0, 0), (1, 1), (3, 1), (2, 0)]);
        assert_eq!(place(&[]), (vec![(0, 0.)], 1.));
    }
}
