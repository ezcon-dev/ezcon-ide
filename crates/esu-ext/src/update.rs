//! Tự cập nhật IDE từ trang phát hành trên GitHub.
//! Chỉ cài file kiểm được nguồn gốc: macOS so nhóm ký của Apple với bản đang chạy, Windows và Linux kiểm
//! chữ ký Ed25519 trên SHA256SUMS bằng khoá nằm sẵn trong app. Không kiểm được thì chỉ báo và mở trang tải về.
use crate::manifest::version;
use crate::sign;
use anyhow::{Context, Result, bail, ensure};
use esu_core::os;
use sha2::Digest;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;

const RELEASES: &str = "https://github.com/ezcon-dev/ezcon-ide/releases";
const MAX: u64 = 600 << 20;
/// Nằm cạnh bản đang cài: đổi tên chỉ tức thì khi cùng một ổ đĩa.
const STAGE: &str = ".esu-update";

/// Khoá công khai do scripts/update-key.sh ghi; khoá riêng chỉ nằm trên máy phát hành. Trống là chưa có khoá.
fn public_key() -> &'static str {
    option_env!("ESU_UPDATE_KEY").unwrap_or(include_str!("../../../assets/update.pub")).trim()
}

/// Nơi hỏi bản mới. Biến môi trường để thử với máy chủ trên chính máy này.
fn base() -> String {
    std::env::var("ESU_UPDATE_URL").ok().and_then(|u| crate::registry::normalise(&u).ok()).unwrap_or_else(|| RELEASES.into())
}

/// Bản này có cách tự thay mình không.
#[derive(Clone, Debug, PartialEq)]
pub enum Way {
    /// Gói app của macOS: thư mục chứa nó, tên gói, nhóm ký.
    Mac { dir: PathBuf, name: String, team: String },
    /// Bản giải nén trên Linux.
    Folder { dir: PathBuf },
    /// Cài bằng .deb: hệ điều hành hỏi mật khẩu quản trị.
    Deb,
    /// Cài bằng bộ cài Windows.
    Setup,
    /// Không tự thay được: mở trang tải về.
    Page,
}

#[derive(Clone, Debug, PartialEq)]
pub struct New {
    pub version: String,
    pub way: Way,
    file: String,
    sha256: String,
}

/// Bản mới đã tải, đã kiểm, chỉ còn đổi chỗ.
#[derive(Debug)]
pub struct Ready {
    way: Way,
    /// File tải về, hoặc thư mục chứa những thứ sẽ đặt vào chỗ cũ.
    from: PathBuf,
}

pub fn page(version: &str) -> String {
    format!("{}/tag/v{version}", base())
}

fn suffix(way: &Way) -> &'static str {
    let arm = cfg!(target_arch = "aarch64");
    if cfg!(target_os = "macos") {
        "-macos.dmg"
    } else if cfg!(windows) {
        "-windows-x64-setup.exe"
    } else {
        match (way, arm) {
            (Way::Deb, true) => "-linux-arm64.deb",
            (Way::Deb, false) => "-linux-x64.deb",
            (_, true) => "-linux-arm64.tar.xz",
            (_, false) => "-linux-x64.tar.xz",
        }
    }
}

/// Nhóm ký của gói app; bản ký tạm thì không có.
fn team(app: &Path) -> Option<String> {
    let out = os::command("/usr/bin/codesign").arg("-dv").arg(app).output().ok()?;
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    let team = text.lines().find_map(|l| l.strip_prefix("TeamIdentifier="))?;
    (team.len() == 10 && team.bytes().all(|b| b.is_ascii_alphanumeric())).then(|| team.into())
}

fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!("{STAGE}-{}", std::process::id()));
    std::fs::create_dir(&probe).and_then(|_| std::fs::remove_dir(&probe)).is_ok()
}

fn way() -> Way {
    let Some(exe) = std::env::current_exe().ok().and_then(|e| os::canonical(&e).ok()) else { return Way::Page };
    way_of(&exe).unwrap_or(Way::Page)
}

