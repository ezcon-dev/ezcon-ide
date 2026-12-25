//! Máy ảo iOS và Android chạy ngay trong Esu, nói chuyện thẳng với CoreSimulator của Apple và emulator của Google.
//! Crate này không vẽ gì: nó đưa hình ra và nhận thao tác vào, cho cả cửa sổ IDE lẫn Claude.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub mod android;
mod h2;
pub mod project;
#[cfg(target_os = "macos")]
pub mod ios;
pub mod setup;
mod shm;
pub mod tools;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Ios,
    Android,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self { Self::Ios => "iOS", Self::Android => "Android" }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    /// Vd. `iOS 26.5`, `Android 36`.
    pub os: String,
    pub on: bool,
    /// Do Esu tạo, nên Esu được phép xoá.
    pub ours: bool,
}

/// Một khung hình BGRA và vùng vừa đổi trong đó.
pub struct Shot<'a> {
    pub bytes: &'a [u8],
    pub row: usize,
    pub size: (u32, u32),
    /// x, y, rộng, cao.
    pub dirty: (u32, u32, u32, u32),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Down,
    Move,
    Up,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Home,
    Back,
    Recents,
    Lock,
    Enter,
    Delete,
    Tab,
    Escape,
    Left,
    Right,
    Up,
    Down,
}

/// Một phần tử trên màn hình. Toạ độ từ 0 tới 1 theo màn hình đang nhìn thấy.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub role: String,
    pub label: String,
    pub value: String,
    pub id: String,
    pub enabled: bool,
    pub at: (f64, f64, f64, f64),
}

impl Node {
    /// Phần nằm trong màn hình: trái, trên, phải, dưới.
    fn seen(&self) -> (f64, f64, f64, f64) {
        let ((x, y, w, h), k) = (self.at, |v: f64| v.clamp(0.001, 0.999));
        (k(x), k(y), k(x + w), k(y + h))
    }

