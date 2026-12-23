extern crate gpui_kit as gpui;

mod accounts;
mod agents;
mod app;
mod chat;
mod chat_view;
mod cli;
mod ext;
mod file_icon;
mod git_view;
mod i18n;
mod link;
mod pages;
mod language;
mod project;
mod term_view;
mod ui;
mod view;

use app::{COMMANDS, Cmd, Do, Esu, Switch};
use gpui_kit::component::TitleBar;
use i18n::t;
use gpui_kit::component::input::GoToDefinition;
use gpui_kit::*;

fn main() {
    if cli::handled() {
        return;
    }
    app::remember_executable();
    // Mỗi tham số là một thư mục dự án.
    let open: Vec<_> = std::env::args_os().skip(1).map(Into::into).collect();
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        ui::theme(cx);
        // Hộp thoại vẽ trong cửa sổ để công cụ kiểm thử bấm được.
        #[cfg(feature = "driver")]
        cx.set_prompt_builder(fallback_prompt_renderer);
        let mut keys: Vec<KeyBinding> = vec![];
        for (c, _, k) in COMMANDS.iter().filter(|c| !c.2.is_empty()) {
            // Ô nhập có phím riêng, nên phím của IDE cũng phải khai trong đó.
            keys.push(KeyBinding::new(k, Do(*c), None));
            keys.push(KeyBinding::new(k, Do(*c), Some("Input")));
        }
        for (k, c) in [("cmd-`", Cmd::TogglePanel), ("ctrl-`", Cmd::TogglePanel), ("shift-f11", Cmd::StepOut), ("escape", Cmd::Dismiss)] {
            keys.push(KeyBinding::new(k, Do(c), None));
        }
        keys.push(KeyBinding::new("escape", Do(Cmd::Dismiss), Some("Palette > Input")));
        keys.push(KeyBinding::new("f12", GoToDefinition, Some("Input")));
        for (i, k) in ["ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8", "ctrl-9"].into_iter().enumerate() {
            keys.push(KeyBinding::new(k, Switch(i), None));
        }
        keys.push(KeyBinding::new("cmd-q", Quit, None));
        cx.bind_keys(keys);
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(900.), px(560.))),
            ..TitleBar::window_options()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
            window.set_window_title("Esu IDE");
            cx.new(|cx| Esu::new(open, window, cx))
        })
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

/// Thanh menu của macOS; gọi lại khi đổi ngôn ngữ.
pub fn menus(cx: &mut App) {
    let item = |c: Cmd| {
        let n = COMMANDS.iter().find(|x| x.0 == c).map_or("", |x| x.1);
        MenuItem::action(t(n).split(": ").last().unwrap_or(n).to_string(), Do(c))
    };
    let menu = |name: &'static str, items: Vec<MenuItem>| Menu { name: name.into(), items, disabled: false };
    cx.set_menus([
        menu("Esu IDE", vec![item(Cmd::Settings), MenuItem::separator(), MenuItem::action(t("Thoát Esu IDE"), Quit)]),
        menu("File", [Cmd::OpenFolder, Cmd::NewFile, Cmd::Save, Cmd::SaveAll, Cmd::CloseTab].map(item).into()),
        menu(t("Xem"), [Cmd::Commands, Cmd::Explorer, Cmd::Search, Cmd::Git, Cmd::Debug, Cmd::Security, Cmd::Extensions, Cmd::ToggleSide, Cmd::TogglePanel, Cmd::ToggleChat].map(item).into()),
        menu(t("Chạy"), [Cmd::StartDebug, Cmd::StopDebug, Cmd::StepOver, Cmd::StepIn, Cmd::Breakpoint, Cmd::RunTask].map(item).into()),
        menu("Terminal", [Cmd::NewTerminal, Cmd::CloseTerminal].map(item).into()),
    ]);
}

actions!(esu, [Quit]);
