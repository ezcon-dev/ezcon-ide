//! Terminal: PTY và bộ giả lập VT của Alacritty, chụp lại thành các ô để vẽ.
use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color as Ansi, CursorShape, NamedColor};
use crate::process::{Signal, signal};
use anyhow::Result;
use std::path::Path;
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};

/// Lịch sử cuộn; đủ xem lại một lần build mà không phình RAM.
const SCROLLBACK: usize = 5000;

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Màn hình đổi, cần vẽ lại.
    Dirty,
    Title(String),
    Copy(String),
    Exited,
}

#[derive(Clone)]
struct Proxy {
    tx: Sender<Event>,
    out: Arc<OnceLock<EventLoopSender>>,
}

impl EventListener for Proxy {
    fn send_event(&self, e: TermEvent) {
        let e = match e {
            TermEvent::Wakeup | TermEvent::Bell | TermEvent::MouseCursorDirty | TermEvent::CursorBlinkingChange => Event::Dirty,
            TermEvent::Title(t) => Event::Title(t),
            TermEvent::ClipboardStore(_, t) => Event::Copy(t),
            TermEvent::PtyWrite(s) => {
                if let Some(o) = self.out.get() {
                    let _ = o.send(Msg::Input(s.into_bytes().into()));
                }
                return;
            }
            TermEvent::Exit | TermEvent::ChildExit(_) => Event::Exited,
            // Không cho chương trình trong terminal đọc clipboard.
            _ => return,
        };
        let _ = self.tx.send(e);
    }
}