fn way_of(exe: &Path) -> Option<Way> {
    let dir = exe.parent()?;
    if cfg!(target_os = "macos") {
        let app = dir.parent()?.parent()?;
        let name = app.file_name()?.to_str()?.to_string();
        // Mở thẳng từ DMG hoặc bị macOS chạy từ chỗ tạm: không có chỗ để thay.
        let home = app.parent()?.to_path_buf();
        if !name.ends_with(".app") || home.starts_with("/Volumes") || home.to_string_lossy().contains("/AppTranslocation/") || !writable(&home) { return None }
        return Some(Way::Mac { dir: home, name, team: team(app)? });
    }
    if public_key().is_empty() || !dir.join("resources").is_dir() { return None }
    if cfg!(windows) { return dir.join("unins000.exe").is_file().then_some(Way::Setup) }
    if writable(dir) { return Some(Way::Folder { dir: dir.into() }) }
    let which = esu_core::rpc::which;
    (dir == Path::new("/opt/esu-ide") && which("pkexec").is_some() && which("apt-get").is_some()).then_some(Way::Deb)
}

fn agent(url: &str, time: Duration) -> ureq::Agent {
    let c = ureq::Agent::config_builder().https_only(!crate::registry::local(url)).timeout_connect(Some(Duration::from_secs(20))).timeout_global(Some(time)).user_agent("esu-ide").build();
    ureq::Agent::new_with_config(c)
}

/// `None` khi trang phát hành chưa có file này.
fn small(url: &str) -> Result<Option<Vec<u8>>> {
    match agent(url, Duration::from_secs(40)).get(url).call() {
        Ok(mut r) => Ok(Some(r.body_mut().with_config().limit(64 << 10).read_to_vec()?)),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(e) => Err(e).context("Không hỏi được bản mới của Esu IDE"),
    }
}

/// Bản mới nhất cho máy này trong SHA256SUMS: (phiên bản, tên file, checksum).
fn pick(sums: &str, suffix: &str) -> Option<(String, String, String)> {
    sums.lines().filter_map(|l| {
        let (sha, file) = l.split_once(char::is_whitespace)?;
        let file = file.trim_start_matches([' ', '*']);
        let v = file.strip_prefix("Esu-IDE-")?.strip_suffix(suffix)?;
        (sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()) && version(v).is_some()).then(|| (v.to_string(), file.to_string(), sha.to_lowercase()))
    }).max_by_key(|x| version(&x.0))
}

/// Có bản mới hơn `have` không. Chưa phát hành bản nào thì coi như không có.
pub fn check(have: &str) -> Result<Option<New>> {
    check_at(&base(), have, way(), public_key())
}

fn check_at(base: &str, have: &str, way: Way, key: &str) -> Result<Option<New>> {
    let Some(sums) = small(&format!("{base}/latest/download/SHA256SUMS"))? else { return Ok(None) };
    let text = String::from_utf8_lossy(&sums).into_owned();
    let Some((v, file, sha256)) = pick(&text, suffix(&way)) else { return Ok(None) };
    if version(&v) <= version(have) { return Ok(None) }
    if !matches!(way, Way::Mac { .. } | Way::Page) {
        let sig = small(&format!("{base}/latest/download/SHA256SUMS.sig"))?.context("Bản mới chưa được ký, đã bỏ qua")?;
        sign::verify(key, sign::UPDATE, &[&sign::sha256(&sums)], &String::from_utf8_lossy(&sig))?;
    }
    Ok(Some(New { version: v, way, file, sha256 }))
}

fn download(url: &str, to: &Path, sha: &str, done: &AtomicU32) -> Result<()> {
    let mut r = agent(url, Duration::from_secs(3600)).get(url).call().with_context(|| format!("Không tải được {url}"))?;
    let all = r.body().content_length().unwrap_or(0);
    ensure!(all <= MAX, "Bản tải về lớn bất thường, đã dừng");
    let (mut from, mut out) = (r.body_mut().with_config().limit(MAX).reader(), std::fs::File::create(to)?);
    let (mut hash, mut buf, mut got) = (sha2::Sha256::new(), vec![0; 256 << 10], 0u64);
    loop {
        let n = from.read(&mut buf).context("Mất kết nối khi đang tải bản mới")?;
        if n == 0 { break }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n])?;
        got += n as u64;
        done.store((got * 100).checked_div(all).unwrap_or(0).min(100) as u32, Relaxed);
    }
    out.sync_all()?;
    ensure!(hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>() == sha, "Checksum không khớp, đã bỏ gói vừa tải");
    Ok(())
}

