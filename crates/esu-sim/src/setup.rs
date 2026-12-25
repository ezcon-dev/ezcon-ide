//! Kiểm máy còn thiếu gì để chạy simulator, và tải phần thiếu thẳng từ Apple hoặc Google.
use crate::android::{ABI, Sdk, release};
use crate::{folder, home};
use anyhow::{Context, Result, bail, ensure};
use esu_core::os;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

const REPO: &str = "https://dl.google.com/android/repository/";
const IMAGES: &str = "https://dl.google.com/android/repository/sys-img/google_apis/";

/// Việc còn thiếu trước khi chạy được simulator iOS.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ios {
    /// Không phải macOS.
    Never,
    Xcode,
    /// Chưa đồng ý giấy phép hoặc chưa mở Xcode lần đầu.
    Setup,
    Runtime,
    Ready,
}

pub fn ios() -> Ios {
    #[cfg(target_os = "macos")]
    {
        if crate::ios::developer().is_none() { return Ios::Xcode }
        match crate::ios::runtimes() { Err(_) => Ios::Setup, Ok(r) if r.is_empty() => Ios::Runtime, Ok(_) => Ios::Ready }
    }
    #[cfg(not(target_os = "macos"))]
    Ios::Never
}

/// Tiến độ của một lần tải, để giao diện đọc trong lúc luồng nền làm việc.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub stop: AtomicBool,
    /// Việc đang làm.
    pub step: Mutex<String>,
}

impl Progress {
    /// Từ 0 tới 1.
    pub fn part(&self) -> f32 {
        let all = self.total.load(Relaxed);
        if all == 0 { 0. } else { (self.done.load(Relaxed) as f64 / all as f64).min(1.) as f32 }
    }

    fn at(&self, s: &str) {
        *self.step.lock().unwrap() = s.into();
    }

    fn check(&self) -> Result<()> {
        ensure!(!self.stop.load(Relaxed), "Đã dừng tải");
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha1: String,
    /// Chỗ đặt trong SDK.
    pub to: String,
}

/// Những gói cần tải, kèm giấy phép người dùng phải đồng ý.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub api: u32,
    pub parts: Vec<Part>,
    pub license: String,
}

impl Plan {
    pub fn size(&self) -> u64 {
        self.parts.iter().map(|p| p.size).sum()
    }

    /// Chỗ trống cần có: gói nén, phần giải nén và dữ liệu của máy ảo đầu tiên.
    pub fn room(&self) -> u64 {
        self.size() * 4
    }
}

/// Emulator của Google không có bản cho Linux ARM.
pub const ANDROID: bool = !cfg!(all(target_os = "linux", target_arch = "aarch64"));

fn agent(time: Duration) -> ureq::Agent {
    ureq::Agent::new_with_config(ureq::Agent::config_builder().https_only(true).timeout_connect(Some(Duration::from_secs(20))).timeout_global(Some(time)).user_agent("esu-ide").build())
}

/// Hỏi Google các gói mới nhất. Chưa tải gì.
pub fn plan(dir: &Path) -> Result<Plan> {
    ensure!(ANDROID, "Google không có emulator Android cho Linux trên chip ARM");
    let get = |url: String| -> Result<String> {
        agent(Duration::from_secs(60)).get(&url).call().context("Không hỏi được Google về emulator Android")?.body_mut().with_config().limit(8 << 20).read_to_string().context("Không hỏi được Google về emulator Android")
    };
    let sdk = Sdk { root: home(dir).join("sdk"), ours: true };
    choose(&get(format!("{REPO}repository2-3.xml"))?, &get(format!("{IMAGES}sys-img2-3.xml"))?, &sdk)
}

