//! Simulator của Apple: `simctl` lo máy và app, cầu nối `ios.m` lo hình, thao tác và cây giao diện.
use crate::{App, Device, Key, Kind, Node, Phase, Shot, Woke, run};
use anyhow::{Context, Result, anyhow, bail};
use esu_core::os;
use serde_json::Value;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

/// Dấu để nhận ra máy ảo do Esu tạo.
const MARK: &str = "Esu ";

type Take = extern "C" fn(*mut c_void, *const u8, usize, u32, u32, u32, u32, u32, u32);

unsafe extern "C" {
    fn esu_sim_open(dev: *const c_char, udid: *const c_char, woke: Option<extern "C" fn(*mut c_void)>, ctx: *mut c_void, err: *mut *mut c_char) -> *mut c_void;
    fn esu_sim_close(p: *mut c_void);
    fn esu_sim_frames(p: *mut c_void) -> u32;
    fn esu_sim_frame(p: *mut c_void, all: bool, take: Take, ctx: *mut c_void) -> bool;
    fn esu_sim_touch(p: *mut c_void, phase: c_int, fingers: c_int, x0: f64, y0: f64, x1: f64, y1: f64, edge: c_int) -> bool;
    fn esu_sim_button(p: *mut c_void, which: c_int, down: bool) -> bool;
    fn esu_sim_key(p: *mut c_void, usage: c_int, down: bool) -> bool;
    fn esu_sim_orient(p: *mut c_void, orientation: c_int, err: *mut *mut c_char) -> bool;
    fn esu_sim_tree(p: *mut c_void, point: bool, x: f64, y: f64, err: *mut *mut c_char) -> *mut c_char;
}

fn own(p: *mut c_char) -> Option<String> {
    if p.is_null() { return None }
    // SAFETY: cầu nối trả về chuỗi tạo bằng strdup, và chỉ bên này giải phóng.
    let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned();
    unsafe { libc::free(p.cast()) };
    Some(s)
}

/// Thư mục Developer của Xcode đầy đủ. Chỉ có Command Line Tools thì không có simulator.
pub fn developer() -> Option<PathBuf> {
    let has = |p: &PathBuf| p.join("Library/PrivateFrameworks/SimulatorKit.framework").is_dir();
    let chosen = std::env::var_os("DEVELOPER_DIR").map(PathBuf::from).filter(has);
    chosen.or_else(|| {
        let out = os::command("/usr/bin/xcode-select").arg("-p").output().ok()?;
        Some(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())).filter(has)
    }).or_else(|| Some(PathBuf::from("/Applications/Xcode.app/Contents/Developer")).filter(has))
}

pub fn tool(name: &str) -> Result<Command> {
    let dev = developer().context("Chưa có Xcode")?;
    let mut c = os::command("/usr/bin/xcrun");
    // Không nêu rõ thì `pbcopy` coi chữ là MacRoman, vì app mở từ Finder không có LANG.
    c.env("DEVELOPER_DIR", dev).env("LANG", "en_US.UTF-8").env("LC_ALL", "en_US.UTF-8").arg(name);
    Ok(c)
}

fn simctl_in(args: &[&str], input: Option<&[u8]>, most: u64) -> Result<Vec<u8>> {
    run(tool("simctl")?.args(args), input, Duration::from_secs(most))
}

pub fn simctl(args: &[&str]) -> Result<Vec<u8>> {
    simctl_in(args, None, 120)
}

pub fn list() -> Result<Vec<Device>> {
    Ok(devices(&serde_json::from_slice(&simctl(&["list", "-j", "devices", "available"])?)?))
}

fn devices(v: &Value) -> Vec<Device> {
    v["devices"].as_object().into_iter().flatten().filter_map(|(runtime, all)| {
        // Vd. com.apple.CoreSimulator.SimRuntime.iOS-26-5. Bỏ qua đồng hồ, TV và kính.
        let version = runtime.rsplit('.').next()?.strip_prefix("iOS-")?.replace('-', ".");
        Some(all.as_array()?.iter().filter_map(move |d| {
            let name = d["name"].as_str()?;
            Some(Device {
                kind: Kind::Ios, id: d["udid"].as_str()?.into(), name: name.strip_prefix(MARK).unwrap_or(name).into(), os: format!("iOS {version}"),
                on: matches!(d["state"].as_str(), Some("Booted" | "Booting")), ours: name.starts_with(MARK),
            })
        }).collect::<Vec<_>>())
    }).flatten().collect()
}

