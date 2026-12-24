//! Vẽ terminal và nhận phím, kể cả bộ gõ tiếng Việt.
use crate::ui::*;
use esu_core::term::{Rgb, Screen, Terminal};
use gpui_kit::*;
use std::ops::Range;

const SIZE: f32 = 13.;
const LEADING: f32 = 18.;
/// Đủ 16 màu ANSI, chỉnh cho dễ đọc trên nền của IDE.
const ANSI: [u32; 16] = [
    0x2d3137, 0xf07f76, 0x7fd1a0, 0xf2c14e, 0x8ab4f8, 0xcf9cf0, 0x7fd6e0, 0xc9ced3, 0x6b737c, 0xff9a90, 0x9be3b8, 0xffd675, 0xa9c8ff,
    0xe0b8ff, 0x9fe8f0, 0xffffff,
];

pub struct TermView {
    pub term: Terminal,
    pub title: String,
    pub exited: bool,
    focus: FocusHandle,
    screen: Screen,
    marked: String,
    cell: Pixels,
    origin: Point<Pixels>,
    selecting: bool,
    wheel: f32,
}

impl TermView {
    pub fn new(term: Terminal, title: String, cx: &mut Context<Self>) -> Self {
        let screen = term.screen();
        Self {
            term, title, exited: false, focus: cx.focus_handle(), screen, marked: String::new(), cell: px(8.), origin: Point::default(),
            selecting: false, wheel: 0.,
        }
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.screen = self.term.screen();
        cx.notify();
    }

    fn at(&self, p: Point<Pixels>) -> (usize, usize) {
        let d = p - self.origin;
        ((f32::from(d.y).max(0.) / LEADING) as usize, (f32::from(d.x).max(0.) / f32::from(self.cell)) as usize)
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if let Some(s) = self.term.selection() { cx.write_to_clipboard(ClipboardItem::new_string(s)) }
    }

    fn paste_text(&self, cx: &mut Context<Self>) {
        if let Some(s) = cx.read_from_clipboard().and_then(|i| i.text()) { self.term.paste(&s) }
    }

    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        let m = k.modifiers;
        // Linux và Windows: Ctrl+C là ngắt chương trình, nên chép và dán dùng Ctrl+Shift.
        if m.platform || (!cfg!(target_os = "macos") && m.control && m.shift) {
            match k.key.as_str() {
                "c" => self.copy(cx),
                "v" => self.paste_text(cx),
                "k" => self.term.input("\x0c"),
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        // Đang gõ dở bằng bộ gõ thì để hệ điều hành xử lý phím.
        if !self.marked.is_empty() {
            return;
        }
        let Some(bytes) = encode(k, self.term.app_cursor()) else { return };
        self.term.clear_selection();
        self.term.input(bytes);
        cx.stop_propagation();
    }
}

/// Phím điều khiển sang mã terminal. `None`: phím chữ, đi qua bộ gõ.
fn encode(k: &Keystroke, app: bool) -> Option<Vec<u8>> {
    let m = k.modifiers;
    let modifier = 1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.control);
    let arrow = |c: char| match (modifier, app) {
        (1, true) => format!("\x1bO{c}"),
        (1, false) => format!("\x1b[{c}"),
        _ => format!("\x1b[1;{modifier}{c}"),
    };
    let tilde = |n: u8| if modifier == 1 { format!("\x1b[{n}~") } else { format!("\x1b[{n};{modifier}~") };
    let s = match k.key.as_str() {
        "enter" if m.shift || m.alt => "\x1b\r".into(),
        "enter" => "\r".into(),
        "backspace" if m.alt => "\x1b\x7f".into(),
        "backspace" => "\x7f".into(),
        "tab" if m.shift => "\x1b[Z".into(),
        "tab" => "\t".into(),
        "escape" => "\x1b".into(),
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" if m.alt && !m.shift => "\x1bf".into(),
        "left" if m.alt && !m.shift => "\x1bb".into(),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "home" => arrow('H'),
        "end" => arrow('F'),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "space" if m.control => "\0".into(),
        key if m.control => {
            let c = key.chars().next().filter(|_| key.len() == 1)?.to_ascii_lowercase();
            let b = match c {
                'a'..='z' => c as u8 - b'a' + 1,
                '[' => 27,
                '\\' => 28,
                ']' => 29,
                '_' | '/' => 31,
                _ => return None,
            };
            let mut v = if m.alt { vec![27] } else { vec![] };
            v.push(b);
            return Some(v);
        }
        _ => return None,
    };
    Some(s.into_bytes())
}

impl Focusable for TermView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for TermView {
    fn text_for_range(&mut self, _: Range<usize>, _: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        None
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let n = self.marked.encode_utf16().count();
        Some(UTF16Selection { range: n..n, reversed: false })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        cx.notify();
    }
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        if !text.is_empty() {
            self.term.clear_selection();
            self.term.input(text.as_bytes());
        }
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self, _: Option<Range<usize>>, text: &str, _: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>,
    ) {
        self.marked = text.into();
        cx.notify();
    }
    fn bounds_for_range(&mut self, _: Range<usize>, b: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let (r, col) = self.screen.cursor?;
        let at = point(b.origin.x + self.cell * col as f32, b.origin.y + px(LEADING * r as f32));
        Some(Bounds::new(at, size(self.cell, px(LEADING))))
    }
    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

fn colour(c_: Rgb) -> Hsla {
    match c_ {
        Rgb::Ansi(i) => c(ANSI[i as usize & 15]),
        Rgb::True(r, g, b) => c(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)),
    }
}

