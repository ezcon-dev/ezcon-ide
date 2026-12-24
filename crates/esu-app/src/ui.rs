//! Màu và mảnh giao diện nhỏ dùng chung, theo mockup đã duyệt.
use crate::i18n::{t, tr};
use esu_ext::manifest::{self, COLOURS};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Theme, ThemeMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::Duration;

pub const BG: u32 = 0x17191c;
pub const SIDE: u32 = 0x1d2024;
pub const DEEP: u32 = 0x111315;
pub const LINE: u32 = 0x2d3137;
pub const HOVER: u32 = 0x262a2f;
pub const SELECT: u32 = 0x2f343a;
pub const INK: u32 = 0xe6e8ea;
pub const MUT: u32 = 0xa0a7af;
pub const ACC: u32 = 0xff8a5c;
pub const GRN: u32 = 0x7fd1a0;
pub const RED: u32 = 0xff9a90;
pub const YEL: u32 = 0xf2c14e;
pub const BLUE: u32 = 0x8ab4f8;
static MONO: std::sync::OnceLock<SharedString> = std::sync::OnceLock::new();
/// Font đều nét của hệ. Thư viện giao diện đã đổi sang font khác khi máy không có font mặc định.
pub fn mono() -> SharedString {
    MONO.get().cloned().unwrap_or_default()
}
const ACCOUNTS: [u32; 6] = [0x8ab4f8, 0xf2c14e, 0xcf9cf0, 0x7fd1a0, 0xff9a90, 0x7fd6e0];

/// Màu đang dùng, theo thứ tự của `esu_ext::manifest::COLOURS`.
const DARK: [u32; 13] = [BG, SIDE, DEEP, LINE, HOVER, SELECT, INK, MUT, ACC, GRN, RED, YEL, BLUE];
const LIGHT: [u32; 13] = [0xffffff, 0xf5f5f4, 0xebebe9, 0xd9d9d6, 0xe8e8e6, 0xdcdcd9, 0x1f2328, 0x5d646c, 0xc2502a, 0x1f7a45, 0xb3261e, 0x8a6100, 0x1a5fb4];
static NOW: [AtomicU32; 13] = [const { AtomicU32::new(0) }; 13];
static CUSTOM: AtomicBool = AtomicBool::new(false);

pub const THEMES: [&str; 2] = ["Esu Dark", "Esu Light"];

/// Chọn bộ màu có sẵn, hoặc bộ màu của extension; màu nào thiếu lấy theo Esu Dark.
pub fn palette(name: &str, colours: Option<&BTreeMap<String, String>>) {
    let base = if colours.is_none() && name == THEMES[1] { LIGHT } else { DARK };
    for (i, k) in COLOURS.iter().enumerate() {
        let v = colours.and_then(|x| manifest::colour(x.get(*k)?)).unwrap_or(base[i]);
        NOW[i].store(v, Relaxed);
    }
    CUSTOM.store(colours.is_some() || base == LIGHT, Relaxed);
}

/// Màu trong mã nguồn là màu của Esu Dark; bộ màu khác thì đổi sang vai trò tương ứng.
pub fn c(hex: u32) -> Hsla {
    if !CUSTOM.load(Relaxed) {
        return rgb(hex).into();
    }
    let at = |i: usize| NOW[i].load(Relaxed);
    let mix = |a: u32, b: u32, t: f32| {
        let f = |s: u32| ((a >> s & 255) as f32 * (1. - t) + (b >> s & 255) as f32 * t) as u32;
        f(16) << 16 | f(8) << 8 | f(0)
    };
    rgb(match hex {
        0x2a2e34 => at(5),
        0x474d55 | 0x59616a | 0x3a4048 => mix(at(3), at(7), 0.3),
        0x8f979f => at(7),
        0x3a2a22 => mix(at(0), at(8), 0.15),
        0x3a2422 | 0x4a2320 => mix(at(0), at(10), 0.16),
        0xff9d76 => mix(at(8), at(6), 0.15),
        // Chữ trên nền màu nhấn.
        0x1d0f08 => if luma(at(8)) > 140. { hex } else { 0xffffff },
        _ => DARK.iter().position(|d| *d == hex).map_or(hex, at),
    }).into()
}