#[derive(Clone, Copy)]
struct Size {
    cols: usize,
    rows: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.rows
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

/// `None` là màu mặc định của giao diện.
pub type Color = Option<Rgb>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rgb {
    /// 0..16: màu ANSI, để giao diện tự chọn theo chủ đề.
    Ansi(u8),
    True(u8, u8, u8),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    pub cells: usize,
    pub fg: Color,
    pub bg: Color,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub dim: bool,
    pub selected: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Screen {
    pub rows: Vec<Vec<Run>>,
    /// (hàng, cột); không có khi con trỏ bị ẩn hoặc đang cuộn lên.
    pub cursor: Option<(usize, usize)>,
    pub scrolled: usize,
}

pub struct Terminal {
    term: Arc<FairMutex<Term<Proxy>>>,
    out: EventLoopSender,
    pid: i32,
    size: Size,
}

impl Terminal {
    /// `command`: chạy trong shell đăng nhập rồi giữ shell lại để xem kết quả.
    pub fn start(cwd: &Path, command: Option<&str>, vars: Vec<(String, String)>, cols: u16, rows: u16, tx: Sender<Event>) -> Result<Self> {
        let size = Size { cols: cols.max(2).into(), rows: rows.max(1).into() };
        let shell = crate::os::shell();
        let args: Vec<String> = match command {
            Some(c) if cfg!(windows) => vec!["-NoLogo".into(), "-NoExit".into(), "-Command".into(), c.into()],
            None if cfg!(windows) => vec!["-NoLogo".into()],
            Some(c) => vec!["-l".into(), "-i".into(), "-c".into(), format!("{c}; exec {shell} -l")],
            None => vec!["-l".into()],
        };
        let mut env = std::collections::HashMap::from([
            ("TERM".into(), "xterm-256color".into()),
            ("COLORTERM".into(), "truecolor".into()),
            ("TERM_PROGRAM".into(), "EsuIDE".into()),
        ]);
        env.extend(vars);
        if std::env::var("LANG").is_err() {
            // App mở từ Finder không có LANG, khi đó chữ tiếng Việt vỡ trong shell.
            env.insert("LANG".into(), "en_US.UTF-8".into());
        }
        let options = tty::Options {
            shell: Some(tty::Shell::new(shell, args)),
            working_directory: Some(cwd.into()),
            drain_on_exit: true,
            env,
            #[cfg(windows)]
            escape_args: true,
        };
        let pty = tty::new(&options, window(size), 0)?;
        #[cfg(unix)]
        let pid = pty.child().id() as i32;
        #[cfg(windows)]
        let pid = pty.child_watcher().pid().map_or(0, |p| p.get() as i32);
        let proxy = Proxy { tx, out: Arc::default() };
        let config = Config { scrolling_history: SCROLLBACK, ..Default::default() };
        let term = Arc::new(FairMutex::new(Term::new(config, &size, proxy.clone())));
        let el = EventLoop::new(term.clone(), proxy.clone(), pty, true, false)?;
        let out = el.channel();
        let _ = proxy.out.set(out.clone());
        el.spawn();
        Ok(Self { term, out, pid, size })
    }

    pub fn pid(&self) -> i32 {
        self.pid
    }

    /// Có chương trình nào đang chạy ngoài shell không.
    pub fn busy(&self) -> bool {
        crate::process::tree(self.pid).len() > 1
    }

    pub fn input(&self, bytes: impl Into<Vec<u8>>) {
        self.term.lock().scroll_display(Scroll::Bottom);
        let _ = self.out.send(Msg::Input(bytes.into().into()));
    }

    /// Dán: bọc lại nếu chương trình yêu cầu, và bỏ mã kết thúc giả trong nội dung.
    pub fn paste(&self, text: &str) {
        let text = text.replace("\r\n", "\r").replace('\n', "\r");
        if self.term.lock().mode().contains(TermMode::BRACKETED_PASTE) {
            self.input(format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', "")));
        } else {
            self.input(text);
        }
    }

    /// Phím mũi tên đổi mã khi vim, less... bật chế độ ứng dụng.
    pub fn app_cursor(&self) -> bool {
        self.term.lock().mode().contains(TermMode::APP_CURSOR)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let size = Size { cols: cols.max(2).into(), rows: rows.max(1).into() };
        if (size.cols, size.rows) != (self.size.cols, self.size.rows) {
            self.size = size;
            self.term.lock().resize(size);
            let _ = self.out.send(Msg::Resize(window(size)));
        }
    }

    pub fn scroll(&self, lines: i32) {
        let mut t = self.term.lock();
        // Chương trình toàn màn hình không có lịch sử cuộn: gửi mũi tên thay.
        if t.mode().contains(TermMode::ALT_SCREEN) {
            let key: &[u8] = if lines > 0 { b"\x1bOA" } else { b"\x1bOB" };
            drop(t);
            let _ = self.out.send(Msg::Input(key.repeat(lines.unsigned_abs().min(20) as usize).into()));
        } else {
            t.scroll_display(Scroll::Delta(lines));
        }
    }

    pub fn select(&self, row: usize, col: usize, start: bool) {
        let mut t = self.term.lock();
        let p = Point::new(row.min(self.size.rows - 1), Column(col.min(self.size.cols - 1)));
        let p = viewport_to_point(t.grid().display_offset(), p);
        if start {
            t.selection = Some(Selection::new(SelectionType::Simple, p, Side::Left));
        } else if let Some(s) = &mut t.selection {
            s.update(p, Side::Right);
        }
    }

    pub fn clear_selection(&self) {
        self.term.lock().selection = None;
    }

    pub fn selection(&self) -> Option<String> {
        self.term.lock().selection_to_string().filter(|s| !s.is_empty())
    }

    pub fn screen(&self) -> Screen {
        let t = self.term.lock();
        let c = t.renderable_content();
        let mut rows: Vec<Vec<Run>> = vec![vec![]; self.size.rows];
        let top = -(c.display_offset as i32);
        let row_of = |l: Line| usize::try_from(l.0 - top).ok().filter(|r| *r < self.size.rows);
        for cell in c.display_iter {
            let Some(r) = row_of(cell.point.line) else { continue };
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                if let Some(l) = rows[r].last_mut() {
                    l.cells += 1;
                }
                continue;
            }
            let (mut fg, mut bg) = (color(cell.fg), color(cell.bg));
            if cell.flags.contains(Flags::INVERSE) {
                (fg, bg) = (bg.or(Some(Rgb::Ansi(0))), fg.or(Some(Rgb::Ansi(7))));
            }
            let mut run = Run {
                text: String::new(),
                cells: 1,
                fg,
                bg,
                bold: cell.flags.intersects(Flags::BOLD),
                italic: cell.flags.contains(Flags::ITALIC),
                underline: cell.flags.intersects(Flags::ALL_UNDERLINES),
                dim: cell.flags.contains(Flags::DIM),
                selected: c.selection.is_some_and(|s| s.contains(cell.point)),
            };
            let hidden = cell.flags.contains(Flags::HIDDEN) || cell.c == '\t';
            let mut text = String::from(if hidden { ' ' } else { cell.c });
            text.extend(cell.zerowidth().into_iter().flatten());
            match rows[r].last_mut() {
                Some(l) if same_style(l, &run) => {
                    l.text += &text;
                    l.cells += 1;
                }
                _ => {
                    run.text = text;
                    rows[r].push(run);
                }
            }
        }
        // Khoảng trắng cuối dòng không mang màu thì khỏi vẽ.
        for r in &mut rows {
            while r.last().is_some_and(|l| l.bg.is_none() && !l.selected && !l.underline && l.text.trim().is_empty()) {
                r.pop();
            }
        }
        let shown = c.cursor.shape != CursorShape::Hidden && c.mode.contains(TermMode::SHOW_CURSOR);
        let cursor = row_of(c.cursor.point.line).filter(|_| shown).map(|r| (r, c.cursor.point.column.0));
        Screen { rows, cursor, scrolled: c.display_offset }
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        // Dọn cả cây: đóng terminal không được để lại dev server mồ côi.
        let root = self.pid;
        let mut pids = crate::process::tree(root);
        for p in &pids {
            signal(*p, Signal::Hangup);
        }
        // Chỉ ngừng đọc sau khi chúng tắt hẳn: macOS giữ tiến trình ở bước thoát cho tới
        // khi chữ còn trong pty được đọc hết, mà luồng đọc lại đợi chúng thoát.
        let out = self.out.clone();
        std::thread::spawn(move || {
            let alive = |p: &i32| crate::process::alive(*p);
            let gone = |pids: &[i32]| (0..20).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(50));
                !pids.iter().any(alive)
            });
            if !gone(&pids) {
                if alive(&root) {
                    pids.extend(crate::process::tree(root));
                }
                for p in pids.iter().filter(|p| alive(p)) {
                    signal(*p, Signal::Kill);
                }
                gone(&pids);
            }
            let _ = out.send(Msg::Shutdown);
        });
    }
}