fn choose(tools: &str, images: &str, have: &Sdk) -> Result<Plan> {
    let bad = "Danh sách gói của Google đã đổi định dạng";
    let (tools, images) = (roxmltree::Document::parse(tools).context(bad)?, roxmltree::Document::parse(images).context(bad)?);
    let (host, arch) = (if cfg!(target_os = "macos") { "macosx" } else if cfg!(windows) { "windows" } else { "linux" }, if cfg!(target_arch = "aarch64") { "aarch64" } else { "x64" });
    let text = |n: roxmltree::Node, tag: &str| n.descendants().find(|c| c.has_tag_name(tag)).and_then(|c| c.text()).map(|s| s.trim().to_string());
    let stable = |p: &roxmltree::Node| p.descendants().any(|c| c.has_tag_name("channelRef") && c.attribute("ref") == Some("channel-0"));
    let mut licenses: Vec<String> = vec![];
    let mut part = |doc: &roxmltree::Document, path: &str, name: String, base: &str, to: String| -> Result<Part> {
        let p = doc.descendants().find(|n| n.has_tag_name("remotePackage") && n.attribute("path") == Some(path) && stable(n)).context(bad)?;
        let a = p.descendants().filter(|n| n.has_tag_name("archive")).find(|a| text(*a, "host-os").is_none_or(|o| o == host) && text(*a, "host-arch").is_none_or(|o| o == arch)).with_context(|| format!("Google không có {name} cho máy này"))?;
        if let Some(id) = p.descendants().find(|c| c.has_tag_name("uses-license")).and_then(|c| c.attribute("ref"))
            && let Some(t) = doc.descendants().find(|n| n.has_tag_name("license") && n.attribute("id") == Some(id)).and_then(|n| n.text()).map(|t| t.trim().to_string())
            && !licenses.contains(&t) { licenses.push(t) }
        let (url, sha1) = (text(a, "url").context(bad)?, text(a, "checksum").context(bad)?);
        ensure!(url.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) && sha1.len() == 40, bad);
        Ok(Part { name, url: format!("{base}{url}"), size: text(a, "size").and_then(|s| s.parse().ok()).context(bad)?, sha1, to })
    };
    let api = images.descendants().filter(|n| n.has_tag_name("remotePackage") && stable(n)).filter_map(|n| n.attribute("path")?.strip_prefix("system-images;android-")?.strip_suffix(&format!(";google_apis;{ABI}"))?.parse::<u32>().ok()).max().context(bad)?;
    let mut parts = vec![];
    if !have.adb().is_file() { parts.push(part(&tools, "platform-tools", "Android Platform-Tools".into(), REPO, "platform-tools".into())?) }
    if !have.emulator().is_file() { parts.push(part(&tools, "emulator", "Android Emulator".into(), REPO, "emulator".into())?) }
    if have.images().is_empty() { parts.push(part(&images, &format!("system-images;android-{api};google_apis;{ABI}"), format!("Android {}", release(api)), IMAGES, format!("system-images/android-{api}/google_apis/{ABI}"))?) }
    Ok(Plan { api, parts, license: licenses.join("\n\n———\n\n") })
}

/// Tải và đặt các gói vào thư mục riêng của Esu. Mất mạng giữa chừng thì lần sau tải tiếp.
pub fn install(dir: &Path, plan: &Plan, p: &Progress) -> Result<()> {
    let (root, cache) = (home(dir).join("sdk"), home(dir).join("tai"));
    std::fs::create_dir_all(&cache)?;
    std::fs::create_dir_all(&root)?;
    if let Some(free) = free(&cache) { ensure!(free > plan.room(), "Ổ đĩa chỉ còn {} GB trống, cần khoảng {} GB", free >> 30, (plan.room() >> 30) + 1) }
    p.total.store(plan.size(), Relaxed);
    let mut before = 0;
    for part in &plan.parts {
        p.at(&part.name);
        let file = cache.join(part.url.rsplit('/').next().unwrap());
        // Mạng chập chờn là chuyện thường với gói 2 GB: thử lại vài lần từ chỗ đang dở.
        let mut left = 5;
        while let Err(e) = fetch(part, &file, before, p) {
            left -= 1;
            if left == 0 || p.stop.load(Relaxed) { return Err(e) }
            std::thread::sleep(Duration::from_secs(2));
        }
        before += part.size;
        let stage = cache.join("moi");
        if stage.exists() { std::fs::remove_dir_all(&stage)? }
        std::fs::create_dir(&stage)?;
        unzip(&file, &stage, p)?;
        // Mỗi gói của Google có đúng một thư mục ở gốc.
        let inner = std::fs::read_dir(&stage)?.flatten().map(|e| e.path()).find(|e| e.is_dir()).context("Gói tải về trống")?;
        let to = root.join(&part.to);
        if to.exists() { std::fs::remove_dir_all(&to)? }
        std::fs::create_dir_all(to.parent().unwrap())?;
        std::fs::rename(inner, to)?;
        std::fs::remove_file(&file)?;
        let _ = std::fs::remove_dir_all(stage);
    }
    let _ = std::fs::remove_dir_all(cache);
    Ok(())
}