/// Màu riêng của biểu tượng: nền sáng thì làm đậm lại cho dễ nhìn.
pub fn tint(hex: u32) -> Hsla {
    if CUSTOM.load(Relaxed) && luma(NOW[0].load(Relaxed)) > 140. && !DARK.contains(&hex) {
        let f = |s: u32| ((hex >> s & 255) as f32 * 0.58) as u32;
        return rgb(f(16) << 16 | f(8) << 8 | f(0)).into();
    }
    c(hex)
}

fn luma(v: u32) -> f32 {
    0.3 * (v >> 16 & 255) as f32 + 0.59 * (v >> 8 & 255) as f32 + 0.11 * (v & 255) as f32
}

pub fn account_colour(ix: usize) -> u32 {
    ACCOUNTS[ix % ACCOUNTS.len()]
}

pub fn theme(cx: &mut App) {
    let light = CUSTOM.load(Relaxed) && luma(NOW[0].load(Relaxed)) > 128.;
    Theme::change(if light { ThemeMode::Light } else { ThemeMode::Dark }, None, cx);
    Theme::update(cx, |t| {
        let k = &mut t.colors;
        (k.background, k.foreground) = (c(BG), c(INK));
        (k.border, k.input) = (c(LINE), c(0x474d55));
        (k.muted, k.muted_foreground) = (c(SIDE), c(MUT));
        (k.popover, k.popover_foreground) = (c(SIDE), c(INK));
        (k.primary, k.primary_foreground) = (c(ACC), c(0x1d0f08));
        (k.title_bar, k.title_bar_border) = (c(DEEP), c(LINE));
        (k.list_active, k.list_hover) = (c(SELECT), c(HOVER));
        (k.table, k.table_even, k.table_head, k.table_head_foreground) = (c(BG), c(INK).opacity(0.03), c(SIDE), c(MUT));
        (k.table_row_border, k.table_hover, k.table_active, k.table_active_border) = (c(LINE), c(HOVER), c(SELECT), c(ACC));
        (k.accent, k.accent_foreground) = (c(SELECT), c(INK));
        (k.caret, k.ring, k.link) = (c(ACC), c(ACC), c(BLUE));
        k.selection = c(BLUE).opacity(0.28);
        let h = std::sync::Arc::make_mut(&mut t.highlight_theme);
        (h.style.editor_background, h.style.editor_gutter_background, h.style.editor_active_line) = (Some(c(BG)), Some(c(BG)), Some(c(INK).opacity(0.05)));
        let _ = MONO.set(t.mono_font_family.clone());
        t.mono_font_size = px(13.);
        t.font_size = px(13.);
    });
}

pub fn icon(name: IconName, size: f32, colour: u32) -> Icon {
    Icon::from(name).size(px(size)).text_color(c(colour))
}

/// Hoạt ảnh lặp do card đồ hoạ tự di chuyển, không dựng lại giao diện ở mỗi khung hình.
fn moving(size: f32, colour: u32, shape: &str, motion: TimedTransformation) -> Svg {
    let image = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {size} {size}">{shape}</svg>"#);
    svg().data(image.as_bytes()).size(px(size)).flex_none().text_color(c(colour)).with_timed_transformation(motion.with_max_fps(30.))
}

/// Viền lan ra rồi mờ dần quanh ô 40 px.
pub fn ripple(colour: u32, period: u64) -> Svg {
    moving(40., colour, r#"<rect x="1" y="1" width="38" height="38" rx="8" fill="none" stroke="black" stroke-width="2"/>"#,
        TimedTransformation::new(Duration::from_millis(period)).from(Transformation::alpha(0.9)).to(Transformation::scale(size(1.3, 1.3)).with_alpha(0.)))
}

