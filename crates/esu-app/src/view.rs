//! Vẽ cửa sổ theo bố cục mockup: cột dự án, thanh công cụ, thanh bên, editor,
//! bảng dưới, Claude Code, thanh trạng thái.
use crate::app::*;
use crate::i18n::{t, tr};
use crate::project::*;
use crate::file_icon::{file_icon, folder_icon};
use crate::ui::*;
use esu_core::governor::State;
use esu_core::codescan::Kind;
use esu_core::malware::Scope;
use esu_core::security::{Finding, Level};
use esu_core::store::View;
use esu_core::{files, git};
use gpui_kit::assets::IconName as I;
use gpui_kit::component::TitleBar;
use gpui_kit::component::input::{Editor, IndentInline, Input};
use crate::file_menu::OnFile;
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};

pub type Cx<'a> = Context<'a, Esu>;

fn pulse_name(p: Pulse) -> Option<&'static str> {
    Some(match p {
        Pulse::Waiting => t("Claude đang chờ bạn"),
        Pulse::Working => t("Claude đang làm"),
        Pulse::News => t("Có thay đổi mới"),
        Pulse::Still => return None,
    })
}

fn level(l: Level) -> (&'static str, u32) {
    match l {
        Level::Critical => (t("Nghiêm trọng"), RED),
        Level::High => (t("Cao"), ACC),
        Level::Medium => (t("Trung bình"), YEL),
        Level::Low => (t("Thấp"), BLUE),
        Level::Unknown => (t("Chưa rõ"), MUT),
    }
}

pub fn change_colour(c: &git::Change) -> (char, u32) {
    match if c.work == '.' { c.index } else { c.work } {
        '?' | 'A' => ('U', GRN),
        'D' => ('D', RED),
        'U' => ('!', RED),
        'R' => ('R', BLUE),
        x => (x, YEL),
    }
}

pub fn row(id: impl Into<ElementId>, on: bool) -> Stateful<Div> {
    div().id(id).h(px(24.)).w_full().flex().items_center().gap(px(6.)).px(px(12.)).cursor_pointer().when(on, |d| d.bg(c(SELECT))).hover(|s| s.bg(c(HOVER)))
}

pub fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn dir_of(p: &Path) -> String {
    p.parent().map(|d| d.display().to_string()).unwrap_or_default()
}

pub fn faint(t: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().text_size(px(11.)).text_color(c(MUT)).child(t.into())
}

/// Bấm link trong phần chữ Markdown.
pub fn link(cx: &mut Cx) -> impl Fn(&SharedString, &ClickEvent, &mut Window, &mut App) + Send + Sync + 'static {
    let esu = cx.weak_entity();
    move |url, e, window, cx| { let out = e.modifiers().secondary(cx); let _ = esu.update(cx, |this, cx| this.browse(url, out, window, cx)); }
}

/// Đường dẫn trên đầu khung; nút của khung nằm ở bên phải.
fn crumbs(p: &Project, path: &Path) -> Div {
    let text = p.rel(path).components().map(|x| x.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("  ›  ");
    div().h(px(24.)).flex_none().flex().items_center().px(px(14.)).gap(px(5.)).text_size(px(12.)).text_color(c(MUT)).child(file_icon(path, 13.)).child(div().flex_1().min_w_0().truncate().child(text))
}

/// Bề rộng cột dự án và thanh công cụ.
const RAIL: f32 = 68. + 48.;

/// Đường chia khung đang được kéo.
#[derive(Clone, Copy)]
enum Split {
    Side,
    Chat,
    Panel,
}

impl Render for Split {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn split(id: &'static str, s: Split) -> impl IntoElement {
    div().id(id).flex_none().bg(c(LINE)).hover(|s| s.bg(c(ACC)))
        .map(|d| if matches!(s, Split::Panel) { d.w_full().h(px(3.)).cursor_row_resize() } else { d.h_full().w(px(3.)).cursor_col_resize() })
        .on_drag(s, |s, _, _, cx| cx.new(|_| *s))
}

impl Render for Esu {
    fn render(&mut self, window: &mut Window, cx: &mut Cx) -> impl IntoElement {
        self.place_webs(window, cx);
        // Cửa sổ nhỏ lại thì các khung phụ nhường chỗ, editor luôn còn chỗ để gõ.
        let (w, h) = (f32::from(window.viewport_size().width) - RAIL, f32::from(window.viewport_size().height));
        let side_w = if self.side_open { self.layout.side.clamp(180., 560.) } else { 0. };
        let chat_w = self.layout.chat.min(w - side_w - 260.).max(280.);
        let panel_h = self.layout.panel.min(h - 260.).max(100.);
        let main = div().size_full().flex().flex_col().child(div().flex_1().min_h_0().child(self.editor_area(window, cx)))
            .when(self.panel_open, |d| d.child(split("split-panel", Split::Panel)).child(div().h(px(panel_h)).flex_none().child(self.bottom(cx))));
        div()
            .id("esu")
            .size_full()
            .flex()
            .flex_col()
            .bg(c(BG))
            .text_color(c(INK))
            .text_size(px(13.))
            .track_focus(&self.focus)
            .key_context("Esu")
            .on_action(cx.listener(|this, a: &Do, window, cx| {
                // Escape chỉ là của IDE khi bảng chọn đang mở.
                if a.0 == Cmd::Dismiss && this.palette.is_none() && this.menu.is_none() && !this.about {
                    cx.propagate();
                } else {
                    this.run(a.0, window, cx);
                }
            }))
            .on_action(|_: &crate::menus::Minimize, w, _| w.minimize_window())
            .on_action(|_: &crate::menus::Zoom, w, _| w.zoom_window())
            .on_action(|_: &crate::menus::FullScreen, w, _| w.toggle_fullscreen())
            .on_action(cx.listener(|this, a: &Switch, window, cx| this.activate(a.0, window, cx)))
            .capture_any_mouse_down(cx.listener(|this, _, _, _| if this.cover == 1 { this.cover = 2 }))
            .capture_any_mouse_up(cx.listener(|this, _, _, cx| if this.cover == 2 { this.cover = 0; cx.notify() }))
            .capture_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| if this.cover > 0 && !matches!(e.keystroke.key.as_str(), "up" | "down" | "left" | "right" | "home" | "end") { this.cover = 0; cx.notify() }))
            .child(self.title(cx))
            .child(
                div().flex_1().min_h_0().flex()
                    .on_drag_move(cx.listener(|this, e: &DragMoveEvent<Split>, window, cx| {
                        let (at, size) = (e.event.position, window.viewport_size());
                        match e.drag(cx) {
                            Split::Side => this.layout.side = (f32::from(at.x) - RAIL).clamp(180., 560.),
                            Split::Chat => this.layout.chat = f32::from(size.width - at.x).clamp(280., 1000.),
                            Split::Panel => this.layout.panel = (f32::from(size.height - at.y) - 28.).clamp(100., 1000.),
                        }
                        cx.notify();
                    }))
                    .child(self.rail(cx)).child(self.activity(cx))
                    .when(self.side_open, |d| d.child(div().w(px(side_w)).h_full().flex_none().child(self.sidebar(cx))).child(split("split-side", Split::Side)))
                    .child(div().flex_1().min_w_0().h_full().child(main))
                    .when(self.chat_open, |d| d.child(split("split-chat", Split::Chat)).child(div().w(px(chat_w)).h_full().flex_none().child(self.chat(cx)))),
            )
            .child(self.status(cx))
            .children(self.update_card(cx))
            .children(self.palette(cx))
            .children(self.about_box(cx))
    }
}

impl Esu {
    /// Khung trang web nằm đè lên mọi thứ của GPUI: chỉ hiện ở tab đang xem và khi không có gì phủ lên.
    fn place_webs(&self, window: &Window, cx: &mut Cx) {
        let free = self.palette.is_none() && !self.about && self.cover == 0 && !window.has_active_prompt();
        for (i, p) in self.projects.iter().enumerate() {
            let at = p.main_ix();
            for (k, t) in p.tabs.iter().enumerate() {
                if let Tab::Web(w) = t { w.clone().update(cx, |w, cx| w.show(free && i == self.active && k == at, cx)) }
                if let Tab::Sim(s) = t { s.clone().update(cx, |s, cx| s.show(i == self.active && k == at, cx)) }
            }
        }
    }