    /// Giữa phần nhìn thấy.
    pub fn center(&self) -> (f64, f64) {
        let (l, t, r, b) = self.seen();
        ((l + r) / 2., (t + b) / 2.)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct App {
    pub id: String,
    pub name: String,
}

pub type Woke = Box<dyn Fn() + Send + Sync>;

/// Máy ảo đang bật và đã nối vào.
pub struct Live {
    pub device: Device,
    /// Số lần xoay 90° ngược chiều kim đồng hồ để nhìn cho đúng chiều.
    turn: AtomicU8,
    inner: Inner,
}

enum Inner {
    #[cfg(target_os = "macos")]
    Ios(ios::Live),
    Android(android::Live),
}

/// Khung `top` nằm trên cùng có thuộc về phần tử thứ `i` không: chính nó, một phần của nó, hoặc khung bọc nó.
#[cfg(any(target_os = "macos", test))]
fn on_top(nodes: &[Node], i: usize, top: (f64, f64, f64, f64)) -> bool {
    let inside = |a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)| a.0 > b.0 - 0.006 && a.1 > b.1 - 0.006 && a.0 + a.2 < b.0 + b.2 + 0.006 && a.1 + a.3 < b.1 + b.3 + 0.006;
    let me = nodes[i].at;
    // Khung bọc đứng trước phần tử trong danh sách; thứ che lên thì đứng sau.
    inside(top, me) || inside(me, top) && nodes[..i].iter().any(|n| inside(n.at, top) && inside(top, n.at))
}

macro_rules! each {
    ($s:expr, $l:ident => $e:expr) => {
        match &$s.inner {
            #[cfg(target_os = "macos")]
            Inner::Ios($l) => $e,
            Inner::Android($l) => $e,
        }
    };
}

/// Các máy ảo có trên máy này. `dir` là thư mục dữ liệu của Esu.
pub fn list(dir: &Path) -> Vec<Device> {
    let mut v = vec![];
    #[cfg(target_os = "macos")]
    v.extend(ios::list().unwrap_or_default());
    v.extend(android::list(dir));
    // Máy đang bật trước, rồi tới máy do Esu tạo.
    v.sort_by_key(|d| (!d.on, !d.ours));
    v
}

/// Bật máy và đợi tới khi dùng được.
pub fn start(dir: &Path, d: &Device) -> Result<()> {
    match d.kind {
        #[cfg(target_os = "macos")]
        Kind::Ios => ios::start(&d.id),
        #[cfg(not(target_os = "macos"))]
        Kind::Ios => bail!("Simulator iOS chỉ chạy được trên macOS"),
        Kind::Android => android::start(dir, d),
    }
}

pub fn stop(dir: &Path, d: &Device) -> Result<()> {
    match d.kind {
        #[cfg(target_os = "macos")]
        Kind::Ios => ios::simctl(&["shutdown", &d.id]).map(drop),
        #[cfg(not(target_os = "macos"))]
        Kind::Ios => bail!("Simulator iOS chỉ chạy được trên macOS"),
        Kind::Android => android::stop(dir, d),
    }
}

/// Ra lệnh tắt rồi đi ngay, dùng khi IDE đang thoát.
pub fn quit(dir: &Path, d: &Device) {
    match d.kind {
        #[cfg(target_os = "macos")]
        Kind::Ios => if let Ok(mut c) = ios::tool("simctl") { let _ = c.args(["shutdown", &d.id]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn(); },
        #[cfg(not(target_os = "macos"))]
        Kind::Ios => {}
        Kind::Android => android::quit(dir, d),
    }
}

/// Đưa máy về như mới: xoá mọi app và dữ liệu trong máy.
pub fn erase(dir: &Path, d: &Device) -> Result<()> {
    match d.kind {
        #[cfg(target_os = "macos")]
        Kind::Ios => { let _ = stop(dir, d); ios::simctl(&["erase", &d.id]).map(drop) }
        #[cfg(not(target_os = "macos"))]
        Kind::Ios => bail!("Simulator iOS chỉ chạy được trên macOS"),
        Kind::Android => { let _ = stop(dir, d); android::erase(dir, d) }
    }
}

/// Xoá hẳn máy ảo. Chỉ áp dụng cho máy do Esu tạo.
pub fn delete(dir: &Path, d: &Device) -> Result<()> {
    ensure!(d.ours, "Máy ảo này không phải do Esu tạo nên Esu không xoá");
    let _ = stop(dir, d);
    match d.kind {
        #[cfg(target_os = "macos")]
        Kind::Ios => ios::simctl(&["delete", &d.id]).map(drop),
        #[cfg(not(target_os = "macos"))]
        Kind::Ios => bail!("Simulator iOS chỉ chạy được trên macOS"),
        Kind::Android => android::delete(dir, d),
    }
}

/// Dung lượng máy ảo đang chiếm.
pub fn size(dir: &Path, d: &Device) -> u64 {
    match d.kind {
        #[cfg(target_os = "macos")]
        Kind::Ios => folder(&esu_core::os::home().join("Library/Developer/CoreSimulator/Devices").join(&d.id)),
        #[cfg(not(target_os = "macos"))]
        Kind::Ios => 0,
        Kind::Android => android::folder_of(dir, d).map_or(0, |p| folder(&p)),
    }
}

/// Dung lượng thật trên đĩa của một thư mục.
pub fn folder(p: &Path) -> u64 {
    let Ok(all) = std::fs::read_dir(p) else { return 0 };
    all.flatten().map(|e| match e.metadata() {
        Ok(m) if m.is_dir() => folder(&e.path()),
        // File ảnh đĩa của máy ảo thường rỗng ruột: tính phần đã dùng.
        #[cfg(unix)]
        Ok(m) => std::os::unix::fs::MetadataExt::blocks(&m) * 512,
        #[cfg(not(unix))]
        Ok(m) => m.len(),
        Err(_) => 0,
    }).sum()
}

impl Live {
    pub fn connect(dir: &Path, d: &Device, woke: Option<Woke>) -> Result<Self> {
        let inner = match d.kind {
            #[cfg(target_os = "macos")]
            Kind::Ios => Inner::Ios(ios::Live::connect(&d.id, woke)?),
            #[cfg(not(target_os = "macos"))]
            Kind::Ios => bail!("Simulator iOS chỉ chạy được trên macOS"),
            Kind::Android => Inner::Android(android::Live::connect(dir, d, woke)?),
        };
        Ok(Self { device: d.clone(), turn: AtomicU8::new(0), inner })
    }

    /// Đếm khung hình đã vẽ, để biết màn hình đã đứng yên chưa.
    pub fn frames(&self) -> u32 {
        each!(self, l => l.frames())
    }

    /// Gọi `f` với khung hình mới nhất. `all` là lấy lại cả khung. Trả về false khi không có gì mới.
    pub fn frame(&self, all: bool, f: &mut dyn FnMut(Shot)) -> bool {
        let turn = self.turn();
        if turn == 0 { return each!(self, l => l.frame(all, f)) }
        each!(self, l => l.frame(all, &mut |s: Shot| {
            let (b, size) = rotate(&s, turn);
            f(Shot { bytes: &b, row: size.0 as usize * 4, size, dirty: (0, 0, size.0, size.1) });
        }))
    }

    /// Khung hình mới nhất, thu vừa trong `fit` điểm ảnh: BGRA, các hàng sát nhau. `None` khi không có gì mới.
    pub fn fitted(&self, all: bool, fit: (u32, u32)) -> Option<(Vec<u8>, (u32, u32))> {
        let mut out = None;
        self.frame(all, &mut |s| out = Some(shrink(&s, fit)));
        out
    }

    pub fn turn(&self) -> u8 {
        self.turn.load(Relaxed)
    }

    pub fn set_turn(&self, n: u8) {
        self.turn.store(n % 4, Relaxed);
    }

    /// Xoay máy ảo sang chiều kế tiếp.
    pub fn rotate(&self) -> Result<()> {
        let next = if self.turn() == 0 { 1 } else { 0 };
        each!(self, l => l.orient(next == 1))?;
        self.set_turn(next);
        Ok(())
    }

    /// Chạm bằng một hoặc hai ngón. Toạ độ từ 0 tới 1 theo màn hình đang nhìn thấy.
    pub fn touch(&self, phase: Phase, points: &[(f64, f64)]) {
        let native: Vec<_> = points.iter().map(|p| unturn(*p, self.turn())).collect();
        each!(self, l => l.touch(phase, &native, 0));
    }

    pub fn tap(&self, at: (f64, f64), hold: Duration) {
        self.touch(Phase::Down, &[at]);
        std::thread::sleep(hold);
        self.touch(Phase::Up, &[at]);
    }

    pub fn swipe(&self, from: (f64, f64), to: (f64, f64), time: Duration) {
        let steps = (time.as_millis() / 17).max(4) as u32;
        // Vuốt từ mép dưới là về màn hình chính trên iPhone.
        let edge = if from.1 > 0.985 && self.turn() == 0 { 3 } else { 0 };
        let send = |phase, p| each!(self, l => l.touch(phase, &[unturn(p, self.turn())], edge));
        send(Phase::Down, from);
        for i in 1..=steps {
            std::thread::sleep(time / steps);
            let k = f64::from(i) / f64::from(steps);
            send(Phase::Move, (from.0 + (to.0 - from.0) * k, from.1 + (to.1 - from.1) * k));
        }
        send(Phase::Up, to);
    }

    pub fn key(&self, k: Key) -> Result<()> {
        each!(self, l => l.key(k))
    }

    /// Gõ chữ vào ô đang được chọn, kể cả tiếng Việt.
    pub fn type_text(&self, s: &str) -> Result<()> {
        each!(self, l => l.type_text(s))
    }

    /// Xoá hết chữ trong ô đang được chọn.
    pub fn clear(&self) -> Result<()> {
        each!(self, l => l.clear())
    }

    /// Một chữ từ bàn phím thật.
    pub fn letter(&self, c: char) -> Result<()> {
        each!(self, l => l.letter(c))
    }

    /// Mã để các công cụ khác, vd. `flutter run -d`, tìm ra máy này.
    pub fn serial(&self) -> &str {
        each!(self, l => l.serial())
    }

    /// Nối sẵn những gì lần thao tác đầu tiên cần, để nó không bị khựng.
    pub fn warm(&self) {
        #[allow(irrefutable_let_patterns)]
        if let Inner::Android(l) = &self.inner { self.set_turn(l.warm()) }
    }

    /// Các phần tử đang thấy trên màn hình.
    pub fn nodes(&self) -> Result<Vec<Node>> {
        let (mut nodes, app) = match &self.inner {
            #[cfg(target_os = "macos")]
            // iOS không nói app quay về bên nào, chỉ biết nó đang vẽ ngang hay dọc.
            Inner::Ios(l) => l.nodes().map(|(n, wide)| (n, if !wide { 0 } else if self.turn() % 2 == 1 { self.turn() } else { 1 }))?,
            Inner::Android(l) => l.nodes()?,
        };
        face(&mut nodes, app, self.turn());
        Ok(nodes)
    }

    /// Điểm chạm trúng phần tử thứ `i`, hoặc `None` khi nó bị thứ khác che hết (thanh điều hướng, bàn phím, bảng nổi).
    pub fn reach(&self, nodes: &[Node], i: usize) -> Option<(f64, f64)> {
        let (l, t, r, b) = nodes[i].seen();
        let at = |x: f64, y: f64| (l + (r - l) * x, t + (b - t) * y);
        [at(0.5, 0.5), at(0.5, 0.8), at(0.5, 0.2), at(0.15, 0.5), at(0.85, 0.5)].into_iter().find(|p| match &self.inner {
            #[cfg(target_os = "macos")]
            Inner::Ios(l) if self.turn() == 0 => l.top_at(*p).is_none_or(|top| on_top(nodes, i, top)),
            // Android chỉ kể những gì nhìn thấy được.
            _ => { let _ = p; true }
        })
    }

    /// Đợi màn hình đứng yên `quiet`, tối đa `most`.
    pub fn settle(&self, quiet: Duration, most: Duration) {
        let (end, mut last, mut since) = (Instant::now() + most, self.frames(), Instant::now());
        while Instant::now() < end && since.elapsed() < quiet {
            std::thread::sleep(Duration::from_millis(20));
            let n = self.frames();
            if n != last { (last, since) = (n, Instant::now()) }
        }
    }

    /// Ảnh màn hình, thu nhỏ để cạnh dài không quá `most`.
    pub fn picture(&self, most: u32) -> Result<image::RgbImage> {
        let mut out = None;
        self.frame(true, &mut |s| {
            let mut img = image::RgbImage::new(s.size.0, s.size.1);
            for (y, line) in img.chunks_exact_mut(s.size.0 as usize * 3).enumerate() {
                for (to, from) in line.chunks_exact_mut(3).zip(s.bytes[y * s.row..].chunks_exact(4)) {
                    to.copy_from_slice(&[from[2], from[1], from[0]]);
                }
            }
            out = Some(img);
        });
        let img = out.context("Máy ảo chưa có hình")?;
        let (w, h) = img.dimensions();
        if w.max(h) <= most { return Ok(img) }
        let k = f64::from(most) / f64::from(w.max(h));
        Ok(image::imageops::resize(&img, (f64::from(w) * k).round() as u32, (f64::from(h) * k).round() as u32, image::imageops::FilterType::Triangle))
    }

    pub fn apps(&self) -> Result<Vec<App>> {
        each!(self, l => l.apps())
    }

    /// Cài app từ file trên máy, trả về mã định danh của nó.
    pub fn install(&self, file: &Path) -> Result<String> {
        ensure!(file.exists(), "Không có file {}", file.display());
        let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        match (self.device.kind, ext.as_str()) {
            (Kind::Ios, "app") | (Kind::Android, "apk") => each!(self, l => l.install(file)),
            (Kind::Ios, "ipa") => bail!("File .ipa là bản cho máy thật. Hãy build cho iOS Simulator để có thư mục .app"),
            (Kind::Android, "aab") => bail!("File .aab chỉ để đưa lên Play Store. Hãy build bản .apk"),
            (Kind::Ios, _) => bail!("Máy ảo iOS cần thư mục .app build cho iOS Simulator"),
            (Kind::Android, _) => bail!("Máy ảo Android cần file .apk"),
        }
    }

    pub fn launch(&self, app: &str) -> Result<()> {
        each!(self, l => l.launch(plain(app)?))
    }

    pub fn terminate(&self, app: &str) -> Result<()> {
        each!(self, l => l.terminate(plain(app)?))
    }

    pub fn uninstall(&self, app: &str) -> Result<()> {
        each!(self, l => l.uninstall(plain(app)?))
    }

    /// App còn chạy không: dùng để biết app vừa văng.
    pub fn running(&self, app: &str) -> Result<bool> {
        each!(self, l => l.running(plain(app)?))
    }

    pub fn open_url(&self, url: &str) -> Result<()> {
        ensure!(url.contains(':') && !url.contains(char::is_whitespace) && !url.starts_with('-'), "Địa chỉ chưa đúng: {url}");
        each!(self, l => l.open_url(url))
    }

    /// Nhật ký gần đây của app.
    pub fn log(&self, app: &str, lines: usize) -> Result<String> {
        let all = each!(self, l => l.log(plain(app)?))?;
        let all: Vec<_> = all.lines().filter(|l| !l.trim().is_empty()).collect();
        Ok(all[all.len().saturating_sub(lines)..].join("\n"))
    }

    pub fn dark(&self, on: bool) -> Result<()> {
        each!(self, l => l.dark(on))
    }
}

/// Mã định danh app chỉ gồm chữ, số, `.`, `-`, `_`: không thể thành tham số hay lệnh khác.
fn plain(id: &str) -> Result<&str> {
    ensure!(!id.is_empty() && !id.starts_with('-') && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)), "Mã app chưa đúng: {id}");
    Ok(id)
}