/// Các bản iOS đã tải: (mã, tên), bản mới nhất trước.
pub fn runtimes() -> Result<Vec<(String, String)>> {
    let v: Value = serde_json::from_slice(&simctl(&["list", "-j", "runtimes", "available"])?)?;
    let mut all: Vec<_> = v["runtimes"].as_array().into_iter().flatten().filter(|r| r["platform"] == "iOS").filter_map(|r| Some((r["identifier"].as_str()?.to_string(), r["name"].as_str()?.to_string()))).collect();
    all.reverse();
    Ok(all)
}

/// Các kiểu máy chạy được trên bản iOS này: (mã, tên), iPhone mới nhất trước.
pub fn models(runtime: &str) -> Result<Vec<(String, String)>> {
    let v: Value = serde_json::from_slice(&simctl(&["list", "-j", "runtimes", "available"])?)?;
    let r = v["runtimes"].as_array().into_iter().flatten().find(|r| r["identifier"] == runtime).cloned().unwrap_or_default();
    let mut all: Vec<_> = r["supportedDeviceTypes"].as_array().into_iter().flatten().filter_map(|t| Some((t["identifier"].as_str()?.to_string(), t["name"].as_str()?.to_string()))).collect();
    all.reverse();
    all.sort_by_key(|m| !m.1.starts_with("iPhone"));
    Ok(all)
}

pub fn create(model: &(String, String), runtime: &str) -> Result<String> {
    let out = simctl(&["create", &format!("{MARK}{}", model.1), &model.0, runtime])?;
    Ok(String::from_utf8_lossy(&out).trim().into())
}

pub fn start(id: &str) -> Result<()> {
    if let Err(e) = simctl(&["boot", id]) && !e.to_string().contains("current state: Boot") { return Err(e) }
    // Lần đầu bật một máy mới, iOS còn phải chuẩn bị dữ liệu.
    simctl_in(&["bootstatus", id, "-b"], None, 600).map(drop)
}

pub struct Live {
    raw: *mut c_void,
    id: String,
    /// Kích thước màn hình theo điểm của iOS, biết sau lần đọc giao diện đầu tiên.
    points: std::sync::Mutex<(f64, f64)>,
    /// Sống lâu hơn `raw`: cầu nối gọi vào đây mỗi khi có hình mới.
    _woke: Option<Box<Woke>>,
}

// SAFETY: cầu nối tự khoá phần dữ liệu dùng chung, còn các lệnh gửi đi nằm trên một hàng đợi riêng của nó.
unsafe impl Send for Live {}
unsafe impl Sync for Live {}

extern "C" fn wake(ctx: *mut c_void) {
    // SAFETY: `ctx` là hộp trong `Live::_woke`, chỉ được giải phóng sau khi cầu nối đã đóng.
    let f = unsafe { &*ctx.cast::<Woke>() };
    f();
}

extern "C" fn take(ctx: *mut c_void, bytes: *const u8, row: usize, w: u32, h: u32, x: u32, y: u32, dw: u32, dh: u32) {
    // SAFETY: `ctx` là tham chiếu do `Live::frame` đưa vào và còn sống suốt lời gọi; bộ nhớ hình đang được khoá.
    let f = unsafe { &mut *ctx.cast::<&mut dyn FnMut(Shot)>() };
    let bytes = unsafe { std::slice::from_raw_parts(bytes, row * h as usize) };
    f(Shot { bytes, row, size: (w, h), dirty: (x, y, dw, dh) });
}

impl Live {
    pub fn connect(id: &str, woke: Option<Woke>) -> Result<Self> {
        let dev = CString::new(developer().context("Chưa có Xcode")?.display().to_string())?;
        let udid = CString::new(id)?;
        let mut woke = woke.map(Box::new);
        let end = Instant::now() + Duration::from_secs(20);
        // Máy vừa bật có thể chưa vẽ khung đầu tiên.
        let raw = loop {
            let mut err = std::ptr::null_mut();
            let ctx = woke.as_mut().map_or(std::ptr::null_mut(), |w| (&raw mut **w).cast());
            // SAFETY: hai chuỗi còn sống qua lời gọi; `ctx` sống tới khi `Live` bị bỏ.
            let raw = unsafe { esu_sim_open(dev.as_ptr(), udid.as_ptr(), woke.as_ref().map(|_| wake as _), ctx, &mut err) };
            if !raw.is_null() { break raw }
            let e = own(err).unwrap_or_default();
            if Instant::now() > end { bail!("Không nối được vào simulator: {e}") }
            std::thread::sleep(Duration::from_millis(300));
        };
        Ok(Self { raw, points: Default::default(), id: id.into(), _woke: woke })
    }

