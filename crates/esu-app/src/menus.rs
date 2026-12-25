//! Thanh menu, bảng thông tin phiên bản và hộp hỏi, cùng một kiểu trên mọi hệ điều hành.
use crate::app::*;
use crate::i18n::{t, tr};
use crate::ui::*;
use crate::view::Cx;
use gpui_kit::component::GlobalState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::component::input::*;
use gpui_kit::component::menu::AppMenuBar;
use gpui_kit::*;
use std::sync::{Arc, LazyLock};

actions!(esu, [Quit, Minimize, Zoom, FullScreen, HideApp, HideOthers, ShowAll, NextChoice, PrevChoice]);

/// Dựng lại thanh menu; gọi khi đổi ngôn ngữ.
pub fn set(cx: &mut App) {
    let item = |c: Cmd| {
        let n = COMMANDS.iter().find(|x| x.0 == c).map_or("", |x| x.1);
        MenuItem::action(t(n).split(": ").last().unwrap_or(n).to_string(), Do(c))
    };
    let line = MenuItem::separator;
    // Hai lệnh này không được gpui-component xuất ra, nên gọi theo tên.
    let cursor = |name: &'static str, action: &str| cx.build_action(action, None).ok().map(|action| MenuItem::Action { name: name.into(), action, os_action: None, checked: false, disabled: false });
    let cursors = [cursor(t("Thêm con trỏ phía trên"), "input::AddCursorAbove"), cursor(t("Thêm con trỏ phía dưới"), "input::AddCursorBelow")];
    let menu = |name: &'static str, items: Vec<MenuItem>| Menu { name: name.into(), items, disabled: false };
    let mac = cfg!(target_os = "macos");
    let mut app = vec![item(Cmd::About), item(Cmd::Update), line(), item(Cmd::Settings), item(Cmd::Language), item(Cmd::Theme), item(Cmd::Extensions), line()];
    if mac {
        app.extend([MenuItem::action(t("Ẩn Esu IDE"), HideApp), MenuItem::action(t("Ẩn các app khác"), HideOthers), MenuItem::action(t("Hiện tất cả"), ShowAll), line()]);
    }
    app.push(MenuItem::action(t("Thoát Esu IDE"), Quit));
    let mut select = vec![MenuItem::os_action(t("Chọn tất cả"), SelectAll, OsAction::SelectAll), line()];
    select.extend(cursors.into_iter().flatten());
    select.extend([
        line(), MenuItem::action(t("Chọn tới đầu dòng"), SelectToStartOfLine), MenuItem::action(t("Chọn tới cuối dòng"), SelectToEndOfLine),
        MenuItem::action(t("Chọn tới đầu file"), SelectToStart), MenuItem::action(t("Chọn tới cuối file"), SelectToEnd),
    ]);
    let all = vec![
        menu("Esu IDE", app),
        menu(t("Tệp"), vec![
            item(Cmd::OpenFolder), item(Cmd::NewFile), item(Cmd::QuickOpen), line(), item(Cmd::Save), item(Cmd::SaveAll), line(),
            item(Cmd::DeleteFile), line(), item(Cmd::CloseTab), line(), MenuItem::action(t("Cho dự án ngủ"), Do(Cmd::SleepProject)), MenuItem::action(t("Đóng dự án"), Do(Cmd::RemoveProject)),
        ]),
        menu(t("Sửa"), vec![
            MenuItem::os_action(t("Hoàn tác"), Undo, OsAction::Undo), MenuItem::os_action(t("Làm lại"), Redo, OsAction::Redo), line(),
            MenuItem::os_action(t("Cắt"), Cut, OsAction::Cut), MenuItem::os_action(t("Chép"), Copy, OsAction::Copy), MenuItem::os_action(t("Dán"), Paste, OsAction::Paste), line(),
            MenuItem::action(t("Tìm"), Search), MenuItem::action(t("Thay thế"), Replace), item(Cmd::Search), line(),
            MenuItem::action(t("Thụt vào"), Indent), MenuItem::action(t("Thụt ra"), Outdent), item(Cmd::Format), item(Cmd::Rename), item(Cmd::UndoRename),
        ]),
        menu(t("Chọn"), select),
        menu(t("Xem"), vec![
            item(Cmd::Commands), line(), item(Cmd::Explorer), item(Cmd::Search), item(Cmd::Git), item(Cmd::Debug), item(Cmd::Security), line(),
            item(Cmd::Overview), item(Cmd::Processes), item(Cmd::Graph), item(Cmd::AgentGraph), line(),
            item(Cmd::Read), item(Cmd::ReadBeside), item(Cmd::Browse), item(Cmd::Simulator), line(), item(Cmd::ToggleSide), item(Cmd::TogglePanel), item(Cmd::ToggleChat), line(), MenuItem::action(t("Toàn màn hình"), FullScreen),
        ]),
        menu(t("Đi tới"), vec![
            item(Cmd::QuickOpen), item(Cmd::Symbols), item(Cmd::AllSymbols), item(Cmd::GotoLine), line(), MenuItem::action(t("Đi tới định nghĩa"), GoToDefinition), item(Cmd::References), line(),
            item(Cmd::NextTab), item(Cmd::PrevTab), line(), item(Cmd::Branch), item(Cmd::Github),
        ]),
        menu(t("Chạy"), vec![
            item(Cmd::StartDebug), item(Cmd::StopDebug), item(Cmd::StepOver), item(Cmd::StepIn), item(Cmd::StepOut), item(Cmd::Breakpoint), line(), item(Cmd::RunTask), line(),
            item(Cmd::ScanCves), item(Cmd::ScanCode), item(Cmd::ScanSecrets), item(Cmd::ScanMalware), item(Cmd::ScanPull),
        ]),
        menu("Claude", vec![
            item(Cmd::NewChat), item(Cmd::History), item(Cmd::StopClaude), line(), item(Cmd::ClaudeMode), item(Cmd::Mcp), item(Cmd::AgentGraph), line(),
            item(Cmd::OpenInClaude), item(Cmd::OpenInDesktop), line(), item(Cmd::Account), item(Cmd::NewAccount),
        ]),
        menu("Terminal", vec![item(Cmd::NewTerminal), item(Cmd::CloseTerminal), line(), item(Cmd::RunTask)]),
        menu(t("Cửa sổ"), vec![MenuItem::action(t("Thu nhỏ"), Minimize), MenuItem::action(t("Phóng to"), Zoom)]),
        menu(t("Trợ giúp"), vec![item(Cmd::Commands), line(), item(Cmd::Licenses), item(Cmd::Update), item(Cmd::About)]),
    ];
    cx.set_menus(all);
    if !mac && let Some(all) = cx.get_menus() {
        GlobalState::global_mut(cx).set_app_menus(all);
    }
}

