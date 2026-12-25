//! Emulator của Google chạy ẩn: hình lấy qua bộ nhớ dùng chung, chạm và gõ qua cổng gRPC, app và nhật ký qua adb.
use crate::h2::{Client, bytes, fields, number};
use crate::shm::Shared;
use crate::{App, Device, Key, Kind, Node, Phase, Shot, Woke, home, run};
use anyhow::{Context, Result, bail, ensure};
use esu_core::{os, process};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Kiến trúc của ảnh hệ thống hợp với máy này.
pub const ABI: &str = if cfg!(target_arch = "aarch64") { "arm64-v8a" } else { "x86_64" };

/// Bộ công cụ Android trên máy.
#[derive(Clone, Debug, PartialEq)]
pub struct Sdk {
    pub root: PathBuf,
    /// Do Esu tải về, nên Esu được phép xoá.
    pub ours: bool,
}

impl Sdk {
    pub fn adb(&self) -> PathBuf {
        self.root.join("platform-tools").join(os::exe("adb"))
    }

    pub fn emulator(&self) -> PathBuf {
        self.root.join("emulator").join(os::exe("emulator"))
    }

    /// Ảnh hệ thống dùng được: (đường dẫn trong SDK, số phiên bản Android), mới nhất trước.
    pub fn images(&self) -> Vec<(String, u32)> {
        let dirs = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect::<Vec<_>>();
        let base = self.root.join("system-images");
        let mut out = vec![];
        for api in dirs(&base) {
            let Some(n) = level(&api) else { continue };
            for tag in dirs(&base.join(&api)) {
                // Đồng hồ, TV và xe hơi có giao diện khác hẳn.
                if !tag.starts_with("google_apis") && tag != "default" && tag != "aosp_atd" && tag != "google_atd" { continue }
                if base.join(&api).join(&tag).join(ABI).join("system.img").is_file() { out.push((format!("system-images/{api}/{tag}/{ABI}/"), n)) }
            }
        }
        out.sort_by_key(|i| std::cmp::Reverse(i.1));
        out
    }

    pub fn ready(&self) -> bool {
        self.adb().is_file() && self.emulator().is_file() && !self.images().is_empty()
    }
}

/// `android-36` hoặc `android-36.1` là 36.
fn level(api: &str) -> Option<u32> {
    api.strip_prefix("android-")?.split(['.', '-']).next()?.parse().ok()
}

/// Bộ có sẵn trên máy nếu đủ dùng, không thì bộ riêng của Esu.
pub fn sdk(dir: &Path) -> Sdk {
    let env = ["ANDROID_HOME", "ANDROID_SDK_ROOT"].iter().filter_map(std::env::var_os).map(PathBuf::from);
    let h = os::home();
    let usual = if cfg!(target_os = "macos") { h.join("Library/Android/sdk") } else if cfg!(windows) { std::env::var_os("LOCALAPPDATA").map_or_else(|| h.join("AppData/Local"), PathBuf::from).join("Android/Sdk") } else { h.join("Android/Sdk") };
    env.chain([usual]).map(|root| Sdk { root, ours: false }).find(Sdk::ready).unwrap_or(Sdk { root: home(dir).join("sdk"), ours: true })
}

fn avds(dir: &Path) -> PathBuf {
    home(dir).join("avd")
}

/// Nơi Android Studio cất máy ảo của người dùng.
fn usual_avds() -> PathBuf {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    env("ANDROID_AVD_HOME").or_else(|| env("ANDROID_USER_HOME").map(|p| p.join("avd"))).unwrap_or_else(|| os::home().join(".android/avd"))
}

/// Giá trị trong file `.ini` của máy ảo.
fn ini(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| { let (k, v) = l.split_once('=')?; (k.trim() == key).then(|| v.trim().to_string()) })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Running {
    pid: i32,
    port: u16,
    grpc: u16,
}

impl Running {
    fn file(dir: &Path, id: &str) -> PathBuf {
        home(dir).join("run").join(format!("{id}.json"))
    }