    pub fn frames(&self) -> u32 {
        unsafe { esu_sim_frames(self.raw) }
    }

    pub fn frame(&self, all: bool, mut f: &mut dyn FnMut(Shot)) -> bool {
        unsafe { esu_sim_frame(self.raw, all, take, (&raw mut f).cast()) }
    }

    pub fn touch(&self, phase: Phase, at: &[(f64, f64)], edge: i32) {
        let Some(a) = at.first() else { return };
        let b = at.get(1).unwrap_or(a);
        unsafe { esu_sim_touch(self.raw, phase as c_int, at.len() as c_int, a.0, a.1, b.0, b.1, edge) };
    }

    fn press(&self, usage: c_int, down: bool) {
        unsafe { esu_sim_key(self.raw, usage, down) };
        std::thread::sleep(Duration::from_millis(12));
    }

    pub fn key(&self, k: Key) -> Result<()> {
        let usage = match k {
            Key::Home | Key::Lock => {
                let which = c_int::from(k == Key::Lock);
                unsafe { esu_sim_button(self.raw, which, true) };
                std::thread::sleep(Duration::from_millis(60));
                unsafe { esu_sim_button(self.raw, which, false) };
                return Ok(());
            }
            Key::Back | Key::Recents => bail!("iPhone không có phím này"),
            Key::Enter => 0x28, Key::Escape => 0x29, Key::Delete => 0x2a, Key::Tab => 0x2b,
            Key::Right => 0x4f, Key::Left => 0x50, Key::Down => 0x51, Key::Up => 0x52,
        };
        self.press(usage, true);
        self.press(usage, false);
        Ok(())
    }

    pub fn serial(&self) -> &str {
        &self.id
    }

    pub fn letter(&self, c: char) -> Result<()> {
        let Some((usage, shift)) = usage(c) else { return self.type_text(&c.to_string()) };
        if shift { self.press(0xe1, true) }
        self.press(usage, true);
        self.press(usage, false);
        if shift { self.press(0xe1, false) }
        Ok(())
    }

    /// Bấm một phím trong lúc giữ ⌘.
    fn command(&self, usage: c_int) {
        self.press(0xe3, true);
        self.press(usage, true);
        self.press(usage, false);
        self.press(0xe3, false);
    }

    pub fn clear(&self) -> Result<()> {
        self.command(0x04);
        std::thread::sleep(Duration::from_millis(80));
        self.key(Key::Delete)
    }

    /// Dán thay vì gõ từng phím: đúng với mọi ngôn ngữ và mọi kiểu bàn phím trong máy ảo.
    pub fn type_text(&self, s: &str) -> Result<()> {
        simctl_in(&["pbcopy", &self.id], Some(s.as_bytes()), 20)?;
        self.command(0x19);
        Ok(())
    }

    pub fn orient(&self, wide: bool) -> Result<()> {
        let mut err = std::ptr::null_mut();
        if unsafe { esu_sim_orient(self.raw, if wide { 3 } else { 1 }, &mut err) } { return Ok(()) }
        Err(anyhow!("Không xoay được máy ảo: {}", own(err).unwrap_or_default()))
    }

    /// Các phần tử, và app có đang vẽ ngang không.
    pub fn nodes(&self) -> Result<(Vec<Node>, bool)> {
        let end = Instant::now() + Duration::from_secs(10);
        // Giữa lúc đổi app, hoặc khi máy vừa bật, chưa app nào nhận là đang ở trên cùng.
        loop {
            let mut err = std::ptr::null_mut();
            match own(unsafe { esu_sim_tree(self.raw, false, 0., 0., &mut err) }) {
                Some(s) => {
                    let v: Value = serde_json::from_str(&s)?;
                    if let (Some(w), Some(h)) = (v["frame"][2].as_f64(), v["frame"][3].as_f64()) && w > 0. && h > 0. { *self.points.lock().unwrap_or_else(|e| e.into_inner()) = (w, h) }
                    return Ok((flat(&v), v["frame"][2].as_f64() > v["frame"][3].as_f64()));
                }
                None if Instant::now() > end => return Err(anyhow!("{}", own(err).unwrap_or_default())),
                None => { own(err); std::thread::sleep(Duration::from_millis(300)) }
            }
        }
    }