fn run(c: &mut std::process::Command, what: &str) -> Result<String> {
    let out = c.stdin(Stdio::null()).output().with_context(|| what.to_string())?;
    ensure!(out.status.success(), "{what}: {}", String::from_utf8_lossy(&out.stderr).trim());
    Ok(String::from_utf8_lossy(&out.stdout).trim().into())
}

fn empty(dir: &Path) -> Result<()> {
    if dir.exists() { std::fs::remove_dir_all(dir)? }
    Ok(std::fs::create_dir_all(dir)?)
}

/// Tải, kiểm nguồn gốc rồi chạy thử. Chưa đụng tới bản đang cài. `done` là phần trăm đã tải.
pub fn fetch(new: &New, cache: &Path, done: &AtomicU32) -> Result<Ready> {
    fetch_at(&base(), new, cache, done)
}

fn fetch_at(base: &str, new: &New, cache: &Path, done: &AtomicU32) -> Result<Ready> {
    ensure!(new.way != Way::Page, "Bản này không tự cập nhật được");
    empty(cache)?;
    let file = cache.join(&new.file);
    download(&format!("{base}/download/v{}/{}", new.version, new.file), &file, &new.sha256, done)?;
    let from = match &new.way {
        Way::Mac { dir, name, team } => {
            let stage = dir.join(STAGE).join("new");
            empty(&stage)?;
            let rule = format!("=anchor apple generic and identifier \"ide.esu.app\" and certificate leaf[subject.OU] = \"{team}\"");
            unpack_dmg(&file, &cache.join("dmg"), &stage.join(name), &rule, &new.version)?;
            stage
        }
        Way::Folder { dir } => {
            let stage = dir.join(STAGE).join("new");
            empty(&stage)?;
            run(os::command("tar").arg("-xJf").arg(&file).args(["--strip-components=1", "--no-same-owner", "-C"]).arg(&stage), "Không giải nén được bản mới")?;
            starts(&stage.join("esu"), &new.version)?;
            stage
        }
        Way::Deb | Way::Setup => return Ok(Ready { way: new.way.clone(), from: file }),
        Way::Page => bail!("Bản này không tự cập nhật được"),
    };
    let _ = std::fs::remove_file(file);
    Ok(Ready { way: new.way.clone(), from })
}

/// Chạy thử `--version`: bản không chạy được trên máy này thì không thay.
fn starts(exe: &Path, v: &str) -> Result<()> {
    let got = run(os::command(exe).arg("--version"), "Bản mới không chạy được trên máy này")?;
    ensure!(got.split_whitespace().nth(2) == Some(v), "Bản tải về tự nhận là {got}, không phải {v}");
    Ok(())
}