fn window(s: Size) -> WindowSize {
    WindowSize { num_lines: s.rows as u16, num_cols: s.cols as u16, cell_width: 8, cell_height: 16 }
}

fn same_style(a: &Run, b: &Run) -> bool {
    (a.fg, a.bg, a.bold, a.italic, a.underline, a.dim, a.selected) == (b.fg, b.bg, b.bold, b.italic, b.underline, b.dim, b.selected)
}

fn color(c: Ansi) -> Color {
    Some(match c {
        Ansi::Spec(c) => Rgb::True(c.r, c.g, c.b),
        Ansi::Indexed(i @ 0..16) => Rgb::Ansi(i),
        Ansi::Indexed(i @ 16..232) => {
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            let i = i - 16;
            Rgb::True(level(i / 36), level(i / 6 % 6), level(i % 6))
        }
        Ansi::Indexed(i) => {
            let v = 8 + (i - 232) * 10;
            Rgb::True(v, v, v)
        }
        Ansi::Named(n) if (n as usize) < 16 => Rgb::Ansi(n as u8),
        Ansi::Named(n) if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&(n as usize)) => {
            Rgb::Ansi((n as usize - NamedColor::DimBlack as usize) as u8)
        }
        Ansi::Named(_) => return None,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    fn until(t: &Terminal, what: &str, ok: impl Fn(&Screen) -> bool) -> Screen {
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            let s = t.screen();
            if ok(&s) {
                return s;
            }
            assert!(Instant::now() < end, "chờ {what}: {s:?}");
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    fn text(s: &Screen) -> String {
        s.rows.iter().map(|r| r.iter().map(|r| r.text.as_str()).collect::<String>() + "\n").collect()
    }

    #[test]
    fn runs_a_command_with_colour_and_vietnamese() {
        let (tx, _rx) = channel();
        let mut t = Terminal::start(Path::new("/"), Some(r"printf 'xin \033[31mchào\033[0m %s\n' $((40+2)); pwd"), vec![], 80, 10, tx).unwrap();
        let s = until(&t, "lệnh", |s| text(s).contains("xin chào 42"));
        let red = s.rows.iter().flatten().find(|r| r.text == "chào").unwrap();
        assert_eq!((red.fg, red.cells), (Some(Rgb::Ansi(1)), 4));
        t.resize(40, 5);
        until(&t, "đổi cỡ", |s| s.rows.len() == 5);
        t.input("echo a$((1+1))b\r");
        until(&t, "gõ lệnh", |s| text(s).contains("a2b"));
    }

    #[test]
    fn closing_kills_children() {
        let (tx, _rx) = channel();
        let t = Terminal::start(Path::new("/"), Some("sleep 300"), vec![], 80, 10, tx).unwrap();
        let end = Instant::now() + Duration::from_secs(15);
        while !t.busy() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(30));
        }
        let pids = crate::process::tree(t.pid());
        drop(t);
        let alive = || pids.iter().any(|p| crate::process::alive(*p));
        while alive() {
            assert!(Instant::now() < end, "còn tiến trình sau khi đóng");
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}