/// Đổi điểm trên hình đã xoay về điểm trên hình gốc.
fn unturn((u, v): (f64, f64), turn: u8) -> (f64, f64) {
    match turn { 1 => (1. - v, u), 2 => (1. - u, 1. - v), 3 => (v, 1. - u), _ => (u, v) }
}

/// Ngược của `unturn`: từ khung hình gốc ra màn hình đang nhìn thấy.
fn turned((x, y): (f64, f64), turn: u8) -> (f64, f64) {
    match turn { 1 => (y, 1. - x), 2 => (1. - x, 1. - y), 3 => (1. - y, x), _ => (x, y) }
}

/// Đổi khung của phần tử từ hướng app đang vẽ sang hướng đang nhìn. App chỉ chạy dọc vẫn vẽ dọc khi máy nằm ngang.
fn face(nodes: &mut [Node], app: u8, view: u8) {
    if app == view { return }
    for n in nodes {
        let (x, y, w, h) = n.at;
        let to = |p| turned(unturn(p, app), view);
        let (a, b) = (to((x, y)), to((x + w, y + h)));
        n.at = (a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs());
    }
}

/// Thu nhỏ bằng nội suy hai chiều. Nhỏ hơn một nửa thì gộp từng ô 2×2 trước để chữ không bị răng cưa.
fn shrink(s: &Shot, fit: (u32, u32)) -> (Vec<u8>, (u32, u32)) {
    let (w, h) = (s.size.0 as usize, s.size.1 as usize);
    let k = (f64::from(fit.0) / w as f64).min(f64::from(fit.1) / h as f64);
    if k >= 1. || fit.0 == 0 || fit.1 == 0 {
        let mut out = Vec::with_capacity(w * h * 4);
        for y in 0..h { out.extend_from_slice(&s.bytes[y * s.row..][..w * 4]) }
        return (out, s.size);
    }
    if k < 0.5 && w > 1 && h > 1 {
        let (hw, hh) = (w / 2, h / 2);
        let mut half = vec![0u8; hw * hh * 4];
        for (y, line) in half.chunks_exact_mut(hw * 4).enumerate() {
            let (a, b) = (&s.bytes[y * 2 * s.row..][..hw * 8], &s.bytes[(y * 2 + 1) * s.row..][..hw * 8]);
            for ((to, a), b) in line.chunks_exact_mut(4).zip(a.chunks_exact(8)).zip(b.chunks_exact(8)) {
                for i in 0..4 { to[i] = ((u16::from(a[i]) + u16::from(a[i + 4]) + u16::from(b[i]) + u16::from(b[i + 4]) + 2) / 4) as u8 }
            }
        }
        return shrink(&Shot { bytes: &half, row: hw * 4, size: (hw as u32, hh as u32), dirty: s.dirty }, fit);
    }
    let (tw, th) = (((w as f64 * k).round() as usize).max(1), ((h as f64 * k).round() as usize).max(1));
    // Vị trí gốc của mỗi điểm đích, dạng (ô, phần lẻ trên 256).
    let at = |i: usize, to: usize, from: usize| {
        let p = ((i as f64 + 0.5) * from as f64 / to as f64 - 0.5).clamp(0., (from - 1) as f64);
        let cell = (p as usize).min(from.saturating_sub(2));
        (cell, ((p - cell as f64) * 256.) as u32)
    };
    let xs: Vec<_> = (0..tw).map(|x| at(x, tw, w)).collect();
    let (mut out, mut mix) = (vec![0u8; tw * th * 4], vec![0u8; w * 4]);
    for (y, line) in out.chunks_exact_mut(tw * 4).enumerate() {
        let (j, f) = at(y, th, h);
        let (a, b) = (&s.bytes[j * s.row..][..w * 4], &s.bytes[(j + 1).min(h - 1) * s.row..][..w * 4]);
        for ((m, a), b) in mix.iter_mut().zip(a).zip(b) { *m = ((u32::from(*a) * (256 - f) + u32::from(*b) * f) >> 8) as u8 }
        for (to, (i, f)) in line.chunks_exact_mut(4).zip(&xs) {
            let (a, b) = (&mix[i * 4..i * 4 + 4], &mix[(i + 1).min(w - 1) * 4..][..4]);
            for c in 0..4 { to[c] = ((u32::from(a[c]) * (256 - f) + u32::from(b[c]) * f) >> 8) as u8 }
        }
    }
    (out, (tw as u32, th as u32))
}