/// Thanh menu trong thanh tiêu đề. macOS đã có thanh menu của hệ thống.
pub fn bar(cx: &mut App) -> Option<Entity<AppMenuBar>> {
    (!cfg!(target_os = "macos")).then(|| AppMenuBar::new(cx))
}

fn logo(size: f32) -> impl IntoElement {
    static LOGO: LazyLock<Arc<Image>> = LazyLock::new(|| Arc::new(Image::from_bytes(ImageFormat::Svg, include_bytes!("../../../assets/icon.svg").to_vec())));
    img(LOGO.clone()).size(px(size)).flex_none()
}

/// Lớp phủ tối và khung hộp thoại ở giữa.
fn modal(label: SharedString, width: f32) -> (Stateful<Div>, Stateful<Div>) {
    let back = div().id("modal-back").absolute().inset_0().flex().items_center().justify_center().bg(gpui::black().opacity(0.45)).occlude();
    let card = div().id("modal").role(Role::Dialog).aria_label(label).w(px(width)).flex().flex_col().rounded(px(10.)).bg(c(SIDE)).border_1().border_color(c(0x474d55)).shadow_lg().text_color(c(INK)).text_size(px(13.)).overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    (back, card)
}

impl Esu {
    pub fn about_box(&self, cx: &mut Cx) -> Option<AnyElement> {
        if !self.about { return None }
        let facts = about();
        let (back, card) = modal(t("Thông tin về Esu IDE").into(), 420.);
        let rows = facts.iter().map(|(k, v)| {
            div().flex().items_center().justify_between().gap(px(16.)).h(px(30.)).px(px(12.)).border_b_1().border_color(c(LINE))
                .child(div().flex_none().text_color(c(MUT)).child(*k)).child(div().min_w_0().truncate().child(v.clone()))
        });
        let text = format!("Esu IDE\n{}", facts.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("\n"));
        let card = card
            .child(div().flex().items_center().gap(px(14.)).p(px(20.)).pb(px(14.)).child(logo(64.))
                .child(div().flex_1().min_w_0().flex().flex_col().gap(px(3.)).child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Esu IDE"))
                    .child(div().text_color(c(MUT)).child(t("Nhiều dự án, nhiều tài khoản Claude, ít RAM")))))
            .child(div().mx(px(20.)).rounded(px(6.)).border_1().border_b_0().border_color(c(LINE)).overflow_hidden().children(rows))
            .child(div().flex().items_center().gap(px(8.)).p(px(20.)).pt(px(16.))
                .child(button("about-licenses", t("Phần mềm đi kèm"), false).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::Licenses, w, cx))))
                .child(div().flex_1())
                .child(button("about-copy", if self.about_copied { t("Đã chép") } else { t("Chép thông tin") }, false).on_click(cx.listener(move |this, _, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(text.clone())); this.about_copied = true; cx.notify() })))
                .child(button("about-close", t("Đóng"), true).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::Dismiss, w, cx)))));
        Some(back.on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.run(Cmd::Dismiss, w, cx))).child(card).into_any_element())
    }
}