    fn of(dir: &Path, id: &str) -> Option<Self> {
        let r: Self = serde_json::from_slice(&std::fs::read(Self::file(dir, id)).ok()?).ok()?;
        // Số tiến trình có thể đã sang chương trình khác: phải còn mở cổng của máy ảo.
        (process::alive(r.pid) && std::net::TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, r.port).into(), Duration::from_millis(300)).is_ok()).then_some(r)
    }

    fn serial(&self) -> String {
        format!("emulator-{}", self.port)
    }
}

/// Mã máy ảo cũng là tên file.
fn id_ok(id: &str) -> bool {
    !id.is_empty() && !id.starts_with(['.', '-']) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// (mã, thư mục, do Esu tạo).
fn found(dir: &Path) -> Vec<(String, PathBuf, bool)> {
    [(avds(dir), true), (usual_avds(), false)].into_iter().flat_map(|(base, ours)| {
        std::fs::read_dir(&base).into_iter().flatten().flatten().filter_map(move |e| {
            let p = e.path();
            if p.extension()? != "ini" { return None }
            let id = p.file_stem()?.to_str()?.to_string();
            let at = ini(&std::fs::read_to_string(&p).ok()?, "path").map(PathBuf::from).filter(|p| p.is_dir()).unwrap_or_else(|| p.with_extension("avd"));
            (id_ok(&id) && at.join("config.ini").is_file()).then_some((id, at, ours))
        })
    }).collect()
}

pub fn list(dir: &Path) -> Vec<Device> {
    let mut v: Vec<_> = found(dir).into_iter().filter_map(|(id, at, ours)| {
        let c = std::fs::read_to_string(at.join("config.ini")).ok()?;
        let api = ini(&c, "image.sysdir.1")?.replace('\\', "/").split('/').find_map(level)?;
        let name = ini(&c, "avd.ini.displayname").filter(|s| !s.is_empty()).unwrap_or_else(|| id.replace('_', " "));
        Some(Device { kind: Kind::Android, on: Running::of(dir, &id).is_some(), id, name, os: format!("Android {}", release(api)), ours })
    }).collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// Số API thành tên bản Android người dùng quen gọi.
pub fn release(api: u32) -> String {
    match api { 28 => "9".into(), 29 => "10".into(), 30 => "11".into(), 31 => "12".into(), 32 => "12L".into(), n @ 33.. => (n - 20).to_string(), n => format!("API {n}") }
}

pub fn folder_of(dir: &Path, d: &Device) -> Option<PathBuf> {
    found(dir).into_iter().find(|f| f.0 == d.id && f.2 == d.ours).map(|f| f.1)
}

/// Tạo máy ảo mới cho Esu trên một ảnh hệ thống đã có.
pub fn create(dir: &Path, image: &(String, u32)) -> Result<Device> {
    let base = avds(dir);
    std::fs::create_dir_all(&base)?;
    let id = (1..).map(|n| if n == 1 { format!("esu_phone_{}", image.1) } else { format!("esu_phone_{}_{n}", image.1) }).find(|id| !base.join(format!("{id}.ini")).exists()).unwrap();
    let name = format!("Phone Android {}{}", release(image.1), id.strip_prefix(&format!("esu_phone_{}_", image.1)).map(|n| format!(" ({n})")).unwrap_or_default());
    let at = base.join(format!("{id}.avd"));
    std::fs::create_dir(&at)?;
    let (tag, cores) = (image.0.split('/').nth(2).unwrap_or("google_apis"), std::thread::available_parallelism().map_or(2, |n| n.get() / 2).clamp(2, 4));
    std::fs::write(at.join("config.ini"), format!("\
AvdId={id}
avd.ini.displayname={name}
avd.ini.encoding=UTF-8
abi.type={ABI}
hw.cpu.arch={}
hw.cpu.ncore={cores}
hw.ramSize=2048
hw.lcd.width=1080
hw.lcd.height=2400
hw.lcd.density=420
hw.gpu.enabled=yes
hw.gpu.mode=host
hw.keyboard=yes
hw.mainKeys=no
hw.initialOrientation=portrait
hw.camera.back=emulated
hw.camera.front=emulated
disk.dataPartition.size=6G
image.sysdir.1={}
tag.id={tag}
", if ABI == "x86_64" { "x86_64" } else { "arm64" }, image.0))?;
    std::fs::write(base.join(format!("{id}.ini")), format!("avd.ini.encoding=UTF-8\npath={}\ntarget=android-{}\n", at.display(), image.1))?;
    Ok(Device { kind: Kind::Android, id, name, os: format!("Android {}", release(image.1)), on: false, ours: true })
}

fn free_port() -> Result<u16> {
    let free = |p| TcpListener::bind((Ipv4Addr::LOCALHOST, p)).is_ok();
    (5554..5680).step_by(2).find(|p| free(*p) && free(p + 1)).context("Hết cổng cho máy ảo Android")
}

pub fn start(dir: &Path, d: &Device) -> Result<()> {
    if Running::of(dir, &d.id).is_some() { return Ok(()) }
    let sdk = sdk(dir);
    ensure!(sdk.emulator().is_file(), "Chưa có emulator Android");
    let (port, grpc) = (free_port()?, TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?.local_addr()?.port());
    let logs = home(dir).join("run");
    std::fs::create_dir_all(&logs)?;
    let log = logs.join(format!("{}.log", d.id));
    let out = std::fs::File::create(&log)?;
    let mut c = os::command(sdk.emulator());
    c.args(["-avd", &d.id, "-port", &port.to_string(), "-grpc", &grpc.to_string(), "-grpc-use-token", "-no-window", "-share-vid", "-no-audio", "-no-boot-anim", "-gpu", "host", "-no-metrics"])
        .env("ANDROID_SDK_ROOT", &sdk.root).env("ANDROID_HOME", &sdk.root).stdin(Stdio::null()).stdout(out.try_clone()?).stderr(out);
    if d.ours { c.env("ANDROID_AVD_HOME", avds(dir)); }
    // Nhóm riêng: Esu tự đóng máy ảo khi cần, không để nó chết theo tín hiệu gửi cho IDE.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut c, 0);
    let mut child = c.spawn().context("Không mở được emulator Android")?;
    let r = Running { pid: child.id() as i32, port, grpc };
    std::fs::write(Running::file(dir, &d.id), serde_json::to_vec(&r)?)?;
    let end = Instant::now() + Duration::from_secs(300);
    loop {
        if let Some(s) = child.try_wait()? {
            let text = std::fs::read_to_string(&log).unwrap_or_default();
            let why: Vec<_> = text.lines().filter(|l| ["ERROR", "FATAL", "PANIC"].iter().any(|k| l.contains(k))).map(|l| l.split_once('|').map_or(l, |x| x.1).trim()).collect();
            bail!("Máy ảo Android tự đóng ({s}). {}", why[why.len().saturating_sub(3)..].join("\n"));
        }
        let up = adb(&sdk, &r.serial(), &["shell", "getprop", "sys.boot_completed"], None, 10).is_ok_and(|o| o.trim_ascii() == b"1");
        if up { break }
        if Instant::now() > end {
            process::signal(r.pid, process::Signal::Kill);
            bail!("Máy ảo Android chưa bật xong sau 5 phút");
        }
        std::thread::sleep(Duration::from_millis(400));
    }
    // Emulator giả làm bút cảm ứng, nên bàn phím Google hiện bảng dạy viết tay che mất app.
    if d.ours { let _ = adb(&sdk, &r.serial(), &["shell", "settings", "put", "secure", "stylus_handwriting_enabled", "0"], None, 10); }
    // Đợi ở luồng riêng để không để lại tiến trình zombie.
    std::thread::spawn(move || child.wait());
    Ok(())
}

pub fn stop(dir: &Path, d: &Device) -> Result<()> {
    let Some(r) = Running::of(dir, &d.id) else { return Ok(()) };
    let _ = adb(&sdk(dir), &r.serial(), &["emu", "kill"], None, 15);
    // Nó lưu trạng thái trước khi đóng để lần sau bật nhanh.
    let end = Instant::now() + Duration::from_secs(40);
    while process::alive(r.pid) && Instant::now() < end { std::thread::sleep(Duration::from_millis(100)) }
    if process::alive(r.pid) { process::signal(r.pid, process::Signal::Kill) }
    let _ = std::fs::remove_file(Running::file(dir, &d.id));
    Ok(())
}

pub fn quit(dir: &Path, d: &Device) {
    if let Some(r) = Running::of(dir, &d.id) {
        let _ = os::command(sdk(dir).adb()).args(["-s", &r.serial(), "emu", "kill"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
    }
}

/// Xoá phần dữ liệu, giữ cấu hình: lần bật sau máy như mới.
pub fn erase(dir: &Path, d: &Device) -> Result<()> {
    let at = folder_of(dir, d).context("Không tìm thấy máy ảo này")?;
    for e in std::fs::read_dir(&at)?.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let data = ["userdata", "cache.img", "sdcard.img", "encryptionkey", "data"].iter().any(|p| n.starts_with(p));
        if n == "snapshots" || n == "data" && e.path().is_dir() { std::fs::remove_dir_all(e.path())? } else if data && e.path().is_file() { std::fs::remove_file(e.path())? }
    }
    Ok(())
}

pub fn delete(dir: &Path, d: &Device) -> Result<()> {
    ensure!(d.ours && id_ok(&d.id), "Máy ảo này không phải do Esu tạo nên Esu không xoá");
    let base = avds(dir);
    let at = base.join(format!("{}.avd", d.id));
    if at.is_dir() { std::fs::remove_dir_all(at)? }
    std::fs::remove_file(base.join(format!("{}.ini", d.id)))?;
    for ext in ["json", "log"] { let _ = std::fs::remove_file(home(dir).join("run").join(format!("{}.{ext}", d.id))); }
    Ok(())
}

fn adb(sdk: &Sdk, serial: &str, args: &[&str], input: Option<&[u8]>, most: u64) -> Result<Vec<u8>> {
    run(Command::args(&mut os::command(sdk.adb()), ["-s", serial]).args(args), input, Duration::from_secs(most))
}

/// Đặt chữ vào dòng lệnh của shell trong máy ảo.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

struct Pipe {
    client: Client,
    /// Luồng gửi thao tác, giữ đúng thứ tự.
    input: u32,
}

pub struct Live {
    sdk: Sdk,
    serial: String,
    grpc: u16,
    token: String,
    pipe: Mutex<Option<Pipe>>,
    screen: Arc<Shared>,
    drawn: AtomicU32,
    size: (u32, u32),
    end: Arc<AtomicBool>,
}

impl Live {
    pub fn connect(dir: &Path, d: &Device, woke: Option<Woke>) -> Result<Self> {
        let r = Running::of(dir, &d.id).context("Máy ảo chưa bật")?;
        let token = token(r.pid).context("Chưa có mã để điều khiển emulator")?;
        let end = Instant::now() + Duration::from_secs(10);
        let screen = loop {
            match Shared::open(&format!("videmulator{}", r.port)) {
                Ok(s) if s.picture().is_some() => break Arc::new(s),
                Ok(_) | Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(200)),
                Ok(_) => bail!("Máy ảo chưa đưa hình ra"),
                Err(e) => return Err(e),
            }
        };
        let (_, w, h) = screen.picture().context("Máy ảo chưa đưa hình ra")?;
        let stop = Arc::new(AtomicBool::new(false));
        if let Some(woke) = woke {
            let (s, stop) = (screen.clone(), stop.clone());
            // Emulator không báo khi có hình mới, chỉ tăng số khung trong vùng nhớ.
            std::thread::spawn(move || {
                let (mut last, mut idle) = (s.number(), 0u32);
                while !stop.load(Relaxed) {
                    let n = s.number();
                    if n != last { (last, idle) = (n, 0); woke() } else { idle = idle.saturating_add(1) }
                    std::thread::sleep(Duration::from_millis(if idle < 250 { 4 } else { 15 }));
                }
            });
        }
        Ok(Self { sdk: sdk(dir), serial: r.serial(), grpc: r.grpc, token, pipe: Mutex::new(None), screen, drawn: AtomicU32::new(u32::MAX), size: (w, h), end: stop })
    }

    fn adb(&self, args: &[&str], most: u64) -> Result<String> {
        Ok(String::from_utf8_lossy(&adb(&self.sdk, &self.serial, args, None, most)?).into_owned())
    }

    fn shell(&self, line: &str) -> Result<String> {
        self.adb(&["shell", line], 30)
    }

    /// Dùng cổng gRPC, tự nối lại nếu lần trước đã đứt.
    fn piped<T>(&self, f: impl FnOnce(&Pipe) -> Result<T>) -> Result<T> {
        let mut p = self.pipe.lock().unwrap();
        if p.as_ref().is_none_or(|p| p.client.closed()) {
            let client = Client::connect(self.grpc, &self.token)?;
            let input = client.stream("streamInputEvent")?;
            *p = Some(Pipe { client, input });
        }
        let out = f(p.as_ref().unwrap());
        if out.is_err() { *p = None }
        out
    }

    pub fn frames(&self) -> u32 {
        self.screen.number()
    }

    pub fn frame(&self, all: bool, f: &mut dyn FnMut(Shot)) -> bool {
        let n = self.screen.number();
        if self.drawn.swap(n, Relaxed) == n && !all { return false }
        let Some((b, w, h)) = self.screen.picture() else { return false };
        f(Shot { bytes: b, row: w as usize * 4, size: (w, h), dirty: (0, 0, w, h) });
        true
    }

    pub fn touch(&self, phase: Phase, at: &[(f64, f64)], _edge: i32) {
        let mut all = vec![];
        for (i, p) in at.iter().enumerate() {
            let mut t = vec![];
            let to = |v: f64, n: u32| (v.clamp(0., 1.) * f64::from(n - 1)).round() as u64;
            number(&mut t, 1, to(p.0, self.size.0));
            number(&mut t, 2, to(p.1, self.size.1));
            number(&mut t, 3, i as u64);
            // Lực bằng 0 là nhấc ngón.
            number(&mut t, 4, if phase == Phase::Up { 0 } else { 1024 });
            bytes(&mut all, 1, &t);
        }
        let mut e = vec![];
        bytes(&mut e, 2, &all);
        if let Err(e) = self.piped(|p| p.client.send(p.input, &e)) { eprintln!("esu-sim: {e:#}") }
    }

    pub fn key(&self, k: Key) -> Result<()> {
        let name = match k {
            Key::Home => "GoHome", Key::Back => "GoBack", Key::Recents => "AppSwitch", Key::Lock => "Power", Key::Enter => "Enter", Key::Delete => "Backspace",
            Key::Tab => "Tab", Key::Escape => "Escape", Key::Left => "ArrowLeft", Key::Right => "ArrowRight", Key::Up => "ArrowUp", Key::Down => "ArrowDown",
        };
        let (mut k, mut e) = (vec![], vec![]);
        number(&mut k, 2, 2);
        bytes(&mut k, 4, name.as_bytes());
        bytes(&mut e, 1, &k);
        self.piped(|p| p.client.send(p.input, &e))
    }

    pub fn serial(&self) -> &str {
        &self.serial
    }

    /// Nối sẵn đường gửi thao tác, và hỏi máy đang nằm theo hướng nào: nó nhớ hướng của lần dùng trước.
    pub fn warm(&self) -> u8 {
        let _ = self.piped(|_| Ok(()));
        self.shell("cmd window user-rotation").ok().and_then(|s| s.trim().strip_prefix("lock")?.trim().parse().ok()).unwrap_or(0)
    }

    pub fn clear(&self) -> Result<()> {
        // Ctrl+A rồi xoá.
        self.shell("input keycombination 113 29 && input keyevent 67").map(drop)
    }

    pub fn letter(&self, c: char) -> Result<()> {
        self.type_text(&c.to_string())
    }

    pub fn type_text(&self, s: &str) -> Result<()> {
        if s.bytes().all(|b| (32..127).contains(&b)) {
            let (mut k, mut e) = (vec![], vec![]);
            bytes(&mut k, 5, s.as_bytes());
            bytes(&mut e, 1, &k);
            return self.piped(|p| p.client.send(p.input, &e));
        }
        // Bàn phím của emulator chỉ gõ được ASCII, nên chữ có dấu đi qua khay nhớ tạm.
        let mut c = vec![];
        bytes(&mut c, 1, s.as_bytes());
        self.piped(|p| p.client.call("setClipboard", &c))?;
        let same = |p: &Pipe| Ok(fields(&p.client.call("getClipboard", &[])?).iter().any(|f| f.0 == 1 && f.2 == s.as_bytes()));
        for _ in 0..20 { if self.piped(same)? { break } std::thread::sleep(Duration::from_millis(50)) }
        self.shell("input keyevent 279").map(drop)
    }

    pub fn orient(&self, wide: bool) -> Result<()> {
        self.shell(&format!("cmd window user-rotation lock {}", u8::from(wide))).map(drop)
    }

    /// Các phần tử, và hướng app đang vẽ.
    pub fn nodes(&self) -> Result<(Vec<Node>, u8)> {
        // uiautomator đọc xong thì tự đặt lại hướng xoay theo app đang mở, nên phải nhớ và trả lại.
        let out = self.shell("r=$(cmd window user-rotation); uiautomator dump --compressed /data/local/tmp/esu.xml >/dev/null 2>&1; cmd window user-rotation $r >/dev/null; cat /data/local/tmp/esu.xml; rm -f /data/local/tmp/esu.xml")?;
        ensure!(out.contains("<hierarchy"), "Chưa đọc được các phần tử vì màn hình đang chuyển động. Hãy xem ảnh màn hình.");
        flat(&out, self.size)
    }

    pub fn apps(&self) -> Result<Vec<App>> {
        let all = self.shell("pm list packages -3")?;
        Ok(all.lines().filter_map(|l| l.trim().strip_prefix("package:")).map(|s| App { id: s.into(), name: s.into() }).collect())
    }

    pub fn install(&self, file: &Path) -> Result<String> {
        let id = package(file)?;
        let out = self.adb(&["install", "-r", "-t", &file.display().to_string()], 300)?;
        ensure!(out.contains("Success"), "{}", out.trim());
        Ok(id)
    }

    pub fn launch(&self, app: &str) -> Result<()> {
        let main = self.shell(&format!("cmd package resolve-activity --brief -a android.intent.action.MAIN -c android.intent.category.LAUNCHER {app}"))?;
        let main = main.lines().map(str::trim).rfind(|l| l.contains('/')).with_context(|| format!("Chưa cài {app}, hoặc app này không có màn hình để mở"))?;
        let out = self.shell(&format!("am start -S -W -n {}", quoted(main)))?;
        ensure!(!out.contains("Error"), "{}", out.trim());
        Ok(())
    }

    pub fn terminate(&self, app: &str) -> Result<()> {
        self.shell(&format!("am force-stop {app}")).map(drop)
    }

    pub fn uninstall(&self, app: &str) -> Result<()> {
        self.adb(&["uninstall", app], 60).map(drop)
    }

    pub fn running(&self, app: &str) -> Result<bool> {
        Ok(!self.shell(&format!("pidof {app} || true"))?.trim().is_empty())
    }

    pub fn open_url(&self, url: &str) -> Result<()> {
        let out = self.shell(&format!("am start -a android.intent.action.VIEW -d {}", quoted(url)))?;
        ensure!(!out.contains("Error"), "{}", out.trim());
        Ok(())
    }

    pub fn log(&self, app: &str) -> Result<String> {
        let pid = self.shell(&format!("pidof {app} || true"))?;
        // App đã chết thì xem nhật ký lúc văng.
        match pid.split_whitespace().next().filter(|p| p.bytes().all(|b| b.is_ascii_digit())) {
            Some(p) => self.shell(&format!("logcat -d -t 2000 --pid={p}")),
            None => self.shell("logcat -d -b crash -t 300"),
        }
    }

    pub fn dark(&self, on: bool) -> Result<()> {
        self.shell(if on { "cmd uimode night yes" } else { "cmd uimode night no" }).map(drop)
    }
}

/// Mã gRPC mà emulator tự sinh ra mỗi lần chạy và ghi trong hồ sơ của tiến trình đó.
fn token(pid: i32) -> Option<String> {
    let dir = if cfg!(target_os = "macos") { os::home().join("Library/Caches/TemporaryItems") }
        else if cfg!(windows) { PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Temp") }
        else { std::env::var_os("XDG_RUNTIME_DIR").map_or_else(|| os::home().join(".android"), PathBuf::from) };
    let ini = std::fs::read_to_string(dir.join(format!("avd/running/pid_{pid}.ini"))).ok();
    ini.as_deref().and_then(|s| s.lines().find_map(|l| l.strip_prefix("grpc.token="))).map(|t| t.trim().to_string())
        // Bản emulator cũ dùng chung mã với cổng điều khiển telnet.
        .or_else(|| Some(std::fs::read_to_string(os::home().join(".emulator_console_auth_token")).ok()?.trim().to_string()))
}

impl Drop for Live {
    fn drop(&mut self) {
        self.end.store(true, Relaxed);
    }
}

fn flat(xml: &str, size: (u32, u32)) -> Result<(Vec<Node>, u8)> {
    let from = xml.find("<?xml").or_else(|| xml.find("<hierarchy")).unwrap_or(0);
    let to = xml.rfind("</hierarchy>").map_or(xml.len(), |i| i + 12);
    let doc = roxmltree::Document::parse(&xml[from..to]).context("Không đọc được cây giao diện")?;
    let rect = |n: &roxmltree::Node| -> Option<[f64; 4]> {
        let v: Vec<f64> = n.attribute("bounds")?.split(['[', ']', ',']).filter_map(|s| s.parse().ok()).collect();
        Some([*v.first()?, *v.get(1)?, *v.get(2)?, *v.get(3)?])
    };
    let all: Vec<_> = doc.descendants().filter(|n| n.has_tag_name("node")).collect();
    // Máy nằm ngang thì hai chiều đổi chỗ. Không suy từ các phần tử được: chúng có thể chừa chỗ cho camera.
    let turn = doc.root_element().attribute("rotation").and_then(|r| r.parse::<u8>().ok()).unwrap_or(0) % 4;
    let wide = turn % 2 == 1;
    let (w, h) = if wide { (f64::from(size.1), f64::from(size.0)) } else { (f64::from(size.0), f64::from(size.1)) };
    let yes = |n: &roxmltree::Node, k: &str| n.attribute(k) == Some("true");
    Ok((all.iter().filter_map(|n| {
        let r = rect(n)?;
        let s = |k: &str| n.attribute(k).unwrap_or("").trim().to_string();
        let act = yes(n, "clickable") || yes(n, "long-clickable") || yes(n, "checkable");
        let (text, about) = (s("text"), s("content-desc"));
        let mut label = if about.is_empty() { text.clone() } else { about.clone() };
        // Nút của Android thường để chữ ở phần tử con.
        if label.is_empty() && act { label = n.descendants().filter_map(|k| k.attribute("text").or(k.attribute("content-desc")).map(str::trim).filter(|s| !s.is_empty())).take(3).collect::<Vec<_>>().join(", ") }
        let id = s("resource-id");
        let role = s("class").rsplit('.').next().unwrap_or("").to_string();
        let field = role.contains("EditText");
        if r[2] <= r[0] || r[3] <= r[1] || label.is_empty() && !act && !field && !yes(n, "scrollable") { return None }
        let mut value = if about.is_empty() || about == text { String::new() } else { text };
        for (k, v) in [("checked", "checked"), ("selected", "selected"), ("focused", "focused"), ("password", "password")] { if yes(n, k) { value = format!("{value} {v}").trim().into() } }
        Some(Node { role, label, value, id: id.rsplit('/').next().unwrap_or("").into(), enabled: !matches!(n.attribute("enabled"), Some("false")), at: (r[0] / w, r[1] / h, (r[2] - r[0]) / w, (r[3] - r[1]) / h) })
    }).collect(), turn))
}

/// Tên gói ghi trong AndroidManifest của file `.apk` (XML nhị phân).
fn package(file: &Path) -> Result<String> {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::fs::File::open(file)?).context("File .apk hỏng")?;
    let mut b = vec![];
    z.by_name("AndroidManifest.xml").context("File .apk thiếu AndroidManifest.xml")?.take(8 << 20).read_to_end(&mut b)?;
    manifest(&b).filter(|s| id_ok(s)).context("Không đọc được tên gói trong file .apk")
}

fn manifest(b: &[u8]) -> Option<String> {
    let (u16at, u32at) = (|i: usize| Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?) as usize), |i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize));
    let mut at = u16at(2)?;
    let mut pool = None;
    let string = |pool: usize, n: usize| -> Option<String> {
        let utf8 = u32at(pool + 16)? & 0x100 != 0;
        let s = pool + u32at(pool + 20)? + u32at(pool + 28 + n.checked_mul(4)?)?;
        if utf8 {
            let skip = |i: usize| Some(if *b.get(i)? & 0x80 != 0 { 2 } else { 1 });
            let l = s + skip(s)?;
            let n = if b.get(l)? & 0x80 != 0 { (*b.get(l)? as usize & 0x7f) << 8 | *b.get(l + 1)? as usize } else { *b.get(l)? as usize };
            let from = l + skip(l)?;
            return String::from_utf8(b.get(from..from + n)?.to_vec()).ok();
        }
        let n = u16at(s)?;
        String::from_utf16(&(0..n).map(|i| u16at(s + 2 + i * 2).map(|c| c as u16)).collect::<Option<Vec<_>>>()?).ok()
    };
    loop {
        let (kind, size) = (u16at(at)?, u32at(at + 4)?);
        match kind {
            0x0001 => pool = Some(at),
            // Thẻ đầu tiên luôn là <manifest>.
            0x0102 => {
                let (pool, first, each, n) = (pool?, at + 16 + u16at(at + 24)?, u16at(at + 26)?, u16at(at + 28)?);
                return (0..n).find_map(|i| { let a = first + i * each; (string(pool, u32at(a + 4)?)? == "package").then(|| string(pool, u32at(a + 8)?)).flatten() });
            }
            _ => {}
        }
        if size < 8 { return None }
        at += size;
    }
}

/// Những máy ảo còn đang chạy do Esu bật.
pub fn running(dir: &Path) -> HashSet<String> {
    found(dir).into_iter().map(|f| f.0).filter(|id| Running::of(dir, id).is_some()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_screen() {
        let n = flat(r#"junk<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation="0"><node class="android.widget.FrameLayout" bounds="[0,0][1000,2000]" enabled="true"><node class="android.view.View" clickable="true" enabled="true" bounds="[100,200][300,400]" resource-id="com.a:id/login"><node class="android.widget.TextView" text="Đăng nhập" enabled="true" bounds="[110,210][290,390]"/></node><node class="android.widget.EditText" text="" password="true" enabled="false" bounds="[0,500][1000,600]"/></node></hierarchy>"#, (1000, 2000)).unwrap().0;
        assert_eq!(n.iter().map(|n| (n.role.as_str(), n.label.as_str(), n.id.as_str(), n.value.as_str(), n.enabled)).collect::<Vec<_>>(), [("View", "Đăng nhập", "login", "", true), ("TextView", "Đăng nhập", "", "", true), ("EditText", "", "", "password", false)]);
        assert!((n[0].center().0 - 0.2).abs() < 1e-9 && (n[0].center().1 - 0.15).abs() < 1e-9);
    }

    #[test]
    fn makes_and_removes_only_its_own() {
        let d = std::env::temp_dir().join(format!("esu-avd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let img = ("system-images/android-36/google_apis/x/".to_string(), 36);
        let (a, b) = (create(&d, &img).unwrap(), create(&d, &img).unwrap());
        assert_eq!((a.id.as_str(), a.os.as_str(), b.name.as_str()), ("esu_phone_36", "Android 16", "Phone Android 16 (2)"));
        assert_eq!(list(&d).iter().filter(|x| x.ours).count(), 2);
        std::fs::write(folder_of(&d, &a).unwrap().join("userdata-qemu.img"), "x").unwrap();
        erase(&d, &a).unwrap();
        let left: Vec<_> = std::fs::read_dir(folder_of(&d, &a).unwrap()).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["config.ini"]);
        delete(&d, &a).unwrap();
        assert!(delete(&d, &Device { ours: false, ..b.clone() }).is_err());
        assert_eq!(list(&d).iter().filter(|x| x.ours).map(|x| x.id.clone()).collect::<Vec<_>>(), [b.id]);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn versions_and_quotes() {
        assert_eq!([level("android-36"), level("android-36.1"), level("android-36-ext19"), level("android-canary-2026")], [Some(36), Some(36), Some(36), None]);
        assert_eq!(quoted("a'b $(x)"), r"'a'\''b $(x)'");
        assert!(id_ok("esu_phone_36") && !id_ok("../x") && !id_ok(".x"));
        assert_eq!(manifest(b"\x03\x00\x08\x00"), None);
    }
}