    /// Khung của phần tử trên cùng tại một điểm. `None` khi không hỏi được.
    pub fn top_at(&self, (x, y): (f64, f64)) -> Option<(f64, f64, f64, f64)> {
        let (w, h) = *self.points.lock().unwrap_or_else(|e| e.into_inner());
        // Khi xoay ngang, iOS trả khung theo hướng khác với điểm hỏi.
        if w > h { return None }
        let mut err = std::ptr::null_mut();
        let s = own(unsafe { esu_sim_tree(self.raw, true, x * w, y * h, &mut err) });
        own(err);
        let v: Value = serde_json::from_str(&s?).ok()?;
        let n = |i: usize| v["frame"][i].as_f64();
        Some((n(0)? / w, n(1)? / h, n(2)? / w, n(3)? / h))
    }

    pub fn apps(&self) -> Result<Vec<App>> {
        Ok(self.installed()?.into_iter().map(|(id, name, _)| App { id, name }).collect())
    }

    /// (mã, tên, chương trình) của các app người dùng cài.
    fn installed(&self) -> Result<Vec<(String, String, String)>> {
        let list = simctl(&["listapps", &self.id])?;
        let json = run(os::command("/usr/bin/plutil").args(["-convert", "json", "-o", "-", "--", "-"]), Some(&list), Duration::from_secs(10))?;
        let v: Value = serde_json::from_slice(&json)?;
        Ok(v.as_object().into_iter().flatten().filter(|(_, a)| a["ApplicationType"] == "User").map(|(id, a)| {
            let s = |k: &str| a[k].as_str().unwrap_or(id).to_string();
            (id.clone(), s("CFBundleDisplayName"), s("CFBundleExecutable"))
        }).collect())
    }

    pub fn install(&self, file: &Path) -> Result<String> {
        let info = file.join("Info.plist");
        let id = run(os::command("/usr/bin/plutil").args(["-extract", "CFBundleIdentifier", "raw", "-o", "-", "--"]).arg(&info), None, Duration::from_secs(10)).context("Thư mục .app này thiếu Info.plist")?;
        simctl(&["install", &self.id, &file.display().to_string()])?;
        Ok(String::from_utf8_lossy(&id).trim().into())
    }

    pub fn launch(&self, app: &str) -> Result<()> {
        // Chữ app tự in ra, kể cả lời báo lỗi lúc văng, không vào nhật ký hệ thống.
        let out = self.output(app);
        std::fs::create_dir_all(out.parent().unwrap())?;
        // Tạo lại chứ không ghi đè: ngày tạo là lúc mở app, `crash` cần tới nó.
        let _ = std::fs::remove_file(&out);
        std::fs::write(&out, "")?;
        let to = out.display();
        simctl(&["launch", "--terminate-running-process", &format!("--stdout={to}"), &format!("--stderr={to}"), &self.id, app]).map(drop)
    }

    fn output(&self, app: &str) -> PathBuf {
        std::env::temp_dir().join("esu-sim").join(format!("{}-{app}.log", self.id))
    }

    pub fn terminate(&self, app: &str) -> Result<()> {
        if self.running(app)? { simctl(&["terminate", &self.id, app])?; }
        Ok(())
    }

    pub fn uninstall(&self, app: &str) -> Result<()> {
        simctl(&["uninstall", &self.id, app]).map(drop)
    }

    pub fn running(&self, app: &str) -> Result<bool> {
        let all = simctl(&["spawn", &self.id, "launchctl", "list"])?;
        Ok(String::from_utf8_lossy(&all).contains(&format!("UIKitApplication:{app}[")))
    }

    pub fn open_url(&self, url: &str) -> Result<()> {
        simctl(&["openurl", &self.id, url]).map(drop)
    }

    pub fn log(&self, app: &str) -> Result<String> {
        let all = self.installed()?;
        let exe = all.iter().find(|a| a.0 == app).map(|a| a.2.clone()).with_context(|| format!("Chưa cài {app}"))?;
        let exe = exe.replace(['"', '\\'], "");
        let out = simctl_in(&["spawn", &self.id, "log", "show", "--last", "3m", "--style", "compact", "--info", "--predicate", &wanted(&exe)], None, 40)?;
        let own = std::fs::read(self.output(app)).unwrap_or_default();
        // Dòng đầu là tên các cột.
        let system = String::from_utf8_lossy(&out).lines().skip(1).collect::<Vec<_>>().join("\n");
        let crash = if self.running(app).unwrap_or(true) { None } else { self.crash(app, &exe) };
        Ok(format!("{system}\n{}\n{}", String::from_utf8_lossy(&own), crash.unwrap_or_default()))
    }