fn fetch(part: &Part, file: &Path, before: u64, p: &Progress) -> Result<()> {
    let have = file.metadata().map_or(0, |m| m.len());
    if have < part.size {
        let mut q = agent(Duration::from_secs(6 * 3600)).get(&part.url);
        if have > 0 { q = q.header("Range", format!("bytes={have}-")) }
        let mut r = q.call().with_context(|| format!("Không tải được {}", part.name))?;
        // Máy chủ không cho tải tiếp thì làm lại từ đầu.
        let more = have > 0 && r.status() == 206;
        let mut out = std::fs::OpenOptions::new().create(true).write(true).append(more).truncate(!more).open(file)?;
        let mut got = if more { have } else { 0 };
        let mut from = r.body_mut().with_config().limit(part.size + 1 - got).reader();
        let mut buf = vec![0; 512 << 10];
        loop {
            p.check()?;
            let n = from.read(&mut buf).with_context(|| format!("Mất kết nối khi đang tải {}", part.name))?;
            if n == 0 { break }
            out.write_all(&buf[..n])?;
            got += n as u64;
            p.done.store(before + got, Relaxed);
        }
        out.sync_all()?;
        ensure!(got >= part.size, "Mất kết nối khi đang tải {}", part.name);
    }
    p.done.store(before + part.size, Relaxed);
    let (mut f, mut hash, mut buf) = (std::fs::File::open(file)?, sha1_smol::Sha1::new(), vec![0; 1 << 20]);
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 { break }
        hash.update(&buf[..n]);
    }
    if hash.digest().to_string() != part.sha1 {
        std::fs::remove_file(file)?;
        bail!("{} tải về bị hỏng, đã xoá", part.name);
    }
    Ok(())
}

fn unzip(file: &Path, to: &Path, p: &Progress) -> Result<()> {
    let mut z = zip::ZipArchive::new(std::fs::File::open(file)?).context("Gói tải về hỏng")?;
    for i in 0..z.len() {
        p.check()?;
        let mut e = z.by_index(i)?;
        let rel = e.enclosed_name().context("Gói có đường dẫn lạ")?;
        let at = to.join(&rel);
        if e.is_dir() { std::fs::create_dir_all(at)?; continue }
        std::fs::create_dir_all(at.parent().unwrap())?;
        if e.is_symlink() {
            let mut s = String::new();
            e.read_to_string(&mut s)?;
            ensure!(inside(&rel, Path::new(&s)), "Gói có liên kết ra ngoài: {}", rel.display());
            #[cfg(unix)]
            std::os::unix::fs::symlink(s, at)?;
            continue;
        }
        let mode = e.unix_mode();
        std::io::copy(&mut e, &mut std::fs::File::create(&at)?)?;
        if let Some(m) = mode { os::set_mode(&at, m & 0o755)? }
    }
    Ok(())
}

/// Liên kết `to` đặt tại `at` không trỏ ra ngoài thư mục đang giải nén.
fn inside(at: &Path, to: &Path) -> bool {
    let mut deep = at.components().count() as i32 - 1;
    to.components().all(|c| { match c { Component::Normal(_) => deep += 1, Component::ParentDir => deep -= 1, Component::CurDir => {} _ => deep = -1 } deep >= 0 })
}

/// Chỗ trống trên ổ đĩa, nếu hỏi được.
pub fn free(p: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
        // SAFETY: chuỗi kết thúc bằng 0, cấu trúc do hệ điều hành điền.
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        #[allow(clippy::unnecessary_cast)]
        (unsafe { libc::statvfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail as u64 * s.f_frsize as u64)
    }
    #[cfg(not(unix))]
    { let _ = p; None }
}

/// Bộ công cụ Android do Esu tải về, và dung lượng của nó.
pub fn own_sdk(dir: &Path) -> Option<(PathBuf, u64)> {
    let p = home(dir).join("sdk");
    p.is_dir().then(|| (p.clone(), folder(&p) + folder(&home(dir).join("tai"))))
}

/// Xoá bộ công cụ Android do Esu tải. Máy ảo tạo từ nó không bật được nữa, nên phải xoá chúng trước.
pub fn remove_sdk(dir: &Path) -> Result<()> {
    for d in ["sdk", "tai"] {
        let p = home(dir).join(d);
        if p.exists() { std::fs::remove_dir_all(p)? }
    }
    Ok(())
}

/// Phần trăm trong dòng tiến độ của `xcodebuild`, vd. `Downloading iOS 26.5 Simulator (23F77): 12.3% (1.0 GB of 8.5 GB)`.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn percent(s: &str) -> Option<f64> {
    let (head, _) = s.rsplit_once('%')?;
    let from = head.rfind(|c: char| !c.is_ascii_digit() && c != '.' && c != ',').map_or(0, |i| i + head[i..].chars().next().unwrap().len_utf8());
    head[from..].replace(',', ".").parse().ok().filter(|n| (0. ..=100.).contains(n))
}