/// Ba chấm nhấp nhô như sóng: mỗi chấm đi một vòng tròn nhỏ, lệch pha nhau.
pub fn wave(colour: u32) -> Div {
    div().w(px(30.)).h(px(13.)).rounded_full().bg(c(DEEP)).flex().items_center().justify_center().children([0.66, 0.33, 0.].map(|at| {
        moving(9., colour, r#"<circle cx="4.5" cy="2.3" r="2.1" fill="black"/>"#, TimedTransformation::rotation(Duration::from_millis(1100), Transformation::rotate(percentage(at))))
    }))
}

/// Một chấm nhún lên xuống.
pub fn bob(colour: u32) -> Svg {
    moving(10., colour, r#"<circle cx="5" cy="5" r="5" fill="black"/>"#,
        TimedTransformation::new(Duration::from_millis(1000)).from(Transformation::translate(point(px(0.), px(1.)))).to(Transformation::translate(point(px(0.), px(-4.)))).alternate().with_easing(Easing::EaseInOut))
}

pub fn dot(colour: u32) -> Div {
    div().size(px(8.)).rounded_full().bg(c(colour)).flex_none()
}

/// Nút chữ. `main` là hành động chính, chỉ dùng một lần trong mỗi khung.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, main: bool) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .items_center()
        .justify_center()
        .px(px(10.))
        .h(px(26.))
        .flex_none()
        .rounded(px(5.))
        .border_1()
        .text_size(px(12.))
        .cursor_pointer()
        .map(|d| {
            if main {
                d.bg(c(ACC)).border_color(c(ACC)).text_color(c(0x1d0f08)).font_weight(FontWeight::SEMIBOLD).hover(|s| s.bg(c(0xff9d76)))
            } else {
                d.border_color(c(0x474d55)).text_color(c(INK)).hover(|s| s.bg(c(HOVER)))
            }
        })
        .child(label)
}

pub fn icon_button(id: impl Into<ElementId>, name: IconName, label: &'static str) -> Stateful<Div> {
    tinted_button(id, name, label, MUT)
}

pub fn tinted_button(id: impl Into<ElementId>, name: IconName, label: &'static str, colour: u32) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .size(px(24.))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .hover(|s| s.bg(c(SELECT)))
        .tooltip(move |w, cx| gpui_kit::component::tooltip::Tooltip::new(label).build(w, cx))
        .child(icon(name, 14., colour))
}

pub fn heading(text: impl Into<SharedString>) -> Div {
    div().px(px(14.)).py(px(8.)).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(c(MUT)).flex_none().child(text.into())
}

pub fn note(text: impl Into<SharedString>) -> Div {
    div().px(px(14.)).py(px(6.)).text_size(px(12.)).line_height(px(18.)).text_color(c(MUT)).child(text.into())
}

pub fn bytes(n: u64) -> String {
    match n {
        0..1_048_576 => format!("{} KB", n / 1024),
        1_048_576..1_073_741_824 => format!("{} MB", n >> 20),
        _ => format!("{:.1} GB", n as f64 / 1_073_741_824.).replace('.', t(",")),
    }
}

pub fn ago(secs: i64) -> String {
    match secs {
        ..60 => t("vừa xong").into(),
        60..3600 => tr!("{} phút trước", secs / 60),
        3600..86400 => tr!("{} giờ trước", secs / 3600),
        _ => tr!("{} ngày trước", secs / 86400),
    }
}

/// Ký hiệu phím của macOS thành tên phím trên Linux và Windows.
pub fn keys(s: &str) -> SharedString {
    if cfg!(target_os = "macos") { return s.to_string().into() }
    [("⌥⌘", "Ctrl+Alt+"), ("⇧⌘", "Ctrl+Shift+"), ("⌘", "Ctrl+"), ("⌃", "Ctrl+"), ("⌥", "Alt+"), ("⇧", "Shift+")].iter().fold(s.to_string(), |s, (a, b)| s.replace(a, b)).into()
}