/// Xoay cả khung hình, đi theo từng ô nhỏ để đỡ trượt bộ nhớ đệm.
fn rotate(s: &Shot, turn: u8) -> (Vec<u8>, (u32, u32)) {
    let (w, h) = (s.size.0 as usize, s.size.1 as usize);
    let (tw, th) = if turn % 2 == 1 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; w * h * 4];
    const B: usize = 32;
    for by in (0..h).step_by(B) {
        for bx in (0..w).step_by(B) {
            for y in by..(by + B).min(h) {
                let line = &s.bytes[y * s.row..][..w * 4];
                for x in bx..(bx + B).min(w) {
                    let (tx, ty) = match turn { 1 => (y, w - 1 - x), 2 => (w - 1 - x, h - 1 - y), _ => (h - 1 - y, x) };
                    let at = (ty * tw + tx) * 4;
                    out[at..at + 4].copy_from_slice(&line[x * 4..x * 4 + 4]);
                }
            }
        }
    }
    (out, (tw as u32, th as u32))
}

/// Chạy một chương trình và lấy phần nó in ra. Quá `most` thì dừng.
fn run(c: &mut Command, input: Option<&[u8]>, most: Duration) -> Result<Vec<u8>> {
    use std::io::{Read, Write};
    let name = c.get_program().to_string_lossy().into_owned();
    let name = Path::new(&name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or(name);
    let mut child = c.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().with_context(|| format!("Không chạy được {name}"))?;
    if let (Some(b), Some(mut i)) = (input, child.stdin.take()) { let _ = i.write_all(b); }
    let read = |r: Option<Box<dyn Read + Send>>| std::thread::spawn(move || { let mut v = vec![]; if let Some(r) = r { let _ = r.take(64 << 20).read_to_end(&mut v); } v });
    let out = read(child.stdout.take().map(|r| Box::new(r) as _));
    let err = read(child.stderr.take().map(|r| Box::new(r) as _));
    let end = Instant::now() + most;
    let status = loop {
        if let Some(s) = child.try_wait()? { break s }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            bail!("{name} không trả lời sau {} giây", most.as_secs());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if !status.success() {
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim().chars().take(800).collect::<String>();
        let e = text(&err);
        bail!("{}", if !e.is_empty() { e } else if out.is_empty() { format!("{name} báo lỗi") } else { text(&out) });
    }
    Ok(out)
}

/// Thư mục Esu cất bộ công cụ và máy ảo Android của riêng nó.
pub fn home(dir: &Path) -> PathBuf {
    dir.join("android")
}

type Job = Box<dyn FnOnce(&Live) + Send>;
type Spot = (f64, f64);

/// Bánh lăn chuột: đoạn đường ngón tay còn phải đi.
#[derive(Default)]
struct Wheel {
    left: Spot,
    last: Option<Instant>,
    on: bool,
}

/// Đôi tay: làm mọi thao tác của người dùng theo đúng thứ tự, ở một luồng riêng, tới khi bị bỏ.
pub struct Hands {
    jobs: std::sync::mpsc::Sender<Job>,
    wheel: Arc<Mutex<Wheel>>,
}

impl Hands {
    pub fn new(l: Arc<Live>) -> Self {
        let (jobs, rx) = std::sync::mpsc::channel::<Job>();
        std::thread::spawn(move || while let Ok(f) = rx.recv() { f(&l) });
        Self { jobs, wheel: Arc::default() }
    }

    pub fn run(&self, f: impl FnOnce(&Live) + Send + 'static) {
        let _ = self.jobs.send(Box::new(f));
    }

    pub fn touch(&self, phase: Phase, at: Vec<Spot>) {
        if phase == Phase::Down { let mut w = lock(&self.wheel); (w.left, w.last) = ((0., 0.), None) }
        self.run(move |l| l.touch(phase, &at));
    }

    /// Lăn chuột tại `from`: ngón tay chạm vào đó rồi trượt dần, nhấc lên khi bánh lăn dừng.
    pub fn wheel(&self, from: Spot, by: Spot) {
        let mut w = lock(&self.wheel);
        w.left = (w.left.0 + by.0, w.left.1 + by.1);
        w.last = Some(Instant::now());
        if std::mem::replace(&mut w.on, true) { return }
        let wheel = self.wheel.clone();
        self.run(move |l| glide(&wheel, from, &mut |phase, at| l.touch(phase, &[at]), Duration::from_millis(16)));
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Kéo từng khung một, vì cú nhảy xa trong một khung bị máy ảo bỏ qua. Tới mép thì nhấc lên và kéo tiếp từ chỗ cũ.
fn glide(wheel: &Mutex<Wheel>, from: Spot, touch: &mut dyn FnMut(Phase, Spot), beat: Duration) {
    let from = (from.0.clamp(0.06, 0.94), from.1.clamp(0.1, 0.9));
    let mut at = from;
    touch(Phase::Down, at);
    loop {
        std::thread::sleep(beat);
        let mut w = lock(wheel);
        if w.left == (0., 0.) {
            if w.last.is_some_and(|t| t.elapsed() < Duration::from_millis(90)) { continue }
            w.on = false;
            drop(w);
            return touch(Phase::Up, at);
        }
        let step = |v: f64| if v.abs() < 0.004 { v } else { (v * 0.5).clamp(-0.07, 0.07) };
        let next = (at.0 + step(w.left.0), at.1 + step(w.left.1));
        if !(0.02..0.98).contains(&next.0) || !(0.04..0.96).contains(&next.1) {
            drop(w);
            touch(Phase::Up, at);
            std::thread::sleep(beat);
            at = from;
            touch(Phase::Down, at);
            continue;
        }
        w.left = (w.left.0 - (next.0 - at.0), w.left.1 - (next.1 - at.1));
        if w.left.0.abs() < 1e-6 { w.left.0 = 0. }
        if w.left.1.abs() < 1e-6 { w.left.1 = 0. }
        drop(w);
        at = next;
        touch(Phase::Move, at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_what_covers_what() {
        let n = |x, y, w, h| Node { role: "Button".into(), label: String::new(), value: String::new(), id: String::new(), enabled: true, at: (x, y, w, h) };
        // Khung app, danh sách, một dòng nằm lấp dưới thanh điều hướng, nhãn của dòng đó, thanh điều hướng.
        let v = [n(0., 0., 1., 1.), n(0., 0.1, 1., 0.9), n(0., 0.05, 1., 0.06), n(0.1, 0.06, 0.3, 0.03), n(0., 0., 1., 0.12)];
        assert!(on_top(&v, 2, v[2].at) && on_top(&v, 2, v[3].at) && on_top(&v, 3, v[2].at));
        assert!(!on_top(&v, 2, v[4].at) && !on_top(&v, 3, v[4].at));
        assert!((n(0., -0.5, 1., 0.6).center().1 - 0.0505).abs() < 1e-9);
    }

    #[test]
    fn the_wheel_goes_all_the_way() {
        let w = Mutex::new(Wheel { left: (0., -2.), last: None, on: true });
        let (mut gone, mut held, mut big) = (0., None::<f64>, 0f64);
        glide(&w, (0.5, 0.99), &mut |phase, at| match phase {
            Phase::Down => held = Some(at.1),
            Phase::Move => { let d = at.1 - held.unwrap(); (gone, held, big) = (gone + d, Some(at.1), big.max(d.abs())) }
            Phase::Up => held = None,
        }, Duration::ZERO);
        assert!((gone + 2.).abs() < 1e-3 && held.is_none() && big <= 0.0701 && !lock(&w).on, "{gone} {big}");
    }

    #[test]
    fn upright_apps_on_a_turned_phone() {
        for (app, view) in [(0, 1), (1, 0), (3, 0), (0, 3), (1, 1)] {
            let mut n = [Node { role: String::new(), label: String::new(), value: String::new(), id: String::new(), enabled: true, at: (0.1, 0.2, 0.3, 0.05) }];
            let was = n[0].center();
            face(&mut n, app, view);
            let (a, b) = (unturn(was, app), unturn(n[0].center(), view));
            assert!((a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9, "{app} {view}");
        }
    }

    #[test]
    fn turning_and_back() {
        // Hình 3×2, mỗi điểm mang số thứ tự.
        let b: Vec<u8> = (0..6u8).flat_map(|n| [n; 4]).collect();
        let s = Shot { bytes: &b, row: 12, size: (3, 2), dirty: (0, 0, 3, 2) };
        let see = |t| { let (v, size) = rotate(&s, t); (v.chunks(4).map(|p| p[0]).collect::<Vec<_>>(), size) };
        assert_eq!(see(1), (vec![2, 5, 1, 4, 0, 3], (2, 3)));
        assert_eq!(see(2), (vec![5, 4, 3, 2, 1, 0], (3, 2)));
        assert_eq!(see(3), (vec![3, 0, 4, 1, 5, 2], (2, 3)));
        // Góc trên trái của hình đã xoay là góc trên phải của hình gốc.
        assert_eq!(unturn((0., 0.), 1), (1., 0.));
        assert_eq!(unturn((0., 0.), 3), (0., 1.));
    }

    #[test]
    fn shrinks_evenly() {
        // 8×8, nửa trái 0, nửa phải 200, mỗi hàng thừa 5 byte.
        let b: Vec<u8> = (0..8).flat_map(|_| (0..8u8).flat_map(|x| [if x < 4 { 0 } else { 200 }; 4]).chain([9; 5])).collect();
        let s = Shot { bytes: &b, row: 37, size: (8, 8), dirty: (0, 0, 8, 8) };
        let see = |fit| { let (v, size) = shrink(&s, fit); (v[..size.0 as usize * 4].iter().step_by(4).copied().collect::<Vec<_>>(), size, v.len()) };
        assert_eq!(see((99, 99)), (vec![0, 0, 0, 0, 200, 200, 200, 200], (8, 8), 256));
        assert_eq!(see((4, 9)), (vec![0, 0, 200, 200], (4, 4), 64));
        assert_eq!(see((2, 2)), (vec![0, 200], (2, 2), 16));
        assert_eq!(see((1, 1)).1, (1, 1));
    }

    #[test]
    fn app_ids_cannot_become_commands() {
        assert!(["com.a.b", "a-b_1"].iter().all(|s| plain(s).is_ok()));
        assert!(["", "-x", "a;b", "a b", "$(x)", "a/b"].iter().all(|s| plain(s).is_err()));
    }
}