    /// Báo cáo sự cố mới nhất của app trên máy này. macOS ghi nó ra vài giây sau khi app văng.
    fn crash(&self, app: &str, exe: &str) -> Option<String> {
        let dir = PathBuf::from(std::env::var_os("HOME")?).join("Library/Logs/DiagnosticReports");
        let end = Instant::now() + Duration::from_secs(6);
        // Chỉ nhận báo cáo ghi sau lần mở app gần nhất, để khỏi kể lại lần văng trước.
        let since = std::fs::metadata(self.output(app)).and_then(|m| m.created()).unwrap_or(std::time::UNIX_EPOCH).max(std::time::SystemTime::now() - Duration::from_secs(180));
        loop {
            let mut all: Vec<_> = std::fs::read_dir(&dir).ok()?.flatten().filter(|f| { let n = f.file_name(); let n = n.to_string_lossy(); n.starts_with(exe) && n.ends_with(".ips") })
                .filter_map(|f| Some((f.metadata().ok()?.modified().ok()?, f.path()))).filter(|f| f.0 > since).collect();
            all.sort();
            if let Some(s) = all.iter().rev().find_map(|f| crash(&std::fs::read_to_string(&f.1).ok()?, app, &self.id)) { return Some(s) }
            if Instant::now() > end { return None }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    pub fn dark(&self, on: bool) -> Result<()> {
        simctl(&["ui", &self.id, "appearance", if on { "dark" } else { "light" }]).map(drop)
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        unsafe { esu_sim_close(self.raw) }
    }
}

/// Chữ trên bàn phím Mỹ thành mã USB HID, và có cần giữ Shift không.
fn usage(c: char) -> Option<(c_int, bool)> {
    let digits = "1234567890";
    let (plain, shifted) = (" -=[]\\;'`,./", " _+{}|:\"~<>?");
    let codes = [0x2c, 0x2d, 0x2e, 0x2f, 0x30, 0x31, 0x33, 0x34, 0x35, 0x36, 0x37, 0x38];
    Some(match c {
        'a'..='z' => (4 + c as c_int - 'a' as c_int, false),
        'A'..='Z' => (4 + c as c_int - 'A' as c_int, true),
        _ => if let Some(i) = digits.find(c) { (0x1e + i as c_int, false) }
            else if let Some(i) = "!@#$%^&*()".find(c) { (0x1e + i as c_int, true) }
            else if let Some(i) = plain.find(c) { (codes[i], false) }
            else { (codes[shifted.find(c)?], true) },
    })
}

/// Bộ lọc nhật ký: những gì app tự ghi, lỗi mạng và lỗi nặng. Phần còn lại là chuyện nội bộ của iOS.
fn wanted(exe: &str) -> String {
    format!("process == \"{exe}\" AND eventType == logEvent AND (messageType == fault OR (messageType == error AND subsystem == \"com.apple.CFNetwork\") OR (NOT subsystem BEGINSWITH \"com.apple\" AND (senderImagePath CONTAINS \".app/\" OR senderImagePath ENDSWITH \"/Foundation\")))")
}

/// Rút gọn một báo cáo sự cố: loại lỗi, lời nhắn và các hàm đang chạy dở.
fn crash(ips: &str, app: &str, device: &str) -> Option<String> {
    let (head, body) = ips.split_once('\n')?;
    if serde_json::from_str::<Value>(head).ok()?["bundleID"] != app || !body.contains(device) { return None }
    let v: Value = serde_json::from_str(body).ok()?;
    let mut out = vec![format!("App văng lúc {}: {} {}", v["captureTime"].as_str()?, v["exception"]["type"].as_str().unwrap_or(""), v["termination"]["indicator"].as_str().unwrap_or(""))];
    out.extend(v["asi"].as_object().into_iter().flatten().flat_map(|(_, l)| l.as_array().into_iter().flatten()).filter_map(Value::as_str).map(|s| s.trim().chars().take(600).collect()));
    let frames = v["threads"][v["faultingThread"].as_u64()? as usize]["frames"].as_array()?;
    out.extend(frames.iter().take(16).map(|f| {
        let s = |k: &str| f[k].as_str();
        let image = v["usedImages"][f["imageIndex"].as_u64().unwrap_or(u64::MAX) as usize]["name"].as_str().unwrap_or("?");
        let line = s("sourceFile").map(|n| format!(" ({n}:{})", f["sourceLine"])).unwrap_or_default();
        format!("  {image}: {}{line}", s("symbol").unwrap_or("?").chars().take(160).collect::<String>())
    }));
    Some(out.join("\n"))
}

/// Trải cây ra thành danh sách, bỏ các khung bọc không nói lên điều gì.
fn flat(v: &Value) -> Vec<Node> {
    let num = |v: &Value, i: usize| v["frame"][i].as_f64().unwrap_or(0.);
    let (w, h) = (num(v, 2).max(1.), num(v, 3).max(1.));
    fn walk(v: &Value, w: f64, h: f64, out: &mut Vec<Node>) {
        let num = |i: usize| v["frame"][i].as_f64().unwrap_or(0.);
        let s = |k: &str| v[k].as_str().unwrap_or("").trim().to_string();
        let n = Node { role: s("role").trim_start_matches("AX").into(), label: s("label"), value: s("value"), id: s("id"), enabled: v["enabled"] != false, at: (num(0) / w, num(1) / h, num(2) / w, num(3) / h) };
        let seen = n.at.2 > 0. && n.at.3 > 0. && n.at.0 < 1. && n.at.1 < 1. && n.at.0 + n.at.2 > 0. && n.at.1 + n.at.3 > 0.;
        let mute = n.label.is_empty() && n.value.is_empty() && n.id.is_empty() && matches!(n.role.as_str(), "Group" | "Unknown" | "" | "Image");
        if seen && !mute { out.push(n) }
        for k in v["children"].as_array().into_iter().flatten() { walk(k, w, h, out) }
    }
    let mut out = vec![];
    walk(v, w, h, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lists_only_phones_and_tablets() {
        let v = json!({"devices": {
            "com.apple.CoreSimulator.SimRuntime.iOS-26-5": [{"name": "Esu iPhone 17", "udid": "A", "state": "Booted"}, {"name": "iPad", "udid": "B", "state": "Shutdown"}],
            "com.apple.CoreSimulator.SimRuntime.watchOS-26-0": [{"name": "Watch", "udid": "C", "state": "Booted"}],
        }});
        let d = devices(&v);
        assert_eq!(d.iter().map(|d| (d.name.as_str(), d.os.as_str(), d.on, d.ours)).collect::<Vec<_>>(), [("iPhone 17", "iOS 26.5", true, true), ("iPad", "iOS 26.5", false, false)]);
    }

    #[test]
    fn tells_why_an_app_fell() {
        let body = json!({"captureTime": "12:02", "procPath": "/x/Devices/UDID/data/Demo.app/Demo", "exception": {"type": "EXC_BREAKPOINT"}, "termination": {"indicator": "Trace/BPT trap: 5"}, "asi": {"libswiftCore.dylib": ["Index out of range"]},
            "faultingThread": 0, "usedImages": [{"name": "Demo"}], "threads": [{"frames": [{"imageIndex": 0, "symbol": "Home.body.getter", "sourceFile": "main.swift", "sourceLine": 12}]}]});
        let ips = format!("{}\n{body}", json!({"bundleID": "a.b"}));
        assert_eq!(crash(&ips, "a.b", "UDID").unwrap(), "App văng lúc 12:02: EXC_BREAKPOINT Trace/BPT trap: 5\nIndex out of range\n  Demo: Home.body.getter (main.swift:12)");
        assert!(crash(&ips, "a.c", "UDID").is_none() && crash(&ips, "a.b", "KHÁC").is_none());
    }

    #[test]
    fn letters_have_codes() {
        assert_eq!([usage('a'), usage('Z'), usage('0'), usage('@'), usage('?'), usage('ă')], [Some((4, false)), Some((29, true)), Some((0x27, false)), Some((0x1f, true)), Some((0x38, true)), None]);
    }

    #[test]
    fn flattens_the_tree() {
        let v = json!({"role": "AXApplication", "label": "A", "frame": [0, 0, 400, 800], "children": [
            {"role": "AXGroup", "frame": [0, 0, 400, 800], "children": [{"role": "AXButton", "label": "Đăng nhập", "enabled": false, "frame": [100, 400, 200, 40]}]},
            {"role": "AXButton", "label": "Ngoài màn hình", "frame": [0, 900, 10, 10]},
        ]});
        let n = flat(&v);
        assert_eq!(n.len(), 2);
        assert_eq!((n[1].role.as_str(), n[1].enabled, n[1].center()), ("Button", false, (0.5, 0.525)));
    }
}