/// Hộp hỏi của IDE. Mở ra thì chọn sẵn nút đầu, giống macOS: các câu hỏi khó hoàn tác đặt "Huỷ" ở đầu.
struct Ask {
    level: PromptLevel,
    message: String,
    detail: Option<String>,
    labels: Vec<SharedString>,
    /// Nút đang chọn, là nút Enter sẽ bấm.
    on: usize,
    focus: FocusHandle,
}

impl Ask {
    /// Nút bỏ qua, để Esc bấm hộ.
    fn cancel(&self) -> usize {
        self.labels.iter().position(|l| l == t("Huỷ")).unwrap_or(0)
    }

    /// Việc chính (nút đầu tiên không phải Huỷ), và thứ tự các nút trên màn hình.
    fn order(&self) -> (Option<usize>, Vec<usize>) {
        let cancel = self.cancel();
        let main = (0..self.labels.len()).find(|i| *i != cancel || self.labels.len() == 1);
        let mut order: Vec<usize> = (0..self.labels.len()).filter(|i| Some(*i) != main).collect();
        order.sort_by_key(|i| *i == cancel);
        order.extend(main);
        (main, order)
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let order = self.order().1;
        let at = order.iter().position(|i| *i == self.on).unwrap_or(0) as isize;
        self.on = order[(at + by).rem_euclid(order.len() as isize) as usize];
        cx.notify();
    }
}

impl EventEmitter<PromptResponse> for Ask {}

impl Focusable for Ask {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Ask {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (back, card) = modal(self.message.clone().into(), 440.);
        let risky = !matches!(self.level, PromptLevel::Info);
        let (main, order) = self.order();
        let buttons = order.into_iter().map(|i| {
            button(("ask", i), self.labels[i].clone(), Some(i) == main).h(px(30.)).px(px(14.)).when(i == self.on, |d| d.border_2().border_color(c(INK))).on_click(cx.listener(move |_, _, _, cx| cx.emit(PromptResponse(i))))
        }).collect::<Vec<_>>();
        // Tab phải ở lại trong hộp: ra ngoài thì phím tắt chạy vào app đang bị che.
        back.track_focus(&self.focus).key_context("Ask")
            .on_action(cx.listener(|this, _: &NextChoice, _, cx| this.step(1, cx)))
            .on_action(cx.listener(|this, _: &PrevChoice, _, cx| this.step(-1, cx)))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, _, cx| match e.keystroke.key.as_str() {
                "enter" | "space" => cx.emit(PromptResponse(this.on)),
                "escape" => { let i = this.cancel(); cx.emit(PromptResponse(i)) }
                _ => {}
            }))
            .child(card.p(px(20.)).gap(px(16.))
                .child(div().flex().gap(px(14.)).child(if risky { icon(assets::IconName::TriangleAlert, 22., YEL).into_any_element() } else { logo(32.).into_any_element() })
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(6.)).child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(self.message.clone()))
                        .children(self.detail.clone().map(|d| div().text_color(c(MUT)).line_height(px(19.)).child(d)))))
                .child(div().flex().justify_end().gap(px(8.)).children(buttons)))
    }
}

pub fn ask(level: PromptLevel, message: &str, detail: Option<&str>, actions: &[PromptButton], handle: PromptHandle, window: &mut Window, cx: &mut App) -> RenderablePromptHandle {
    let view = cx.new(|cx| Ask { level, message: message.into(), detail: detail.map(Into::into), labels: actions.iter().map(|a| a.label().clone()).collect(), on: 0, focus: cx.focus_handle() });
    handle.with_view(view, window, cx)
}

/// Số phiên bản, kèm mã commit và ngày khi là bản phát hành.
pub fn version() -> String {
    let v = env!("CARGO_PKG_VERSION");
    option_env!("ESU_BUILD").filter(|b| !b.is_empty()).map_or_else(|| format!("{v} (dev)"), |b| format!("{v} ({b})"))
}

fn about() -> Vec<(&'static str, SharedString)> {
    let (commit, day) = option_env!("ESU_BUILD").and_then(|b| b.split_once(", ")).unwrap_or(("dev", ""));
    let os = match std::env::consts::OS { "macos" => "macOS", "linux" => "Linux", "windows" => "Windows", o => o };
    let chip = match std::env::consts::ARCH { "aarch64" => "ARM64", "x86_64" => "x64", a => a };
    let mut out = vec![(t("Phiên bản"), env!("CARGO_PKG_VERSION").into()), (t("Bản dựng"), if day.is_empty() { commit.into() } else { tr!("{commit}, ngày {day}").into() })];
    out.push((t("Hệ điều hành"), format!("{os} {chip}").into()));
    out
}