fn unpack_dmg(dmg: &Path, mount: &Path, to: &Path, rule: &str, v: &str) -> Result<()> {
    std::fs::create_dir_all(mount)?;
    run(os::command("/usr/bin/hdiutil").args(["attach", "-quiet", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"]).arg(mount).arg(dmg), "Không mở được bản tải về")?;
    let copied = run(os::command("/usr/bin/ditto").arg(mount.join("Esu IDE.app")).arg(to), "Không chép được bản mới");
    let _ = run(os::command("/usr/bin/hdiutil").args(["detach", "-quiet", "-force"]).arg(mount), "");
    copied?;
    // Kiểm bản đã chép, là đúng bản sẽ chạy.
    run(os::command("/usr/bin/codesign").args(["--verify", "--deep", "--strict", "-R", rule]).arg(to), "Bản tải về không phải do cùng người phát hành ký")?;
    starts(&to.join("Contents/MacOS/esu"), v)
}

/// Đặt bản mới vào chỗ bản đang cài, rồi hẹn mở lại ngay khi app này thoát. Gọi xong phải thoát app.
/// Lỗi thì bản cũ còn nguyên.
pub fn apply(r: Ready) -> Result<()> {
    match &r.way {
        Way::Mac { dir, name, .. } => {
            swap(&r.from, dir)?;
            // Chính app này đổi chỗ, không phải chương trình phụ: macOS chỉ cho app cùng nhóm ký sửa nhau.
            reopen(os::command("/usr/bin/open").arg("-n").arg(dir.join(name)))
        }
        Way::Folder { dir } => {
            swap(&r.from, dir)?;
            reopen(&mut os::command(dir.join("esu")))
        }
        Way::Deb => {
            run(os::command("pkexec").args(["apt-get", "install", "-y"]).arg(&r.from), "Chưa cài được gói .deb")?;
            reopen(&mut os::command("/opt/esu-ide/esu"))
        }
        // Bộ cài tự đợi app này thoát rồi mở lại: xem scripts/windows.iss.
        Way::Setup => os::command(&r.from).args(["/SILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/FORCECLOSEAPPLICATIONS", "/RELAUNCH=1"]).arg(format!("/WAITPID={}", std::process::id()))
            .spawn().map(drop).context("Không chạy được bộ cài"),
        Way::Page => bail!("Bản này không tự cập nhật được"),
    }
}

/// Chuyển từng mục trong `new` vào `dir`, mục trùng tên dời sang chỗ chờ xoá. Thứ khác trong `dir` không bị đụng.
fn swap(new: &Path, dir: &Path) -> Result<()> {
    let old = dir.join(STAGE).join("old");
    empty(&old)?;
    let names: Vec<_> = std::fs::read_dir(new)?.map(|e| e.map(|e| e.file_name())).collect::<Result<_, _>>()?;
    ensure!(!names.is_empty(), "Gói cập nhật trống");
    let mut moved: Vec<(PathBuf, PathBuf)> = vec![];
    let mut go = |from: PathBuf, to: PathBuf| -> std::io::Result<()> { std::fs::rename(&from, &to)?; moved.push((from, to)); Ok(()) };
    let all = names.iter().try_for_each(|n| {
        if dir.join(n).symlink_metadata().is_ok() { go(dir.join(n), old.join(n))? }
        go(new.join(n), dir.join(n))
    });
    if let Err(e) = all {
        for (from, to) in moved.iter().rev() { let _ = std::fs::rename(to, from); }
        return Err(e).context("Không thay được bản đang cài, bản cũ vẫn còn nguyên");
    }
    Ok(())
}

/// Đợi tiến trình này thoát hẳn rồi mới chạy `c`.
fn reopen(c: &mut std::process::Command) -> Result<()> {
    let mut sh = os::command("/bin/sh");
    sh.args(["-c", "while kill -0 \"$1\" 2>/dev/null; do sleep 0.1; done; shift; exec \"$@\"", "sh"]).arg(std::process::id().to_string()).arg(c.get_program()).args(c.get_args());
    // Nhóm riêng: không bị dừng theo khi app hay terminal đã mở nó đóng lại.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut sh, 0);
    sh.current_dir("/").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(drop).context("Không hẹn được việc mở lại Esu IDE")
}

/// Ký SHA256SUMS lúc phát hành. Từ chối khoá không ứng với khoá nằm trong app: chữ ký đó máy nào cũng sẽ bỏ.
pub fn sign_sums(sums: &[u8], key: &str) -> Result<String> {
    sign_for(sums, key, public_key())
}

fn sign_for(sums: &[u8], key: &str, public: &str) -> Result<String> {
    ensure!(sign::public(key)? == public, "Khoá này không ứng với assets/update.pub");
    sign::sign(key, sign::UPDATE, &[&sign::sha256(sums)])
}

/// Dọn bản cũ còn lại sau lần cập nhật trước. Gọi ở luồng nền lúc mở app.
pub fn clean(cache: &Path) {
    let _ = std::fs::remove_dir_all(cache);
    let dir = std::env::current_exe().ok().and_then(|e| os::canonical(&e).ok()).and_then(|e| {
        let dir = e.parent()?;
        Some(if cfg!(target_os = "macos") { dir.ancestors().find(|d| d.extension().is_some_and(|x| x == "app"))?.parent()? } else { dir }.join(STAGE))
    });
    if let Some(d) = dir.filter(|d| d.is_dir()) { let _ = std::fs::remove_dir_all(d); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn picks_the_newest_file_for_this_machine() {
        let s = format!("{A}  Esu-IDE-0.9.0-macos.dmg\n{A} *Esu-IDE-0.10.0-macos.dmg\n{A}  Esu-IDE-0.11.0-linux-x64.deb\nxx  Esu-IDE-9.0.0-macos.dmg\n{A}  Esu-IDE-../../9-macos.dmg\n");
        assert_eq!(pick(&s, "-macos.dmg").unwrap().1, "Esu-IDE-0.10.0-macos.dmg");
        assert_eq!(pick(&s, "-linux-x64.deb").unwrap().0, "0.11.0");
        assert_eq!(pick(&s, "-linux-arm64.deb"), None);
    }

    #[test]
    fn only_newer_and_signed_releases() {
        let (key, other) = (sign::new_key().unwrap(), sign::new_key().unwrap());
        let way = Way::Folder { dir: "/x".into() };
        let sums = format!("{A}  Esu-IDE-0.3.0{}\n", suffix(&way)).into_bytes();
        let sig = |k: &str| sign_for(&sums, k, &sign::public(k).unwrap()).unwrap().into_bytes();
        assert!(sign_for(&sums, &other, &sign::public(&key).unwrap()).is_err());
        let at = |s: Option<Vec<u8>>| {
            let mut f = HashMap::from([("/latest/download/SHA256SUMS".to_string(), sums.clone())]);
            f.extend(s.map(|s| ("/latest/download/SHA256SUMS.sig".to_string(), s)));
            crate::serve(f)
        };
        let public = sign::public(&key).unwrap();
        let good = at(Some(sig(&key)));
        assert_eq!(check_at(&good, "0.2.0", way.clone(), &public).unwrap().unwrap().version, "0.3.0");
        assert_eq!(check_at(&good, "0.3.0", way.clone(), &public).unwrap(), None);
        assert_eq!(check_at(&crate::serve(HashMap::new()), "0.2.0", way.clone(), &public).unwrap(), None);
        for bad in [at(Some(sig(&other))), at(None)] {
            assert!(check_at(&bad, "0.2.0", way.clone(), &public).is_err());
            // Không tự cài thì vẫn báo có bản mới.
            assert!(check_at(&bad, "0.2.0", Way::Page, &public).unwrap().is_some());
        }
    }

    #[test]
    fn swap_keeps_other_files_and_rolls_back() {
        let d = crate::test_dir("swap");
        let new = d.join(STAGE).join("new");
        let put = |v: &str| { empty(&new.join("resources")).unwrap(); std::fs::write(new.join("esu"), v).unwrap(); std::fs::write(new.join("resources/a"), v).unwrap() };
        std::fs::create_dir(d.join("resources")).unwrap();
        for (f, v) in [("esu", "cũ"), ("resources/a", "cũ"), ("resources/b", "cũ"), ("ghi chú.txt", "của tôi")] { std::fs::write(d.join(f), v).unwrap() }
        let read = |f: &str| std::fs::read_to_string(d.join(f)).unwrap();
        put("mới");
        swap(&new, &d).unwrap();
        assert_eq!((read("esu"), read("resources/a"), read("ghi chú.txt")), ("mới".into(), "mới".into(), "của tôi".into()));
        assert!(!d.join("resources/b").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            put("hỏng");
            // Không lấy ra khỏi `new` được: mọi thứ phải về như trước.
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o555)).unwrap();
            let r = swap(&new, &d);
            std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).unwrap();
            if r.is_err() { assert_eq!((read("esu"), read("resources/a")), ("mới".into(), "mới".into())) }
        }
    }

    /// Cả đường đi của bản giải nén: tải, kiểm, bung, chạy thử, đổi chỗ.
    #[test]
    #[cfg(unix)]
    fn folder_update_end_to_end() {
        let d = crate::test_dir("update");
        let (src, app) = (d.join("Esu-IDE-0.3.0"), d.join("app"));
        for p in [&src, &app] { std::fs::create_dir_all(p.join("resources")).unwrap() }
        let script = |p: &Path, v: &str| { std::fs::write(p.join("esu"), format!("#!/bin/sh\necho 'Esu IDE {v} (abc, 2026-01-01)'\n")).unwrap(); os::set_mode(&p.join("esu"), 0o755).unwrap() };
        script(&src, "0.3.0");
        script(&app, "0.2.0");
        let tar = d.join("a.tar.xz");
        assert!(os::command("tar").arg("-C").arg(&d).arg("-cJf").arg(&tar).arg("Esu-IDE-0.3.0").status().unwrap().success());
        let bytes = std::fs::read(tar).unwrap();
        let url = crate::serve(HashMap::from([("/download/v0.3.0/f".to_string(), bytes.clone()), ("/download/v0.4.0/f".to_string(), bytes.clone())]));
        let new = |v: &str, sha: String| New { version: v.into(), way: Way::Folder { dir: app.clone() }, file: "f".into(), sha256: sha };
        let (cache, done) = (d.join("cache"), AtomicU32::new(0));
        assert!(fetch_at(&url, &new("0.3.0", A.into()), &cache, &done).unwrap_err().to_string().contains("Checksum"));
        assert!(fetch_at(&url, &new("0.4.0", sign::sha256(&bytes)), &cache, &done).unwrap_err().to_string().contains("tự nhận là"));
        let r = fetch_at(&url, &new("0.3.0", sign::sha256(&bytes)), &cache, &done).unwrap();
        assert_eq!(done.load(Relaxed), 100);
        starts(&app.join("esu"), "0.2.0").unwrap();
        swap(&r.from, &app).unwrap();
        starts(&app.join("esu"), "0.3.0").unwrap();
    }

    /// Đường đi của macOS với một gói ký tạm: đúng luật thì nhận, sai người ký hoặc bị sửa thì bỏ.
    #[test]
    #[cfg(target_os = "macos")]
    fn dmg_must_match_the_signer() {
        let d = crate::test_dir("dmg");
        let app = d.join("src/Esu IDE.app/Contents");
        std::fs::create_dir_all(app.join("MacOS")).unwrap();
        std::fs::write(app.join("Info.plist"), "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>ide.esu.app</string><key>CFBundleExecutable</key><string>esu</string></dict></plist>").unwrap();
        std::fs::write(app.join("MacOS/esu"), "#!/bin/sh\necho 'Esu IDE 0.3.0 (a)'\n").unwrap();
        os::set_mode(&app.join("MacOS/esu"), 0o755).unwrap();
        run(os::command("codesign").args(["--force", "--sign", "-"]).arg(d.join("src/Esu IDE.app")), "ký").unwrap();
        let dmg = d.join("a.dmg");
        run(os::command("hdiutil").args(["create", "-quiet", "-fs", "HFS+", "-srcfolder"]).arg(d.join("src")).arg(&dmg), "tạo dmg").unwrap();
        let go = |rule: &str, v: &str, n: &str| unpack_dmg(&dmg, &d.join("mnt"), &d.join(n), rule, v);
        go("=identifier \"ide.esu.app\"", "0.3.0", "a.app").unwrap();
        assert!(go("=identifier \"ide.esu.app\"", "0.4.0", "b.app").is_err());
        assert!(go("=anchor apple generic and certificate leaf[subject.OU] = \"ABCDE12345\"", "0.3.0", "c.app").unwrap_err().to_string().contains("người phát hành"));
        assert_eq!(team(&d.join("a.app")), None);
    }
}
