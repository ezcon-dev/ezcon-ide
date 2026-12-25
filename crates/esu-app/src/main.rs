// Không mở cửa sổ dòng lệnh kèm theo app trên Windows.
#![cfg_attr(windows, windows_subsystem = "windows")]
extern crate gpui_kit as gpui;

mod accounts;
mod agents;
mod app;
mod chat;
mod chat_view;
mod cli;
mod ext;
mod file_icon;
mod file_menu;
mod git_view;
mod github;
mod hint;
mod i18n;
mod inspect;
mod link;
mod menus;
mod pages;
mod language;
mod project;
mod reader;
mod servers;
mod sim;
mod term_view;
mod ui;
mod update;
mod view;
mod web;
#[cfg(any(target_os = "macos", windows))]
mod web_shot;

use app::{COMMANDS, Cmd, Do, Esu, Switch};
use menus::*;
use gpui_kit::component::TitleBar;
use gpui_kit::component::input::{GoToDefinition, Replace};
use gpui_kit::*;

/// Phím ⌘ của macOS là Ctrl trên Linux và Windows.
fn native(k: &'static str) -> &'static str {
    // Chỉ gọi một lần cho mỗi phím lúc khởi động.
    if cfg!(target_os = "macos") { k } else { k.replace("cmd", "ctrl").leak() }
}

/// `ctrl-<chữ>` là phím của shell (Ctrl+W, Ctrl+P…): trong terminal phải để shell nhận.
fn shell_key(k: &str) -> bool {
    k == "ctrl-space" || !cfg!(target_os = "macos") && k.strip_prefix("ctrl-").is_some_and(|k| k.len() == 1 && k != "`" && k != ",")
}

fn keys_mac(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("cmd-h", HideApp, None), KeyBinding::new("cmd-alt-h", HideOthers, None), KeyBinding::new("cmd-m", Minimize, None), KeyBinding::new("ctrl-cmd-f", FullScreen, None)]);
}

/// Cảnh báo và lỗi của thư viện giao diện, ghi ra stderr. `ESU_LOG=debug` để xem nhiều hơn.
struct Log;

impl log::Log for Log {
    fn enabled(&self, _: &log::Metadata) -> bool { true }
    fn log(&self, r: &log::Record) {
        use std::io::Write;
        // Không dùng eprintln: nó panic khi stderr đã đóng.
        let _ = writeln!(std::io::stderr(), "{} {}: {}", r.level(), r.target(), r.args());
    }
    fn flush(&self) {}
}

fn main() {
    if cli::handled() {
        return;
    }
    if log::set_logger(&Log).is_ok() {
        log::set_max_level(std::env::var("ESU_LOG").ok().and_then(|l| l.parse().ok()).unwrap_or(log::LevelFilter::Warn));
    }
    app::remember_executable();
    // Mỗi tham số là một thư mục dự án.
    let open: Vec<_> = std::env::args_os().skip(1).map(Into::into).collect();
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(move |cx| {
        gpui_kit::init(cx);
        ui::theme(cx);
        cx.set_prompt_builder(menus::ask);
        let mut keys: Vec<KeyBinding> = vec![];
        for (c, _, k) in COMMANDS.iter().filter(|c| !c.2.is_empty()) {
            let k = native(k);
            // Ô nhập có phím riêng, nên phím của IDE cũng phải khai trong đó.
            keys.push(KeyBinding::new(k, Do(*c), if shell_key(k) { Some("!Terminal") } else { None }));
            keys.push(KeyBinding::new(k, Do(*c), Some("Input")));
        }
        for (k, c) in [("cmd-`", Cmd::TogglePanel), ("ctrl-`", Cmd::TogglePanel), ("escape", Cmd::Dismiss)] {
            keys.push(KeyBinding::new(native(k), Do(c), None));
        }
        keys.push(KeyBinding::new("escape", Do(Cmd::Dismiss), Some("Palette > Input")));
        keys.push(KeyBinding::new("f12", GoToDefinition, Some("Input")));
        // macOS thường dùng ctrl-space để đổi bộ gõ, nên có thêm phím thứ hai.
        keys.push(KeyBinding::new(native("cmd-i"), Do(Cmd::Suggest), Some("Input")));
        // Ô nhập vốn dùng phím này để thay thế, trùng với "Tìm trong dự án".
        keys.insert(0, KeyBinding::new("cmd-shift-f", gpui_kit::gpui::Unbind(Replace.name().into()), Some("Input")));
        keys.push(KeyBinding::new(native("cmd-alt-f"), Replace, Some("Input")));
        for (i, k) in ["ctrl-1", "ctrl-2", "ctrl-3", "ctrl-4", "ctrl-5", "ctrl-6", "ctrl-7", "ctrl-8", "ctrl-9"].into_iter().enumerate() {
            keys.push(KeyBinding::new(k, Switch(i), None));
        }
        keys.push(KeyBinding::new(native("cmd-q"), Quit, if cfg!(target_os = "macos") { None } else { Some("!Terminal") }));
        cx.bind_keys(keys);
        cx.bind_keys(file_menu::keys());
        let choice = Some("Ask");
        cx.bind_keys([KeyBinding::new("tab", NextChoice, choice), KeyBinding::new("right", NextChoice, choice), KeyBinding::new("shift-tab", PrevChoice, choice), KeyBinding::new("left", PrevChoice, choice)]);
        if cfg!(target_os = "macos") {
            keys_mac(cx);
        }
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.on_action(|_: &HideApp, cx| cx.hide());
        cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
        cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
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
            // Khớp tên file .desktop để Linux hiện đúng biểu tượng.
            app_id: Some("esu-ide".into()),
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