/// Nhờ Xcode tải bản iOS mới nhất cho simulator, từ máy chủ của Apple.
#[cfg(target_os = "macos")]
pub fn runtime(p: &Progress) -> Result<()> {
    use std::process::Stdio;
    p.at("iOS Simulator");
    p.total.store(1000, Relaxed);
    let mut c = crate::ios::tool("xcodebuild")?;
    c.args(["-downloadPlatform", "iOS"]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut m = esu_core::process::Managed::spawn(&mut c)?;
    let (mut out, mut err) = (m.child.stdout.take().unwrap(), m.child.stderr.take().unwrap());
    let why = std::thread::spawn(move || { let mut s = vec![]; let _ = err.read_to_end(&mut s); String::from_utf8_lossy(&s).into_owned() });
    let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || { let mut b = [0; 4096]; while let Ok(n) = out.read(&mut b) { if n == 0 || tx.send(b[..n].to_vec()).is_err() { break } } });
    let mut tail = String::new();
    loop {
        if p.stop.load(Relaxed) { m.stop(Duration::from_secs(3)); bail!("Đã dừng tải") }
        match rx.recv_timeout(Duration::from_millis(300)) {
            Ok(b) => {
                tail += &String::from_utf8_lossy(&b);
                if let Some(n) = percent(&tail) { p.done.store((n * 10.) as u64, Relaxed) }
                let cut = tail.len().saturating_sub(400);
                tail = tail[tail.ceil_char_boundary(cut)..].into();
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => break,
        }
    }
    let ok = m.child.wait()?.success();
    let why = why.join().unwrap_or_default();
    ensure!(ok, "Xcode không tải được simulator: {}", if why.trim().is_empty() { tail.trim() } else { why.trim() });
    Ok(())
}

/// Một bản iOS đã tải về máy.
#[derive(Clone, Debug, PartialEq)]
pub struct Runtime {
    pub id: String,
    pub name: String,
    pub size: u64,
}

/// Các bản iOS Apple cho phép gỡ, kèm dung lượng.
#[cfg(target_os = "macos")]
pub fn runtimes() -> Vec<Runtime> {
    let v: serde_json::Value = crate::ios::simctl(&["runtime", "list", "-j"]).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    v.as_object().into_iter().flatten().filter(|(_, r)| r["deletable"] == true && r["platformIdentifier"].as_str().is_some_and(|s| s.contains("iphonesimulator"))).map(|(id, r)| {
        Runtime { id: id.clone(), name: format!("iOS {}", r["version"].as_str().unwrap_or("")), size: r["sizeBytes"].as_u64().unwrap_or(0) }
    }).collect()
}

#[cfg(target_os = "macos")]
pub fn remove_runtime(id: &str) -> Result<()> {
    ensure!(id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'), "Mã không đúng");
    crate::ios::simctl(&["runtime", "delete", id]).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_newest_stable() {
        let pack = |path: &str, ch: u32, file: &str, host: &str| format!(r#"<remotePackage path="{path}"><uses-license ref="l"/><channelRef ref="channel-{ch}"/><archives><archive><complete><size>7</size><checksum type="sha1">{}</checksum><url>{file}</url></complete>{host}</archive></archives></remotePackage>"#, "a".repeat(40));
        let host = format!("<host-os>{}</host-os>", if cfg!(target_os = "macos") { "macosx" } else if cfg!(windows) { "windows" } else { "linux" });
        let tools = format!("<r><license id=\"l\"> Điều khoản </license>{}{}{}</r>", pack("platform-tools", 2, "beta.zip", &host), pack("platform-tools", 0, "pt.zip", &host), pack("emulator", 0, "emu.zip", &host));
        let img = |v: &str, ch| pack(&format!("system-images;android-{v};google_apis;{ABI}"), ch, &format!("{v}.zip"), "");
        let images = format!("<r><license id=\"l\">Điều khoản</license>{}{}{}{}</r>", img("35", 0), img("36", 0), img("36.1", 0), img("99", 3));
        let p = choose(&tools, &images, &Sdk { root: "/khong/co".into(), ours: true }).unwrap();
        assert_eq!((p.api, p.size(), p.license.as_str()), (36, 21, "Điều khoản"));
        assert_eq!(p.parts.iter().map(|p| p.url.rsplit('/').next().unwrap()).collect::<Vec<_>>(), ["pt.zip", "emu.zip", "36.zip"]);
        assert!(choose("<r/>", "<r/>", &Sdk { root: "/khong/co".into(), ours: true }).is_err());
    }

    #[test]
    fn reads_progress_and_refuses_escapes() {
        assert_eq!([percent("Downloading iOS 26.5 Simulator (23F77): 12.3% (1.0 GB of 8.5 GB)"), percent("a 1%\ra 45,5% (x"), percent("Finding content...")], [Some(12.3), Some(45.5), None]);
        let ok = |a: &str, b: &str| inside(Path::new(a), Path::new(b));
        assert!(ok("e/lib/a.so", "../b.so") && ok("e/a", "b"));
        assert!(!ok("e/a", "../../b") && !ok("e/a", "/etc/passwd"));
    }
}