    fn title(&self, cx: &mut Cx) -> impl IntoElement {
        let p = self.cur();
        TitleBar::new().h(px(40.)).child(
            div().flex().flex_1().items_center().justify_between().pr(px(10.))
                .child(match &self.menu_bar {
                    Some(b) => div().flex_none().on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| { this.cover = 1; cx.notify(); cx.stop_propagation() })).child(b.clone()),
                    None => div().w(px(180.)).text_color(c(MUT)).truncate().child(p.map(|p| p.name.clone()).unwrap_or_else(|| "Esu IDE".into())),
                })
                .child(
                    div().id("search-box").role(Role::Button).aria_label(t("Mở nhanh file")).w(px(420.)).h(px(26.)).flex().items_center().justify_center().gap(px(8.))
                        .rounded(px(6.)).bg(c(SIDE)).border_1().border_color(c(LINE)).text_color(c(MUT)).text_size(px(12.)).cursor_pointer()
                        .hover(|s| s.bg(c(HOVER)))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(|this, _, w, cx| this.run(Cmd::QuickOpen, w, cx)))
                        .child(icon(I::Search, 13., MUT)).child(keys(t("Tìm file hoặc gõ ⇧⌘P để chạy lệnh"))),
                )
                .child(
                    div().w(px(180.)).flex().justify_end().gap(px(4.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(icon_button("t-side", I::PanelLeft, t("Ẩn/hiện thanh bên")).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::ToggleSide, w, cx))))
                        .child(icon_button("t-panel", I::PanelBottom, t("Ẩn/hiện bảng dưới")).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::TogglePanel, w, cx))))
                        .child(icon_button("t-chat", I::PanelRight, t("Ẩn/hiện Claude Code")).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::ToggleChat, w, cx)))),
                ),
        )
    }

    pub fn account_colour(&self, p: &Project) -> Option<u32> {
        let a = p.profile.as_ref()?;
        Some(account_colour(self.profiles.iter().position(|x| x == a).unwrap_or(5)))
    }

    fn rail(&self, cx: &mut Cx) -> impl IntoElement {
        div().id("rail").w(px(68.)).h_full().flex_none().bg(c(DEEP)).border_r_1().border_color(c(LINE)).flex().flex_col().items_center().gap(px(12.)).py(px(12.)).overflow_y_scroll()
            .child(
                div().id("overview").role(Role::Button).aria_label(t("Tổng quan mọi dự án")).size(px(40.)).flex_none().rounded(px(9.)).flex().items_center().justify_center().cursor_pointer()
                    .hover(|s| s.bg(c(SELECT))).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::Overview, w, cx))).child(icon(I::LayoutDashboard, 21., INK)),
            )
            .child(div().w(px(32.)).h(px(1.)).flex_none().bg(c(LINE)))
            .children(self.projects.iter().enumerate().map(|(i, p)| {
                let on = i == self.active;
                let asleep = p.state == State::Asleep;
                let pulse = p.pulse_now(cx);
                let mut label = format!("{}, {}", p.name, p.profile.as_ref().map_or(t("chưa chọn tài khoản"), |a| &a.name));
                if let Some(s) = pulse_name(pulse) { label = format!("{label} · {s}") }
                let label = SharedString::from(label);
                let used: u64 = p.ram.iter().sum();
                let (id, me) = (p.id, cx.entity().downgrade());
                let row = SharedString::from(format!("rail-{id}"));
                div().group(row.clone()).flex().flex_col().items_center().gap(px(4.)).flex_none()
                    .child(div().relative().size(px(40.))
                        .children(match pulse { Pulse::Working => Some(ripple(GRN, 1800)), Pulse::Waiting => Some(ripple(ACC, 900)), _ => None }.map(|r| r.absolute().left_0().top_0()))
                        .child(div().id(("project", i)).role(Role::Button).aria_label(label.clone()).relative().size(px(40.)).rounded(px(9.)).flex().items_center().justify_center().cursor_pointer()
                            .font_weight(FontWeight::SEMIBOLD)
                            .map(|d| if on { d.bg(c(0x3a2a22)).border_2().border_color(c(ACC)) } else if asleep { d.border_1().border_dashed().border_color(c(0x59616a)).text_color(c(MUT)) } else { d.bg(c(0x2a2e34)).border_1().border_color(c(0x3a4048)) })
                            .when(self.rail_menu != Some(id), |d| d.tooltip(move |w, cx| component::tooltip::Tooltip::new(label.clone()).build(w, cx)))
                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, cx| { this.rail_menu = Some(id); cx.notify() }))
                            .on_hover(cx.listener(move |this, over: &bool, _, cx| if !over && this.rail_menu.take().is_some() { cx.notify() }))
                            .on_click(cx.listener(move |this, _, w, cx| this.activate(i, w, cx)))
                            .child(p.initials())
                            // Chỉ hiện khi rê chuột vào, để thanh dự án không rối.
                            .child(div().id(("project-close", i)).role(Role::Button).aria_label(t("Đóng dự án")).absolute().right(px(-5.)).bottom(px(-5.)).size(px(17.)).rounded_full().flex().items_center().justify_center().bg(c(0x3a4048)).border_1().border_color(c(DEEP)).opacity(0.).group_hover(row, |s| s.opacity(1.)).hover(|s| s.bg(c(ACC)))
                                .tooltip(|w, cx| component::tooltip::Tooltip::new(t("Đóng dự án")).build(w, cx))
                                .on_click(cx.listener(move |this, _, w, cx| { cx.stop_propagation(); this.close_project(id, w, cx) }))
                                .child(icon(I::X, 10., INK)))
                            .context_menu(move |menu, _, cx| {
                                let (a, b) = (me.clone(), me.clone());
                                let _ = me.update(cx, |e, cx| { e.cover = 1; cx.notify() });
                                menu.item(PopupMenuItem::new(t("Cho ngủ để giải phóng RAM")).disabled(asleep).on_click(move |_, _, cx| { let _ = a.update(cx, |this, cx| if let Some(ix) = this.projects.iter().position(|p| p.id == id) { this.sleep(ix, cx) }); }))
                                    .separator()
                                    .item(PopupMenuItem::new(t("Đóng dự án")).on_click(move |_, w, cx| { let _ = b.update(cx, |this, cx| this.close_project(id, w, cx)); }))
                            }))
                        // Nằm ngoài ô, vì viền của ô vẽ sau và sẽ đè lên.
                        .children(self.account_colour(p).map(|k| div().absolute().right(px(-4.)).top(px(-4.)).size(px(11.)).rounded_full().bg(c(k)).border_2().border_color(c(DEEP))))
                        .when(pulse == Pulse::Waiting, |d| d.child(div().absolute().left(px(-5.)).top(px(-5.)).size(px(14.)).rounded_full().bg(c(ACC)).text_color(c(0x1d0f08)).text_size(px(10.)).flex().items_center().justify_center().child("!")))
                        .when(pulse == Pulse::Working, |d| d.child(wave(GRN).absolute().left(px(5.)).bottom(px(-6.))))
                        .when(pulse == Pulse::News, |d| d.child(bob(INK).absolute().left(px(-3.)).top(px(-3.)))),
                    )
                    .child(div().text_size(px(10.)).text_color(c(MUT)).child(if asleep { t("Ngủ").into() } else if used > 0 { bytes(used) } else { t("Thức").to_string() }))
            }))
            .child(
                div().id("add-project").role(Role::Button).aria_label(t("Thêm dự án")).size(px(40.)).flex_none().rounded(px(9.)).border_1().border_color(c(0x3a4048)).flex().items_center().justify_center().cursor_pointer()
                    .hover(|s| s.bg(c(SELECT))).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::OpenFolder, w, cx))).child(icon(I::Plus, 17., MUT)),
            )
    }

    fn activity(&self, cx: &mut Cx) -> impl IntoElement {
        let waiting = self.cur().map_or(0, Project::change_count);
        let item = |id: &'static str, i: I, label: &'static str, cmd: Cmd, on: bool, count: usize, cx: &mut Cx| {
            div().id(id).role(Role::Button).aria_label(label).relative().w(px(48.)).h(px(46.)).flex_none().flex().items_center().justify_center().cursor_pointer().border_l_2()
                .border_color(if on { c(ACC) } else { transparent_black() })
                .tooltip(move |w, cx| component::tooltip::Tooltip::new(label).build(w, cx))
                .on_click(cx.listener(move |this, _, w, cx| this.run(cmd, w, cx)))
                .child(icon(i, 21., if on { INK } else { 0x8f979f }))
                .when(count > 0, |d| d.child(div().absolute().right(px(5.)).bottom(px(6.)).px(px(4.)).rounded(px(7.)).bg(c(ACC)).text_color(c(0x1d0f08)).text_size(px(9.)).font_weight(FontWeight::BOLD).child(if count > 99 { "99+".into() } else { count.to_string() })))
        };
        let on = |s: Side| self.side_open && self.side == s;
        div().w(px(48.)).h_full().flex_none().bg(c(SIDE)).border_r_1().border_color(c(LINE)).flex().flex_col()
            .child(item("a-files", I::Files, "Explorer", Cmd::Explorer, on(Side::Explorer), 0, cx))
            .child(item("a-search", I::Search, t("Tìm trong dự án"), Cmd::Search, on(Side::Search), 0, cx))
            .child(item("a-git", I::GitBranch, "Source Control", Cmd::Git, on(Side::Git), waiting, cx))
            .child(item("a-debug", I::Bug, t("Chạy và debug"), Cmd::Debug, on(Side::Debug), 0, cx))
            .child(item("a-chat", I::MessageSquare, "Claude Code", Cmd::ToggleChat, self.chat_open, 0, cx))
            .child(item("a-sec", I::Shield, t("Bảo mật"), Cmd::Security, on(Side::Security), self.new_cves, cx))
            .child(item("a-ext", I::Blocks, "Extension", Cmd::Extensions, false, self.market.updates.len(), cx))
            .child(item("a-proc", I::Cpu, t("Tiến trình và RAM"), Cmd::Processes, false, 0, cx))
            .child(div().flex_1())
            .child(item("a-set", I::Settings, t("Cài đặt"), Cmd::Settings, false, 0, cx))
    }

    // ---- Thanh bên ----

    fn sidebar(&mut self, cx: &mut Cx) -> AnyElement {
        let body = if self.projects.is_empty() {
            div().child(heading(t("DỰ ÁN"))).child(note(t("Chưa có dự án nào. Thêm một thư mục để bắt đầu.")))
                .child(div().px(px(14.)).child(button("side-add", t("Thêm dự án"), true).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::OpenFolder, w, cx))))).into_any_element()
        } else {
            match self.side {
                Side::Explorer => self.explorer(cx),
                Side::Search => self.search_side(cx),
                Side::Git => self.git_side(cx),
                Side::Debug => self.debug_side(cx),
                Side::Security => self.security_side(cx),
            }
        };
        div().size_full().flex().flex_col().bg(c(SIDE)).border_r_1().border_color(c(LINE)).overflow_hidden().child(body).into_any_element()
    }

    fn explorer(&mut self, cx: &mut Cx) -> AnyElement {
        let p = self.cur().unwrap();
        let n = p.rows.len();
        let title = p.name.to_uppercase();
        div().size_full().flex().flex_col()
            .child(
                div().flex().items_center().justify_between().pr(px(8.)).child(heading(title).truncate())
                    .child(div().flex()
                        .child(icon_button("new-file", I::FilePlus, t("Tạo file mới")).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::NewFile, w, cx))))
                        .child(icon_button("reload", I::RefreshCw, t("Nạp lại")).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::RefreshTree, w, cx))))),
            )
            .child(div().id("tree-box").flex_1().min_h_0().key_context("Explorer").track_focus(&self.tree_focus)
                .on_action(cx.listener(|this, a: &OnFile, w, cx| this.on_file(a.0, w, cx)))
                // Bấm vào chỗ trống là chọn thư mục dự án; bấm trúng dòng nào thì dòng đó chọn lại ngay sau đây.
                .capture_any_mouse_down(cx.listener(|this, _, _, cx| { this.tree_pick = None; cx.notify() }))
                .child(uniform_list("tree", n, cx.processor(|this, range: std::ops::Range<usize>, w, cx| {
                    let Some(p) = this.cur() else { return vec![] };
                    let open = p.file().map(|f| f.path.clone());
                    let focused = this.tree_focus.is_focused(w);
                    range.filter_map(|i| {
                        let r = p.rows.get(i)?;
                        let (path, dir) = (r.path.clone(), r.is_dir);
                        let rel = p.rel(&r.path);
                        // Thư mục có thể chứa kho con, hoặc nằm trong một kho.
                        let mark = if dir && p.repos.iter().any(|r| r.dir.starts_with(rel) && !r.status.files.is_empty()) { Some((' ', YEL)) } else {
                            p.repo_of(rel).and_then(|g| {
                                let (rel, files) = (rel.strip_prefix(&g.dir).ok()?, &g.status.files);
                                if dir { files.iter().any(|x| x.path.starts_with(rel)).then_some((' ', YEL)) } else { files.iter().find(|x| x.path == rel).map(change_colour) }
                            })
                        };
                        let bad = !dir && p.diagnostics.get(&r.path).is_some_and(|d| d.1.iter().any(|x| x.severity == 1));
                        let colour = if bad { RED } else { mark.map_or(INK, |m| m.1) };
                        let picked = this.tree_pick.as_ref() == Some(&r.path);
                        let (left, right) = (r.path.clone(), r.path.clone());
                        // Đã cắt, đang chờ dán.
                        let cut = this.file_clip.as_ref().is_some_and(|(f, cut)| *cut && r.path.starts_with(f));
                        Some(row(("tree-row", i), open.as_ref() == Some(&r.path)).role(Role::TreeItem).aria_label(r.name.clone()).pl(px(9. + 12. * r.depth as f32))
                            .border_1().border_color(if picked { c(if focused { ACC } else { 0x474d55 }) } else { transparent_black() }).when(cut, |d| d.opacity(0.5))
                            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, _| this.tree_pick = Some(left.clone())))
                            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, _, _| this.tree_pick = Some(right.clone())))
                            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| if dir { this.toggle_dir(path.clone(), cx) } else {
                                this.open(&path, None, None, w, cx);
                                // Bấm một lần thì vẫn đứng ở Explorer để dùng phím tắt; bấm đúp mới sang editor.
                                if e.click_count() < 2 { w.focus(&this.tree_focus, cx) }
                            }))
                            .gap(px(4.)).map(|d| if dir {
                                let open = p.expanded.contains(&r.path);
                                d.child(icon(if open { I::ChevronDown } else { I::ChevronRight }, 13., MUT)).child(folder_icon(&r.name, open, 14.))
                            } else { d.child(div().w(px(13.)).flex_none()).child(file_icon(&r.path, 14.)) })
                            .child(div().flex_1().min_w_0().truncate().text_color(c(colour)).child(r.name.clone()))
                            .children(mark.filter(|m| m.0 != ' ').map(|(m, k)| div().text_size(px(11.)).text_color(c(k)).child(m.to_string()))))
                    }).collect()
                })).track_scroll(&self.tree_scroll).size_full())
                .context_menu({ let me = cx.entity().downgrade(); move |menu, _, cx| match me.upgrade() { Some(e) => { e.update(cx, |e, cx| { e.cover = 1; cx.notify() }); e.read(cx).file_menu(menu, cx) } None => menu } }),
            )
            .into_any_element()
    }

    fn search_side(&mut self, cx: &mut Cx) -> AnyElement {
        let toggle = |id: &'static str, text: &'static str, label: &'static str, on: bool, f: fn(&mut Esu), cx: &mut Cx| {
            div().id(id).role(Role::CheckBox).aria_label(label).px(px(6.)).h(px(22.)).flex().items_center().rounded(px(4.)).text_size(px(11.)).cursor_pointer()
                .map(|d| if on { d.bg(c(0x3a2a22)).text_color(c(ACC)) } else { d.text_color(c(MUT)).hover(|s| s.bg(c(HOVER))) })
                .tooltip(move |w, cx| component::tooltip::Tooltip::new(label).build(w, cx))
                .on_click(cx.listener(move |this, _, _, cx| { f(this); this.find(cx) })).child(text)
        };
        let q = self.search.clone();
        let head = div().px(px(12.)).flex().flex_col().gap(px(6.)).child(Input::new(&self.search_input)).child(
            div().flex().gap(px(4.))
                .child(toggle("s-case", "Aa", t("Phân biệt hoa thường"), q.case, |t| t.search.case = !t.search.case, cx))
                .child(toggle("s-word", t("Từ"), t("Khớp cả từ"), q.word, |t| t.search.word = !t.search.word, cx))
                .child(toggle("s-regex", ".*", t("Biểu thức chính quy"), q.regex, |t| t.search.regex = !t.search.regex, cx)),
        );
        let summary = match &self.results {
            _ if self.searching => t("Đang tìm…").into(),
            None => t("Gõ ít nhất 2 ký tự.").into(),
            Some(Err(e)) => tr!("Biểu thức không hợp lệ: {}", e.lines().last().unwrap_or("")),
            Some(Ok(r)) if r.total == 0 => t("Không có kết quả.").into(),
            Some(Ok(r)) => tr!("{}{} kết quả trong {} file", r.total, if r.truncated { "+" } else { "" }, r.files.len()),
        };
        // Dòng phẳng: `None` là tiêu đề file.
        let rows: Vec<(usize, Option<usize>)> = match &self.results {
            Some(Ok(r)) => r.files.iter().enumerate().flat_map(|(f, x)| std::iter::once((f, None)).chain((0..x.1.len()).map(move |h| (f, Some(h))))).collect(),
            _ => vec![],
        };
        let n = rows.len();
        div().size_full().flex().flex_col().child(heading(t("TÌM TRONG DỰ ÁN"))).child(head).child(note(summary))
            .child(uniform_list("hits", n, cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let (Some(Ok(r)), Some(p)) = (&this.results, this.cur()) else { return vec![] };
                range.filter_map(|i| {
                    let (f, h) = *rows.get(i)?;
                    let (path, hits) = r.files.get(f)?;
                    Some(match h {
                        None => row(("hit", i), false).cursor_default().child(file_icon(path, 14.)).child(div().flex_none().child(name_of(path))).child(faint(dir_of(path))),
                        Some(h) => {
                            let h = hits.get(h)?;
                            let (full, line) = (p.root.join(path), h.line);
                            let cut = h.text.len() - h.text.trim_start().len();
                            let cut = cut.min(h.range.start);
                            let col = h.text[..h.range.start].encode_utf16().count() as u32;
                            let style = HighlightStyle { background_color: Some(c(YEL).opacity(0.28)), ..Default::default() };
                            row(("hit", i), false).pl(px(30.)).on_click(cx.listener(move |this, _, w, cx| this.open(&full, Some((line, col)), None, w, cx)))
                                .child(div().min_w_0().truncate().font_family(mono()).text_size(px(12.)).child(StyledText::new(h.text[cut..].to_string()).with_highlights([(h.range.start - cut..h.range.end - cut, style)])))
                        }
                    })
                }).collect()
            })).flex_1())
            .into_any_element()
    }

    fn debug_side(&mut self, cx: &mut Cx) -> AnyElement {
        let p = self.cur().unwrap();
        let act = |id: &'static str, i: I, l: &'static str, cmd: Cmd, cx: &mut Cx| icon_button(id, i, l).on_click(cx.listener(move |this, _, w, cx| this.run(cmd, w, cx)));
        let mut out = div().id("debug-side").size_full().overflow_y_scroll().child(heading(t("CHẠY VÀ DEBUG")));
        match &p.debug {
            None => {
                out = out.child(note(t("Đặt điểm dừng bằng F9, rồi bắt đầu bằng F5. Hỗ trợ Rust, C, C++, Swift (lldb) và Python (debugpy).")))
                    .child(div().px(px(14.)).child(button("start-debug", t("Bắt đầu debug"), true).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::StartDebug, w, cx)))));
            }
            Some(d) => {
                out = out.child(div().px(px(10.)).flex().gap(px(4.))
                        .child(act("d-go", I::Play, t("Chạy tiếp (F5)"), Cmd::StartDebug, cx)).child(act("d-over", I::Redo, t("Bước qua (F10)"), Cmd::StepOver, cx))
                        .child(act("d-in", I::ArrowDown, t("Bước vào (F11)"), Cmd::StepIn, cx)).child(act("d-out", I::ArrowUp, t("Bước ra (⇧F11)"), Cmd::StepOut, cx))
                        .child(act("d-stop", I::Square, t("Dừng (⇧F5)"), Cmd::StopDebug, cx)))
                    .child(note(d.reason.clone())).child(heading(t("BIẾN")));
                for (i, (depth, v)) in d.variables.iter().enumerate() {
                    out = out.child(row(("var", i), false).pl(px(12. + 12. * *depth as f32)).font_family(mono()).text_size(px(12.))
                        .on_click(cx.listener(move |this, _, _, cx| this.expand_variable(i, cx)))
                        .child(if v.reference != 0 { icon(I::ChevronRight, 11., MUT).into_any_element() } else { div().w(px(11.)).flex_none().into_any_element() })
                        .child(div().flex_none().text_color(c(BLUE)).child(v.name.clone())).child(div().min_w_0().truncate().text_color(c(MUT)).child(v.value.clone())));
                }
                out = out.child(heading(t("NGĂN XẾP")));
                for (i, f) in d.frames.iter().enumerate() {
                    let at = f.path.clone().map(|p| (p, f.line.max(1) - 1));
                    out = out.child(row(("frame", i), false).on_click(cx.listener(move |this, _, w, cx| {
                        this.inspect(this.active, i, cx);
                        if let Some((p, l)) = at.as_ref().filter(|a| a.0.exists()) { this.open(p, Some((*l, 0)), None, w, cx) }
                    })).child(div().flex_none().max_w(px(150.)).truncate().child(f.name.clone())).children(f.path.as_ref().map(|p| file_icon(p, 13.))).child(faint(f.path.as_ref().map(|p| format!("{}:{}", name_of(p), f.line)).unwrap_or_default())));
                }
            }
        }
        out = out.child(heading(t("ĐIỂM DỪNG")));
        let mut n = 0usize;
        for (path, lines) in &p.breakpoints {
            for l in lines {
                let (at, line) = (path.clone(), *l - 1);
                n += 1;
                out = out.child(row(("bp", n), false).on_click(cx.listener(move |this, _, w, cx| this.open(&at, Some((line, 0)), None, w, cx))).child(dot(RED)).child(file_icon(path, 14.)).child(format!("{}:{l}", name_of(path))));
            }
        }
        if n == 0 { out = out.child(note(t("Chưa có điểm dừng nào."))) }
        out.into_any_element()
    }

    fn security_side(&mut self, cx: &mut Cx) -> AnyElement {
        let p = self.cur().unwrap();
        let mut out = div().size_full().child(heading(t("BẢO MẬT")));
        match &p.report {
            _ if p.scanning => out = out.child(note(t("Đang quét các file khoá phiên bản…"))),
            None => out = out.child(note(t("Chưa quét dự án này."))),
            Some(Err(e)) => out = out.child(note(e.clone())),
            Some(Ok(r)) => {
                let hot = r.findings.iter().filter(|f| f.exploited.is_some()).count();
                if hot > 0 { out = out.child(row("s-hot", false).cursor_default().child(icon(I::Flame, 14., RED)).child(div().flex_1().child(t("Đang bị khai thác"))).child(hot.to_string())) }
                for l in [Level::Critical, Level::High, Level::Medium, Level::Low, Level::Unknown] {
                    let (n, k) = level(l);
                    out = out.child(row(SharedString::from(n), false).cursor_default().child(dot(k)).child(div().flex_1().child(n)).child(r.findings.iter().filter(|f| f.level == l).count().to_string()));
                }
                out = out.child(row("s-early", false).cursor_default().child(icon(I::Clock, 13., MUT)).child(div().flex_1().child(t("Cảnh báo sớm"))).child(r.early.len().to_string()));
            }
        }
        out.child(div().p(px(12.)).flex().flex_col().gap(px(8.))
            .child(button("scan", if p.scanning { t("Đang quét…") } else { t("Quét lại") }, false).on_click(cx.listener(|this, _, _, cx| this.scan(cx))))
            .child(button("update-cve", if self.updating { t("Đang cập nhật…") } else { t("Cập nhật dữ liệu CVE") }, false).on_click(cx.listener(|this, _, w, cx| this.update_cves(false, w, cx))))
            .child(button("ask-cve", t("Nhờ Claude phân tích"), true).on_click(cx.listener(|this, _, _, cx| this.ask_cves(None, cx)))))
            .child(heading(t("MÃ NGUỒN")))
            .child(div().p(px(12.)).flex().flex_col().gap(px(8.))
                .child(button("scan-code", if p.code[Kind::Owasp as usize].running.is_some() { t("Dừng quét OWASP") } else { t("Quét theo OWASP Top 10") }, false).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::ScanCode, w, cx))))
                .child(button("scan-secrets", if p.code[Kind::Secrets as usize].running.is_some() { t("Dừng tìm khoá") } else { t("Tìm khoá bị lộ") }, false).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::ScanSecrets, w, cx)))))
            .child(heading(t("MÃ ĐỘC")))
            .child(div().p(px(12.)).flex().flex_col().gap(px(8.))
                .child(button("scan-malware", if matches!(&p.code[Kind::Malware as usize], s if s.running.is_some() && s.scope == Scope::Project) { t("Dừng tìm mã độc") } else { t("Tìm mã độc trong dự án") }, false).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::ScanMalware, w, cx))))
                .child(button("scan-pull", t("Quét pull request hoặc nhánh…"), false).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::ScanPull, w, cx)))))
            .into_any_element()
    }

    // ---- Vùng editor ----

    fn editor_area(&mut self, window: &mut Window, cx: &mut Cx) -> AnyElement {
        let Some(p) = self.cur() else { return self.welcome(cx) };
        if p.tabs.is_empty() {
            return self.welcome(cx);
        }
        let (at, side) = (p.main_ix(), p.split_ix());
        let strip = |i: usize, on: bool, cx: &mut Cx| {
            let x = &p.tabs[i];
            let (name, colour, dirty) = match x {
                Tab::File(f) => (name_of(&f.path), if f.conflict { RED } else if p.diagnostics.get(&f.path).is_some_and(|d| d.1.iter().any(|x| x.severity == 1)) { RED } else { INK }, f.dirty),
                Tab::Image(i) => (name_of(&i.path), INK, false),
                Tab::Doc(d) => (name_of(&d.path), INK, false),
                Tab::Web(w) => (w.read(cx).name(), INK, false),
                Tab::Sim(s) => (s.read(cx).name(), INK, false),
                Tab::Diff(d) => (if let Some(a) = &d.against { format!("{} ↔ {}", name_of(a), name_of(&d.path)) } else { format!("{} ({})", name_of(&d.path), match &d.commit { Some((id, _)) => &id[..7.min(id.len())], None if d.staged => t("đã stage"), None => t("thay đổi") }) }, INK, false),
                Tab::Page(page) => (match page { Page::Extensions => "Extension".into(), Page::Mcp => "MCP".into(), Page::Report(n, _) => n.to_string(), Page::Security => t("Bảo mật").into(), Page::Code(Kind::Owasp) => "OWASP Top 10".into(), Page::Code(Kind::Secrets) => t("Khoá bị lộ").into(), Page::Code(Kind::Malware) => t("Mã độc").into(), Page::Overview => t("Tổng quan").into(), Page::Processes => t("Tiến trình và RAM").into(), Page::Settings => t("Cài đặt").into(), Page::Graph => "Git graph".into(), Page::Agents => t("Sơ đồ agent").into() }, INK, false),
            };
            div().id(("tab", i)).role(Role::Tab).aria_label(name.clone()).h_full().flex_none().flex().items_center().gap(px(8.)).pl(px(14.)).pr(px(6.)).border_r_1().border_color(c(LINE)).cursor_pointer().relative()
                .when(on, |d| d.child(div().absolute().left_0().right_0().top_0().h(px(2.)).bg(c(ACC))))
                .map(|d| if on { d.bg(c(BG)) } else { d.text_color(c(MUT)).hover(|s| s.bg(c(SIDE))) })
                .on_click(cx.listener(move |this, _, w, cx| { if let Some(p) = this.cur_mut() { p.tab = i } this.focus_tab(w, cx); cx.notify() }))
                .on_mouse_down(MouseButton::Middle, cx.listener(move |this, _, w, cx| this.close(i, w, cx)))
                .children(match x { Tab::File(f) => Some(&f.path), Tab::Image(i) => Some(&i.path), Tab::Doc(d) => Some(&d.path), Tab::Diff(d) => Some(&d.path), Tab::Page(_) | Tab::Web(_) | Tab::Sim(_) => None }.map(|p| file_icon(p, 14.)))
                .when_some(if let Tab::Web(w) = x { Some((w.read(cx).driven(), w.read(cx).asking())) } else { None }, |d, (on, asks)| d.child(if on { icon(I::Bot, 14., if asks { YEL } else { ACC }) } else { icon(I::Globe, 14., MUT) }))
                .when(matches!(x, Tab::Sim(_)), |d| d.child(icon(I::Smartphone, 14., MUT)))
                .child(div().when(on, |d| d.text_color(c(colour))).child(name))
                .child(icon_button(("close", i), if dirty { I::CircleDot } else { I::X }, if dirty { t("Chưa lưu, bấm để đóng") } else { t("Đóng") }).size(px(20.))
                    .on_click(cx.listener(move |this, _, w, cx| { cx.stop_propagation(); this.close(i, w, cx) })))
        };
        let all: Vec<_> = (0..p.tabs.len()).filter(|i| Some(*i) != side).map(|i| strip(i, i == at, cx)).collect();
        let bar = |id: &'static str| div().id(id).h(px(36.)).flex_none().flex().bg(c(DEEP)).border_b_1().border_color(c(LINE)).overflow_x_scroll();
        let tabs = bar("tabs").children(all);
        let right = side.map(|i| {
            let tab = strip(i, true, cx);
            div().id("split-right").flex_1().min_w_0().h_full().flex().flex_col().border_l_1().border_color(c(LINE))
                .capture_any_mouse_down(cx.listener(move |this, _, _, cx| if let Some(p) = this.cur_mut() && p.tab != i && i < p.tabs.len() { (p.left, p.tab) = (p.main_ix(), i); cx.notify() }))
                .child(bar("tabs-right").child(tab).child(div().flex_1())
                    .child(icon_button("unsplit", I::PanelRightClose, t("Gộp về một khung")).on_click(cx.listener(|this, _, w, cx| { if let Some(p) = this.cur_mut() { p.split = None } this.focus_tab(w, cx); cx.notify() }))))
                .child(div().flex_1().min_h_0().child(self.file_body(i, cx)))
        });
        let body = match &p.tabs[at] {
            Tab::File(_) | Tab::Image(_) | Tab::Doc(_) => self.file_body(at, cx),
            Tab::Diff(_) => self.diff(cx),
            Tab::Page(Page::Security) => self.security_page(cx),
            Tab::Page(Page::Code(k)) => { let k = *k; self.code_page(k, cx) },
            Tab::Page(Page::Overview) => self.overview(cx),
            Tab::Page(page @ (Page::Graph | Page::Agents)) => {
                let l = self.layout;
                let width = f32::from(window.viewport_size().width) - RAIL - if self.side_open { l.side } else { 0. } - if self.chat_open { l.chat } else { 0. };
                let width = if side.is_some() { width / 2. } else { width };
                if *page == Page::Graph { self.graph_page(width, cx) } else { self.agent_graph(width, cx) }
            }
            Tab::Page(Page::Processes) => self.processes(cx),
            Tab::Page(Page::Settings) => self.settings(cx),
            Tab::Page(Page::Extensions) => self.extensions_page(cx),
            Tab::Page(Page::Mcp) => self.mcp_page(cx),
            Tab::Page(Page::Report(n, m)) => self.report_page(n.clone(), m.clone(), cx),
            Tab::Sim(s) => s.clone().into_any_element(),
            // Chừa chỗ cho thẻ cập nhật ở góc dưới, vì trang web đè lên nó.
            Tab::Web(w) => div().size_full().when(self.update_card(cx).is_some(), |d| d.pb(px(180.))).child(w.clone()).into_any_element(),
        };
        let main = div().id("split-left").flex_1().min_w_0().h_full().flex().flex_col().child(tabs).child(div().flex_1().min_h_0().child(body))
            .when(side.is_some(), |d| d.capture_any_mouse_down(cx.listener(|this, _, _, cx| if let Some(p) = this.cur_mut() && p.split_ix() == Some(p.tab) { p.tab = p.main_ix(); cx.notify() })));
        div().size_full().flex().child(main).children(right).into_any_element()
    }

    fn file_body(&self, i: usize, cx: &mut Cx) -> AnyElement {
        let Some(p) = self.cur() else { return div().into_any_element() };
        match &p.tabs[i] {
            Tab::File(f) => {
                let (path, conflict) = (f.path.clone(), f.conflict);
                div().size_full().flex().flex_col()
                    .child(crumbs(p, &f.path).children(esu_doc::Kind::of(&f.path).filter(|k| k.source()).map(|_| {
                        let now = f.view;
                        let pick = |id: &'static str, i: I, label: &'static str, to: View, cx: &mut Cx| {
                            let path = f.path.clone();
                            icon_button(id, i, label).size(px(20.)).when(now == to, |d| d.bg(c(SELECT))).on_click(cx.listener(move |this, _, w, cx| { this.set_view(&path, to, cx); this.focus_tab(w, cx) }))
                        };
                        div().flex_none().flex().gap(px(2.)).child(pick("view-source", I::Code, t("Mã nguồn"), View::Source, cx)).child(pick("view-both", I::Columns2, t("Mã nguồn và bản đọc"), View::Both, cx)).child(pick("view-read", I::BookOpen, t("Bản đọc"), View::Read, cx))
                    })))
                    .when(conflict, |d| d.child(div().flex_none().flex().items_center().gap(px(10.)).px(px(14.)).py(px(6.)).bg(c(0x3a2422)).child(t("File đã đổi trên đĩa trong khi bạn đang sửa."))
                        .child(button("reload-file", t("Bỏ phần sửa, nạp bản trên đĩa"), false).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(f) = this.cur_mut().and_then(|p| p.find(&path)) { (f.dirty, f.conflict, f.seen) = (false, false, None) }
                            cx.notify();
                        })))))
                    .when(f.plain, |d| d.child(note(t("File lớn: đã tắt tô màu và language server để nhẹ máy.")).flex_none()))
                    .child(div().flex_1().min_h_0().flex().when(f.view != View::Read, |d| d.child(div().flex_1().min_w_0().h_full().capture_action(cx.listener({
                        // Tab chọn gợi ý như Enter; bảng gợi ý của editor chỉ nhận Enter.
                        let editor = f.editor.clone();
                        move |_, _: &IndentInline, window, cx| if editor.read(cx).completion_menu_state().open {
                            cx.stop_propagation();
                            window.defer(cx, |window, cx| if let Ok(k) = Keystroke::parse("enter") { window.dispatch_keystroke(k, cx); });
                        }
                    })).child(Editor::new(&f.editor).h(relative(1.)).appearance(false).bordered(false))))
                        .children(f.reader.clone().filter(|_| f.view != View::Source).map(|r| div().flex_1().min_w_0().h_full().when(f.view == View::Both, |d| d.border_l_1().border_color(c(LINE))).child(r))))
                    .into_any_element()
            }
            Tab::Image(i) => div().size_full().p(px(16.)).flex().items_center().justify_center()
                .child(img(i.image.clone()).max_w_full().max_h_full().object_fit(ObjectFit::Contain).with_fallback(|| note(t("Không đọc được ảnh này.")).into_any_element())).into_any_element(),
            Tab::Doc(d) => div().size_full().flex().flex_col()
                .child(crumbs(p, &d.path).children(d.reader.update(cx, |r, cx| r.tools(cx))))
                .child(div().flex_1().min_h_0().child(d.reader.clone())).into_any_element(),
            _ => div().into_any_element(),
        }
    }

    fn welcome(&self, cx: &mut Cx) -> AnyElement {
        let line = |id: &'static str, t: &'static str, k: &'static str, cmd: Cmd, cx: &mut Cx| {
            div().id(id).role(Role::Button).aria_label(t).w(px(320.)).h(px(34.)).px(px(12.)).flex().items_center().justify_between().rounded(px(6.)).cursor_pointer().hover(|s| s.bg(c(SIDE)))
                .on_click(cx.listener(move |this, _, w, cx| this.run(cmd, w, cx))).child(t).child(div().text_color(c(MUT)).child(keys(k)))
        };
        div().size_full().flex().flex_col().items_center().justify_center().gap(px(4.))
            .child(div().text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).pb(px(14.)).child(self.cur().map(|p| p.name.clone()).unwrap_or_else(|| "Esu IDE".into())))
            .child(line("w-open", t("Mở nhanh file"), "⌘P", Cmd::QuickOpen, cx)).child(line("w-cmd", t("Mọi lệnh"), "⇧⌘P", Cmd::Commands, cx))
            .child(line("w-find", t("Tìm trong dự án"), "⇧⌘F", Cmd::Search, cx)).child(line("w-term", "Terminal", "⌃`", Cmd::TogglePanel, cx))
            .child(line("w-chat", "Claude Code", "⌥⌘B", Cmd::ToggleChat, cx)).child(line("w-add", t("Thêm thư mục dự án"), "⌘O", Cmd::OpenFolder, cx))
            .into_any_element()
    }

    fn diff(&mut self, cx: &mut Cx) -> AnyElement {
        let Some(Tab::Diff(d)) = self.cur().and_then(|p| p.tabs.get(p.main_ix())) else { return div().into_any_element() };
        if d.hunks.is_empty() {
            return note(t("Không còn thay đổi để hiện, hoặc file là nhị phân.")).pt(px(20.)).into_any_element();
        }
        // (đoạn, dòng trong đoạn, số dòng cũ, số dòng mới)
        let mut rows: Vec<(usize, Option<usize>, u32, u32)> = vec![];
        for (h, x) in d.hunks.iter().enumerate() {
            rows.push((h, None, 0, 0));
            let mut nums = x.header.split([' ', ',']).filter_map(|t| t.strip_prefix(['-', '+'])?.parse::<u32>().ok());
            let (mut a, mut b) = (nums.next().unwrap_or(1), nums.next().unwrap_or(1));
            for (l, s) in x.lines.iter().enumerate() {
                match s.as_bytes().first() {
                    Some(b'+') => { rows.push((h, Some(l), 0, b)); b += 1 }
                    Some(b'-') => { rows.push((h, Some(l), a, 0)); a += 1 }
                    Some(b'\\') => rows.push((h, Some(l), 0, 0)),
                    _ => { rows.push((h, Some(l), a, b)); a += 1; b += 1 }
                }
            }
        }
        let n = rows.len();
        uniform_list("diff", n, cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
            let Some(Tab::Diff(d)) = this.cur().and_then(|p| p.tabs.get(p.main_ix())) else { return vec![] };
            let (staged, old) = (d.staged, d.commit.is_some() || d.against.is_some());
            range.filter_map(|i| {
                let (h, l, a, b) = *rows.get(i)?;
                let hunk = d.hunks.get(h)?;
                Some(match l {
                    None => {
                        let (h1, h2) = (hunk.clone(), hunk.clone());
                        let (repo, repo2) = (d.repo.clone(), d.repo.clone());
                        div().id(("dl", i)).h(px(30.)).w_full().flex().items_center().gap(px(8.)).px(px(14.)).bg(c(SIDE)).border_t_1().border_color(c(LINE))
                            .child(div().flex_1().min_w_0().truncate().font_family(mono()).text_size(px(12.)).text_color(c(MUT)).child(hunk.header.clone()))
                            .when(!staged && !old, |d| d.child(button(("discard", i), t("Bỏ đoạn này"), false).h(px(22.)).on_click(cx.listener(move |this, _, w, cx| this.discard(repo.clone(), h1.clone(), w, cx)))))
                            .when(!old, |d| d.child(button(("hunk", i), if staged { t("Bỏ stage") } else { t("Stage đoạn này") }, false).h(px(22.)).on_click(cx.listener(move |this, _, _, cx| {
                                let h = h2.clone();
                                this.git_in(repo2.clone(), cx, move |r| if staged { git::unstage_hunk(r, &h) } else { git::stage_hunk(r, &h) });
                            }))))
                    }
                    Some(l) => {
                        let s = hunk.lines.get(l)?;
                        let (sign, text) = s.split_at(s.chars().next().map_or(0, char::len_utf8));
                        let k = match sign { "+" => Some(GRN), "-" => Some(RED), _ => None };
                        let num = |n: u32| div().w(px(46.)).flex_none().text_color(c(0x868e97)).flex().justify_end().child(if n > 0 { n.to_string() } else { String::new() });
                        div().id(("dl", i)).h(px(30.)).max_h(px(30.)).w_full().flex().items_center().font_family(mono()).text_size(px(13.)).when_some(k, |d, k| d.bg(c(k).opacity(0.11)))
                            .child(num(a)).child(num(b)).child(div().w(px(24.)).flex_none().flex().justify_center().text_color(c(k.unwrap_or(MUT))).child(sign.to_string()))
                            .child(div().whitespace_nowrap().child(text.replace('\t', "    ")))
                    }
                })
            }).collect()
        })).size_full().into_any_element()
    }

    fn security_page(&mut self, cx: &mut Cx) -> AnyElement {
        let p = self.cur().unwrap();
        let r = match &p.report {
            Some(Ok(r)) => r,
            Some(Err(e)) => return div().p(px(24.)).child(note(tr!("Chưa quét được: {e}"))).into_any_element(),
            None => return div().p(px(24.)).child(note(t("Đang quét các file khoá phiên bản…"))).into_any_element(),
        };
        // (sớm, vị trí); `None` là tiêu đề nhóm.
        let mut rows: Vec<(bool, Option<usize>)> = (0..r.findings.len()).map(|i| (false, Some(i))).collect();
        if !r.early.is_empty() {
            rows.push((true, None));
            rows.extend((0..r.early.len()).map(|i| (true, Some(i))));
        }
        let n = rows.len();
        let hot = r.findings.iter().filter(|f| f.exploited.is_some()).count();
        let count = |l| r.findings.iter().filter(|f| f.level == l).count();
        let age = r.database.iter().map(|d| d.1).min().map_or(t("chưa rõ").into(), |t| ago(now() - t));
        let head = tr!("{} gói trong {} file. {} nghiêm trọng, {} cao, {} trung bình. Dữ liệu cập nhật {age}.", r.packages, r.files, count(Level::Critical), count(Level::High), count(Level::Medium));
        let gaps: Vec<_> = r.gaps.iter().take(6).map(|g| format!("{}: {}", if g.file.as_os_str().is_empty() { t("Nguồn dữ liệu").into() } else { g.file.display().to_string() }, g.reason)).collect();
        let more = r.gaps.len().saturating_sub(gaps.len());
        div().size_full().flex().flex_col()
            .child(div().flex_none().p(px(16.)).flex().flex_col().gap(px(4.)).child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(t("Lỗ hổng trong thư viện"))).child(div().text_color(c(MUT)).child(head))
                .when(hot > 0, |d| d.child(div().pt(px(4.)).text_color(c(RED)).child(tr!("{hot} lỗ hổng đang bị khai thác ngoài thực tế. Nên sửa trước."))))
                .when(!gaps.is_empty(), |d| d.child(div().pt(px(6.)).text_size(px(12.)).text_color(c(YEL)).child(t("Chưa kiểm tra được:"))).children(gaps.into_iter().map(|g| div().text_size(px(12.)).text_color(c(MUT)).child(g)))
                    .when(more > 0, |d| d.child(faint(tr!("và {more} mục khác"))))))
            .child(uniform_list("cves", n, cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let Some(Some(Ok(r))) = this.cur().map(|p| &p.report) else { return vec![] };
                range.filter_map(|i| {
                    let (early, ix) = *rows.get(i)?;
                    let Some(ix) = ix else {
                        return Some(div().id(("cve", i)).h(px(58.)).w_full().px(px(16.)).flex().flex_col().justify_center().bg(c(SIDE)).child(div().font_weight(FontWeight::SEMIBOLD).child(t("Cảnh báo sớm")))
                            .child(faint(t("CVE vừa công bố, OSV chưa có bản ghi. Độ chắc chắn thấp hơn danh sách trên."))));
                    };
                    let f: &Finding = if early { r.early.get(ix)? } else { r.findings.get(ix)? };
                    let (name, k) = level(f.level);
                    let (id, file) = (f.id.clone(), f.files.first().map(|x| this.cur().unwrap().root.join(x)));
                    let fix = match (&f.fixed, f.version_confirmed) {
                        (Some(v), _) => tr!("Nâng lên {v}"),
                        (None, Some(false)) => t("Chưa rõ phiên bản có dính").into(),
                        _ => t("Chưa có bản vá").into(),
                    };
                    Some(div().id(("cve", i)).h(px(58.)).w_full().px(px(16.)).flex().items_center().gap(px(12.)).border_b_1().border_color(c(LINE)).hover(|s| s.bg(c(SIDE)))
                        .child(div().w(px(92.)).flex_none().flex().items_center().gap(px(6.)).text_color(c(k)).child(dot(k)).child(div().text_size(px(12.)).child(name)))
                        .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                            .child(div().flex().gap(px(8.)).items_center().child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(format!("{} {}", f.package, f.version)))
                                .child(div().id(("cve-id", i)).role(Role::Link).aria_label(id.clone()).flex_none().text_color(c(BLUE)).cursor_pointer().hover(|s| s.underline()).child(id.clone())
                                    .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| { let out = e.modifiers().secondary(cx); this.browse(&format!("https://osv.dev/vulnerability/{id}"), out, w, cx) })))
                                .when(f.exploited.is_some(), |d| d.child(div().flex_none().px(px(6.)).rounded(px(4.)).bg(c(0x4a2320)).text_color(c(RED)).text_size(px(11.)).child(t("Đang bị khai thác"))))
                                .children(f.epss.filter(|e| *e >= 0.01).map(|e| faint(format!("EPSS {:.0}%", e * 100.)).flex_none()))
                                .when(f.dev, |d| d.child(faint(t("chỉ khi phát triển")).flex_none())))
                            .child(faint(f.summary.clone()).text_size(px(12.))))
                        .child(div().w(px(150.)).flex_none().text_size(px(12.)).text_color(c(if f.fixed.is_some() { GRN } else { MUT })).truncate().child(fix))
                        .children(file.map(|x| button(("cve-file", i), t("Mở file"), false).on_click(cx.listener(move |this, _, w, cx| this.open(&x, None, None, w, cx)))))
                        .when(!early, |d| d.child(button(("cve-ask", i), t("Hỏi Claude"), false).on_click(cx.listener(move |this, _, _, cx| this.ask_cves(Some(ix), cx))))))
                }).collect()
            })).flex_1())
            .into_any_element()
    }

    fn code_page(&mut self, kind: Kind, cx: &mut Cx) -> AnyElement {
        let p = &self.cur().unwrap().code[kind as usize];
        let (secrets, malware) = (kind == Kind::Secrets, kind == Kind::Malware);
        let busy = p.running.is_some();
        let found = match &p.report { Some(Ok(r)) => r.issues.len(), _ => 0 };
        let count = |r: &esu_core::codescan::Report, l| r.issues.iter().filter(|f| f.level == l).count();
        let text = match &p.report {
            _ if busy && secrets => t("Đang tìm khoá và mật khẩu trong các file…").to_string(),
            _ if busy && malware => t("Đang tìm mã độc… Mỗi ngày một lần cần tải bộ luật mới nên lâu hơn.").to_string(),
            _ if busy => t("Đang quét mã nguồn… Lần đầu cần tải bộ luật nên lâu hơn.").to_string(),
            None => t("Chưa quét dự án này.").into(),
            Some(Err(e)) => tr!("Chưa quét được: {}", crate::i18n::message(e)),
            Some(Ok(r)) if r.issues.is_empty() && secrets => t("Không thấy khoá hay mật khẩu nào trong file của dự án.").into(),
            Some(Ok(r)) if secrets && count(r, Level::Low) == 0 => tr!("{} khoá nằm trong file của dự án.", r.issues.len()),
            Some(Ok(r)) if secrets => tr!("{} khoá, trong đó {} nằm ở file mà git bỏ qua nên chưa bị đưa lên git.", r.issues.len(), count(r, Level::Low)),
            Some(Ok(r)) if r.issues.is_empty() && malware => tr!("Đã quét {} file, không thấy dấu hiệu nào của mã độc.", r.files),
            Some(Ok(r)) if r.issues.is_empty() => tr!("Đã quét {} file, không thấy lỗi nào theo bộ luật OWASP Top 10.", r.files),
            Some(Ok(r)) if malware => tr!("{} dấu hiệu trong {} file đã quét: {} nghiêm trọng, {} cao, {} trung bình, {} thấp. Mã lành cũng có khi khớp, hãy xem từng mục.", r.issues.len(), r.files, count(r, Level::Critical), count(r, Level::High), count(r, Level::Medium), count(r, Level::Low)),
            Some(Ok(r)) => tr!("{} mục trong {} file đã quét: {} cao, {} trung bình, {} thấp.", r.issues.len(), r.files, count(r, Level::Critical) + count(r, Level::High), count(r, Level::Medium), count(r, Level::Low)),
        };
        let partial = match &p.report { Some(Ok(r)) if !busy => r.partial, _ => 0 };
        let notes: Vec<String> = match &p.report { Some(Ok(r)) if !busy => r.notes.iter().take(6).map(|n| crate::i18n::message(n)).collect(), _ => vec![] };
        let title = match (kind, &p.scope) {
            (Kind::Secrets, _) => t("Khoá và mật khẩu bị lộ").to_string(),
            (Kind::Owasp, _) => t("Lỗi trong mã nguồn").into(),
            (_, Scope::Project) => t("Mã độc trong dự án").into(),
            (_, Scope::Commit(_, id)) => tr!("Mã độc trong commit {}", &id[..8.min(id.len())]),
            (_, Scope::Branch(_, name)) => tr!("Mã độc mà nhánh {name} thêm vào"),
            (_, Scope::Pull(_, n)) => match &p.report { Some(Ok(r)) => tr!("Mã độc mà pull request {} thêm vào", r.change.as_ref().map_or("", |c| &c.name)), _ => tr!("Mã độc mà pull request {} thêm vào", format!("#{n}")) },
        };
        let detail = match (&p.report, p.pick) { (Some(Ok(r)), Some(i)) => r.issues.get(i).cloned().map(|x| (i, x)), _ => None };
        let more = if malware { t("Xem bản ghi trên osv.dev") } else { t("Xem giải thích trên semgrep.dev") };
        div().size_full().flex().flex_col()
            .child(div().flex_none().p(px(16.)).flex().items_start().gap(px(8.))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.)).child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(title)).child(div().text_color(c(MUT)).child(text))
                    .when(partial > 0, |d| d.child(div().text_size(px(12.)).text_color(c(YEL)).child(if malware { tr!("{partial} file quá lớn hoặc không đọc được nên chưa quét.") } else { tr!("{partial} chỗ Semgrep không đọc trọn được, kết quả có thể thiếu.") })))
                    .children(notes.into_iter().map(|n| div().text_size(px(12.)).text_color(c(YEL)).child(n))))
                .child(button("owasp-run", if busy { t("Dừng") } else { t("Quét lại") }, false).on_click(cx.listener(move |this, _, w, cx| this.scan_code(kind, w, cx))))
                .when(found > 0, |d| d.child(button("owasp-ask", t("Nhờ Claude phân tích"), true).on_click(cx.listener(move |this, _, _, cx| this.ask_code(kind, None, cx))))))
            .child(uniform_list("owasp", found, cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let Some(p) = this.cur() else { return vec![] };
                let s = &p.code[kind as usize];
                let Some(Ok(r)) = &s.report else { return vec![] };
                range.filter_map(|i| {
                    let f = r.issues.get(i)?;
                    let (name, k) = level(f.level);
                    let place = format!("{}:{}", f.file.display(), f.line);
                    Some(div().id(("owasp", i)).role(Role::ListItem).h(px(58.)).w_full().px(px(16.)).flex().items_center().gap(px(12.)).border_b_1().border_color(c(LINE)).cursor_pointer().when(s.pick == Some(i), |d| d.bg(c(SELECT))).hover(|s| s.bg(c(SIDE)))
                        .on_click(cx.listener(move |this, _, _, cx| { if let Some(p) = this.cur_mut() { let s = &mut p.code[kind as usize]; s.pick = if s.pick == Some(i) { None } else { Some(i) } } cx.notify() }))
                        .child(div().w(px(92.)).flex_none().flex().items_center().gap(px(6.)).text_color(c(k)).child(dot(k)).child(div().text_size(px(12.)).child(name)))
                        .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                            .child(div().flex().gap(px(8.)).items_center().min_w_0().child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(f.rule.clone())).children(f.owasp.clone().map(|o| faint(o).flex_none())))
                            .child(div().id(("owasp-at", i)).role(Role::Link).aria_label(place.clone()).self_start().max_w_full().truncate().text_size(px(12.)).text_color(c(BLUE)).hover(|s| s.underline()).child(place)
                                .on_click(cx.listener(move |this, _, w, cx| { cx.stop_propagation(); this.open_issue(kind, i, w, cx) }))))
                        .child(button(("owasp-q", i), t("Hỏi Claude"), false).on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.ask_code(kind, Some(i), cx) }))))
                }).collect()
            })).flex_1())
            .children(detail.map(|(_, f)| div().id("owasp-detail").flex_none().max_h(px(190.)).overflow_y_scroll().p(px(16.)).border_t_1().border_color(c(LINE)).bg(c(SIDE)).flex().flex_col().gap(px(6.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(f.rule)).child(div().text_size(px(13.)).child(f.message))
                .when(secrets, |d| d.child(div().text_size(px(13.)).child(if f.level == Level::Low { t("File này nằm trong .gitignore. Chỉ cần thu hồi khoá nếu file từng được chia sẻ hoặc đưa lên git trước đây.") } else { t("Nếu là khoá thật, hãy thu hồi và tạo khoá mới. Chỉ xoá khỏi file là chưa đủ khi khoá đã lên git, vì lịch sử vẫn còn giữ.") })))
                .when(malware && f.level == Level::Critical, |d| d.child(div().text_size(px(13.)).child(t("Gói này nằm trong danh sách gói độc hại. Hãy gỡ nó ngay. Nếu từng cài, hãy coi như mọi khoá trên máy đã lộ và thu hồi chúng."))))
                .children(f.link.map(|l| div().id("owasp-more").role(Role::Link).aria_label(more).text_size(px(12.)).text_color(c(BLUE)).cursor_pointer().hover(|s| s.underline()).child(more).on_click(cx.listener(move |this, e: &ClickEvent, w, cx| { let out = e.modifiers().secondary(cx); this.browse(&l, out, w, cx) }))))))
            .into_any_element()
    }

    fn overview(&mut self, cx: &mut Cx) -> AnyElement {
        let today = now();
        div().id("overview-page").size_full().overflow_y_scroll().p(px(20.)).child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).pb(px(12.)).child(t("Tổng quan mọi dự án")))
            .children(self.projects.iter().enumerate().map(|(i, p)| {
                let (e, w) = p.problems();
                let cve = match &p.report { Some(Ok(r)) => tr!("{} CVE cao trở lên", r.findings.iter().filter(|f| f.level >= Level::High).count()), _ => t("chưa quét CVE").into() };
                let git = match &p.repos[..] { [] => t("không có git").into(), [g] => tr!("{}, {} thay đổi", g.status.branch, g.status.files.len()), all => tr!("{} kho, {} thay đổi", all.len(), p.change_count()) };
                let pr = p.progress.as_ref();
                let peak = pr.map_or(1, |x| *x.daily.iter().max().unwrap()).max(1) as f32;
                div().id(("ov", i)).role(Role::Button).aria_label(p.name.clone()).flex().items_center().gap(px(20.)).p(px(14.)).mb(px(8.)).rounded(px(8.)).bg(c(SIDE)).border_1().border_color(c(LINE)).cursor_pointer().hover(|s| s.bg(c(HOVER)))
                    .on_click(cx.listener(move |this, _, w, cx| this.activate(i, w, cx)))
                    .child(div().w(px(230.)).flex_none().flex().flex_col().gap(px(3.)).child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(p.name.clone())).child(faint(git)))
                    .child(div().w(px(130.)).flex_none().h(px(34.)).flex().items_end().gap(px(3.)).children(pr.map(|x| x.daily).unwrap_or_default().map(|n| {
                        div().w(px(6.)).rounded(px(1.)).h(px(2. + 30. * n as f32 / peak)).bg(c(if n > 0 { GRN } else { LINE }))
                    })))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.))
                        .child(div().truncate().child(pr.and_then(|x| x.commits.first()).map_or(t("Chưa có commit").into(), |x| x.subject.clone())))
                        .child(faint(pr.and_then(|x| x.commits.first()).map(|x| ago(today - x.time)).unwrap_or_default())))
                    .child(div().w(px(200.)).flex_none().flex().flex_col().gap(px(3.)).text_size(px(12.)).child(tr!("{e} lỗi, {w} cảnh báo, {} TODO", pr.map_or(0, |x| x.todos.len()))).child(faint(cve)))
                    .child(div().w(px(90.)).flex_none().text_size(px(12.)).text_color(c(MUT)).child(match p.state { _ if pulse_name(p.pulse_now(cx)).is_some() => pulse_name(p.pulse_now(cx)).unwrap_or("").into(), State::Asleep => t("Ngủ").into(), _ if p.ram.iter().sum::<u64>() == 0 => t("Chưa chạy gì").into(), _ => bytes(p.ram.iter().sum()) }))
            }))
            .child(faint(t("Cột xanh là số commit mỗi ngày trong 14 ngày gần nhất."))).into_any_element()
    }

    fn processes(&mut self, cx: &mut Cx) -> AnyElement {
        let cell = |t: String| div().w(px(110.)).flex_none().child(t);
        let line = || div().flex().items_center().gap(px(12.)).px(px(12.)).h(px(38.)).border_b_1().border_color(c(LINE));
        let (total, budget) = (self.total_ram(), self.policy.budget);
        let part = (total as f32 / budget as f32).min(1.);
        div().id("proc-page").size_full().overflow_y_scroll().p(px(20.))
            .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(t("Tiến trình và RAM")))
            .child(div().py(px(8.)).text_color(c(MUT)).child(if cfg!(target_os = "macos") { tr!("Đang dùng {} trên ngân sách {}. Đo bằng physical footprint, giống cột Memory của Activity Monitor.", bytes(total), bytes(budget)) } else { tr!("Đang dùng {} trên ngân sách {}.", bytes(total), bytes(budget)) }))
            .child(div().h(px(6.)).w(px(420.)).mb(px(16.)).rounded(px(3.)).bg(c(LINE)).child(div().h_full().rounded(px(3.)).w(relative(part)).bg(c(if part > 0.9 { RED } else { GRN }))))
            .child(line().text_color(c(MUT)).text_size(px(12.)).child(div().flex_1().child(t("Dự án"))).child(cell(t("Ngôn ngữ").into())).child(cell("Claude".into())).child(cell("Terminal, debug".into())).child(cell(t("Tổng").into())).child(cell(t("Trạng thái").into())).child(div().w(px(90.))))
            .child(line().child(div().flex_1().child(t("Esu IDE (cửa sổ)"))).child(cell(String::new())).child(cell(String::new())).child(cell(String::new())).child(cell(bytes(self.shell_ram))).child(cell(t("Đang chạy").into())).child(div().w(px(90.))))
            .children(self.projects.iter().enumerate().map(|(i, p)| {
                let st = match p.state { State::Asleep => t("Ngủ"), _ if p.busy(cx) => t("Đang bận"), State::Cool => t("Nguội"), State::Awake => t("Thức") };
                line().child(div().flex_1().min_w_0().truncate().child(p.name.clone())).child(cell(bytes(p.ram[0]))).child(cell(bytes(p.ram[1]))).child(cell(bytes(p.ram[2]))).child(cell(bytes(p.ram.iter().sum()))).child(cell(st.into()))
                    .child(div().w(px(90.)).when(p.state != State::Asleep && i != self.active, |d| d.child(button(("sleep", i), t("Cho ngủ"), false).on_click(cx.listener(move |this, _, _, cx| this.sleep(i, cx))))))
            }))
            .into_any_element()
    }

    // ---- Bảng dưới ----

    fn bottom(&mut self, cx: &mut Cx) -> AnyElement {
        let Some(p) = self.cur() else { return div().into_any_element() };
        let (e, w) = p.problems();
        let tab = |id: &'static str, t: String, x: Panel, on: bool, cx: &mut Cx| {
            div().id(id).role(Role::Tab).aria_label(t.clone()).h_full().px(px(10.)).flex().items_center().cursor_pointer().text_size(px(12.)).border_b_2().border_color(if on { c(ACC) } else { transparent_black() })
                .text_color(c(if on { INK } else { MUT })).on_click(cx.listener(move |this, _, _, cx| { this.panel = x; cx.notify() })).child(t)
        };
        let bar = div().h(px(32.)).flex_none().flex().items_center().px(px(8.)).border_t_1().border_color(c(LINE))
            .child(tab("p-prob", tr!("Vấn đề ({})", e + w), Panel::Problems, self.panel == Panel::Problems, cx))
            .child(tab("p-term", "Terminal".into(), Panel::Terminal, self.panel == Panel::Terminal, cx))
            .child(tab("p-dbg", t("Đầu ra debug").into(), Panel::Debug, self.panel == Panel::Debug, cx))
            .child(div().flex_1())
            .when(self.panel == Panel::Terminal, |d| d.children(p.terms.iter().enumerate().map(|(i, term)| {
                    div().id(("term", i)).role(Role::Tab).flex().items_center().gap(px(4.)).pl(px(8.)).h(px(24.)).rounded(px(4.)).cursor_pointer().text_size(px(12.)).when(i == p.term, |d| d.bg(c(SELECT)))
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if let Some(p) = this.cur_mut() { p.term = i }
                            if let Some(t) = this.cur().and_then(|p| p.terms.get(i)).map(|t| t.1.clone()) { w.focus(&t.focus_handle(cx), cx); t.update(cx, |t, cx| t.refresh(cx)) }
                            cx.notify();
                        })).child(term.1.read(cx).title.clone())
                        .child(icon_button(("term-x", i), I::X, t("Đóng terminal")).size(px(20.)).on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.close_terminal(i, cx) })))
                }))
                .child(icon_button("term-new", I::Plus, t("Terminal mới")).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::NewTerminal, w, cx)))))
            .child(icon_button("panel-x", I::X, t("Đóng bảng")).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::TogglePanel, w, cx))));
        let body = match self.panel {
            Panel::Terminal => match p.terms.get(p.term) {
                Some(t) => t.1.clone().into_any_element(),
                None => div().p(px(14.)).child(button("term-first", t("Mở terminal"), false).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::NewTerminal, w, cx)))).into_any_element(),
            },
            Panel::Debug => {
                let text = p.debug.as_ref().map(|d| d.output.clone()).filter(|s| !s.is_empty()).unwrap_or_else(|| t("Chưa có đầu ra.").into());
                let n = text.lines().count();
                let tail: Vec<String> = text.lines().skip(n.saturating_sub(1000)).map(str::to_string).collect();
                div().id("dbg-out").size_full().overflow_y_scroll().p(px(10.)).font_family(mono()).text_size(px(12.)).children(tail.into_iter().map(|l| div().min_h(px(17.)).child(l))).into_any_element()
            }
            Panel::Problems => {
                let rows: Vec<(PathBuf, u32, u32, u64, String)> = p.diagnostics.iter().flat_map(|(f, d)| d.1.iter().map(|x| (f.clone(), x.line, x.column, x.severity, x.message.replace('\n', " ")))).collect();
                let root = p.root.clone();
                if rows.is_empty() {
                    note(t("Không có vấn đề nào trong các file đang mở.")).into_any_element()
                } else {
                    uniform_list("problems", rows.len(), cx.processor(move |_, range: std::ops::Range<usize>, _, cx| range.map(|i| {
                        let (f, l, col, s, m) = rows[i].clone();
                        let at = format!("{}:{}", f.strip_prefix(&root).unwrap_or(&f).display(), l + 1);
                        let mark = file_icon(&f, 13.);
                        row(("problem", i), false).on_click(cx.listener(move |this, _, w, cx| this.open(&f, Some((l, col)), None, w, cx)))
                            .child(match s { 1 => icon(I::CircleX, 14., RED), 2 => icon(I::TriangleAlert, 14., YEL), _ => icon(I::Info, 14., BLUE) }).child(div().min_w_0().truncate().child(m)).child(mark).child(faint(at).flex_none())
                    }).collect())).size_full().into_any_element()
                }
            }
        };
        div().size_full().flex().flex_col().bg(c(DEEP)).child(bar).child(div().flex_1().min_h_0().child(body)).into_any_element()
    }

    // ---- Thanh trạng thái và bảng chọn ----

    fn status(&self, cx: &mut Cx) -> impl IntoElement {
        let p = self.cur();
        let item = |id: &'static str, cmd: Cmd, cx: &mut Cx| div().id(id).role(Role::Button).h_full().px(px(8.)).flex().items_center().gap(px(5.)).cursor_pointer().hover(|s| s.bg(c(SELECT))).on_click(cx.listener(move |this, _, w, cx| this.run(cmd, w, cx)));
        let git = p.and_then(|p| p.git.as_ref()).map(|g| item("st-git", Cmd::Branch, cx).child(icon(I::GitBranch, 12., MUT)).child(format!("{}{}{}", if p.is_some_and(|p| p.repo.as_os_str().is_empty()) { String::new() } else { format!("{}: ", p.map_or(String::new(), |p| name_of(&p.repo))) }, g.branch, if g.files.is_empty() { "" } else { "*" })));
        let (e, w) = p.map_or((0, 0), Project::problems);
        let file = p.and_then(Project::file).map(|f| {
            let at = f.editor.read(cx).cursor_position();
            let server = f.doc.as_ref().map(|d| d.client.program).unwrap_or(match esu_core::lsp::availability(f.language) { esu_core::lsp::Availability::Missing { .. } => t("thiếu language server"), _ => "" });
            let ask = f.doc.is_none() && !server.is_empty();
            let server = div().id("st-lsp").when(ask, |d| d.role(Role::Button).aria_label(server).cursor_pointer().hover(|s| s.text_color(c(INK))).on_click(cx.listener(|this, _, w, cx| this.language_server(w, cx)))).child(server);
            div().flex().items_center().gap(px(14.)).child(tr!("Dòng {}, cột {}", at.line + 1, at.character + 1)).child(files::language(&f.path)).child(server)
        });
        let ram = self.total_ram();
        let over = ram > self.policy.budget;
        div().h(px(28.)).flex_none().flex().items_center().px(px(6.)).bg(c(DEEP)).border_t_1().border_color(c(LINE)).text_size(px(12.)).text_color(c(MUT)).children(git)
            .child(div().id("st-prob").role(Role::Button).h_full().px(px(8.)).flex().items_center().gap(px(5.)).cursor_pointer().hover(|s| s.bg(c(SELECT))).on_click(cx.listener(|this, _, _, cx| { (this.panel, this.panel_open) = (Panel::Problems, true); cx.notify() }))
                .child(icon(I::CircleX, 12., MUT)).child(e.to_string()).child(icon(I::TriangleAlert, 12., MUT)).child(w.to_string()))
            .child(div().flex_1().min_w_0().px(px(10.)).truncate().children(self.message.as_ref().map(|(t, bad)| div().truncate().text_color(c(if *bad { RED } else { INK })).child(t.clone()))))
            .children(self.update_pill(cx))
            .children(file)
            .child(item("st-ram", Cmd::Processes, cx).ml(px(8.)).text_color(c(if over { RED } else { MUT })).child(format!("{} / {}", bytes(ram), bytes(self.policy.budget))))
    }

    fn palette(&self, cx: &mut Cx) -> Option<AnyElement> {
        let p = self.palette.as_ref()?;
        let n = p.shown.len();
        let free = matches!(p.mode, Mode::Line | Mode::Rename | Mode::NewFile | Mode::NewFolder | Mode::RenameFile | Mode::Market | Mode::NewAccount | Mode::NewBranch | Mode::ScanPull);
        let list = uniform_list("palette-list", n, cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
            let Some(p) = &this.palette else { return vec![] };
            range.filter_map(|i| {
                let (a, b, _) = p.all.get(*p.shown.get(i)?)?;
                let (name, dir) = if p.mode == Mode::Files { let q = Path::new(a.as_ref()); (name_of(q).into(), dir_of(q).into()) } else { (a.clone(), b.clone()) };
                Some(row(("pick", i), i == p.index).h(px(30.)).role(Role::ListBoxOption).aria_label(a.clone()).on_click(cx.listener(move |this, _, w, cx| { if let Some(p) = &mut this.palette { p.index = i } this.accept(w, cx) }))
                    .when(p.mode == Mode::Files, |d| d.child(file_icon(Path::new(a.as_ref()), 14.)))
                    .child(div().flex_none().max_w(px(420.)).truncate().child(name)).when(p.mode != Mode::Files, |d| d.child(div().flex_1())).child(faint(dir)))
            }).collect()
        })).track_scroll(&p.scroll).h(px((n as f32 * 30.).min(390.)));
        Some(div().id("palette-back").absolute().inset_0().flex().items_start().justify_center().pt(px(44.)).occlude().on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.dismiss(w, cx)))
            .child(div().id("palette").key_context("Palette").role(Role::Dialog).aria_label(t("Bảng chọn")).w(px(620.)).h_auto().max_h(px(460.)).flex().flex_col().rounded(px(8.)).bg(c(SIDE)).border_1().border_color(c(0x474d55)).shadow_lg().overflow_hidden()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .capture_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| {
                    let by = match e.keystroke.key.as_str() { "down" => 1, "up" => -1, "pagedown" => 10, "pageup" => -10, _ => return };
                    cx.stop_propagation();
                    this.move_pick(by, cx);
                }))
                .child(div().p(px(8.)).child(Input::new(&self.palette_input)))
                .map(|d| if n > 0 { d.child(list) } else if free { d.child(note(t("Enter để xác nhận, Esc để huỷ"))) } else { d.child(note(t("Không có mục nào khớp"))) }))
            .into_any_element())
    }
}