impl Render for TermView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let focus = self.focus.clone();
        let focused = focus.is_focused(window);
        div()
            .id("terminal")
            .role(Role::Terminal)
            .aria_label("Terminal")
            .size_full()
            .bg(c(DEEP))
            .pl(px(10.))
            .pt(px(4.))
            .track_focus(&self.focus)
            .key_context("Terminal")
            // Từ menu Sửa.
            .on_action(cx.listener(|this, _: &gpui_kit::component::input::Copy, _, cx| this.copy(cx)))
            .on_action(cx.listener(|this, _: &gpui_kit::component::input::Paste, _, cx| this.paste_text(cx)))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, w, cx| {
                w.focus(&this.focus, cx);
                let (r, col) = this.at(e.position);
                this.term.clear_selection();
                this.term.select(r, col, true);
                this.selecting = true;
                this.refresh(cx);
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.selecting && e.dragging() {
                    let (r, col) = this.at(e.position);
                    this.term.select(r, col, false);
                    this.refresh(cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.selecting = false))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                this.wheel += f32::from(e.delta.pixel_delta(px(LEADING)).y) / LEADING;
                let n = this.wheel.trunc();
                this.wheel -= n;
                if n != 0. {
                    this.term.scroll(n as i32);
                    this.refresh(cx);
                }
            }))
            .child(
                canvas(
                    {
                        let view = view.clone();
                        move |b: Bounds<Pixels>, window: &mut Window, cx: &mut App| {
                            let run = TextRun { len: 10, font: font(mono()), color: c(INK), ..Default::default() };
                            let cell = window.text_system().shape_line("MMMMMMMMMM".into(), px(SIZE), &[run], None).width / 10.;
                            view.update(cx, |v, _| {
                                v.cell = cell;
                                v.origin = b.origin;
                                let cols = (f32::from(b.size.width) / f32::from(cell)) as u16;
                                let rows = (f32::from(b.size.height) / LEADING) as u16;
                                if cols > 2 && rows > 0 {
                                    v.term.resize(cols, rows);
                                }
                                (v.screen.clone(), v.marked.clone(), cell)
                            })
                        }
                    },
                    move |b, (screen, marked, cell), window, cx| {
                        window.handle_input(&focus, ElementInputHandler::new(b, view), cx);
                        let at = |r: usize, col: usize| point(b.origin.x + cell * col as f32, b.origin.y + px(LEADING * r as f32));
                        for (r, row) in screen.rows.iter().enumerate() {
                            let mut col = 0;
                            for run in row {
                                let bg = if run.selected { Some(c(BLUE).opacity(0.3)) } else { run.bg.map(colour) };
                                if let Some(bg) = bg {
                                    window.paint_quad(fill(Bounds::new(at(r, col), size(cell * run.cells as f32, px(LEADING))), bg));
                                }
                                if !run.text.trim().is_empty() {
                                    let mut f = font(mono());
                                    if run.bold {
                                        f.weight = FontWeight::BOLD;
                                    }
                                    if run.italic {
                                        f.style = FontStyle::Italic;
                                    }
                                    let fg = run.fg.map_or(c(INK), colour);
                                    let t = TextRun {
                                        len: run.text.len(),
                                        font: f,
                                        color: if run.dim { fg.opacity(0.65) } else { fg },
                                        underline: run.underline.then(|| UnderlineStyle { thickness: px(1.), color: Some(fg), wavy: false }),
                                        ..Default::default()
                                    };
                                    // Ép bề rộng ô khi mỗi ký tự chiếm đúng một ô, để cột luôn thẳng.
                                    let even = run.text.chars().count() == run.cells;
                                    let line = window.text_system().shape_line(run.text.clone().into(), px(SIZE), &[t], even.then_some(cell));
                                    let _ = line.paint(at(r, col), px(LEADING), TextAlign::Left, None, window, cx);
                                }
                                col += run.cells;
                            }
                        }
                        let Some((r, col)) = screen.cursor else { return };
                        if !marked.is_empty() {
                            let t = TextRun {
                                len: marked.len(), font: font(mono()), color: c(INK), background_color: Some(c(SELECT)),
                                underline: Some(UnderlineStyle { thickness: px(1.), color: Some(c(ACC)), wavy: false }), ..Default::default()
                            };
                            let line = window.text_system().shape_line(marked.into(), px(SIZE), &[t], None);
                            let _ = line.paint(at(r, col), px(LEADING), TextAlign::Left, None, window, cx);
                        } else {
                            let cursor = Bounds::new(at(r, col), size(cell, px(LEADING)));
                            window.paint_quad(if focused { fill(cursor, c(ACC).opacity(0.55)) } else { outline(cursor, c(MUT), BorderStyle::Solid) });
                        }
                    },
                )
                .size_full(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::encode;
    use gpui_kit::Keystroke;

    #[test]
    fn keys() {
        let k = |s: &'static str| encode(&Keystroke::parse(s).unwrap(), false).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(k("ctrl-c").as_deref(), Some("\x03"));
        assert_eq!(k("up").as_deref(), Some("\x1b[A"));
        assert_eq!(k("shift-up").as_deref(), Some("\x1b[1;2A"));
        assert_eq!(k("shift-tab").as_deref(), Some("\x1b[Z"));
        assert_eq!(k("alt-left").as_deref(), Some("\x1bb"));
        assert_eq!(k("a"), None);
        assert_eq!(encode(&Keystroke::parse("up").unwrap(), true).unwrap(), b"\x1bOA");
    }
}
