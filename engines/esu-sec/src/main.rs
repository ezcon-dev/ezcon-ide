use anyhow::{Context, Result, bail};
use esu_sec::{PROTOCOL, db, osv::Level, scan};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const HELP: &str = "esu-sec: xác định CVE từ lockfile, khớp ngoại tuyến

  esu-sec update [NGUỒN…]          Tải hoặc cập nhật dữ liệu (OSV theo hệ sinh thái, KEV, EPSS, CVEList)
  esu-sec scan THƯ_MỤC [--json]    Quét một dự án
  esu-sec version                  Phiên bản engine và giao thức (JSON)

Biến CLOUDFLARE_API_TOKEN (quyền Radar Read) thêm nguồn tuỳ chọn ZeroWire.
Biến ESU_SEC_DB đổi vị trí cơ sở dữ liệu.
Mã thoát của scan: 0 không có lỗ hổng, 1 có lỗ hổng, 2 engine lỗi.";

/// Phải giống `os::data_dir` của IDE.
fn data_dir() -> Option<PathBuf> {
    let var = |n: &str| std::env::var_os(n).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = std::env::home_dir()?;
    Some(if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Esu IDE")
    } else if cfg!(windows) {
        var("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local")).join("Esu IDE")
    } else {
        var("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share")).join("esu-ide")
    })
}

fn db_path() -> Result<PathBuf> {
    if let Some(p) = std::env::var_os("ESU_SEC_DB") {
        return Ok(p.into());
    }
    Ok(data_dir().context("Không tìm thấy thư mục người dùng")?.join("security/osv.db"))
}

/// Chạy ngoài dự án: go.mod của dự án lạ không được quyền kéo toolchain khác về.
fn local_go() -> Option<String> {
    let out = std::process::Command::new("go")
        .args(["env", "GOVERSION"])
        .env("GOTOOLCHAIN", "local")
        .current_dir("/")
        .output()
        .ok()?;
    let s = String::from_utf8(out.stdout).ok()?;
    Some(s.trim().strip_prefix("go")?.split_whitespace().next()?.into())
}

fn run() -> Result<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args[..] {
        ["version"] => println!("{}", serde_json::json!({"engine": env!("CARGO_PKG_VERSION"), "protocol": PROTOCOL})),
        ["update", ref ecos @ ..] => {
            let token = std::env::var("CLOUDFLARE_API_TOKEN").ok().filter(|t| !t.trim().is_empty());
            let all: Vec<&str> = db::ECOSYSTEMS.into_iter().chain(db::INTEL).chain(token.is_some().then_some(db::ZEROWIRE)).collect();
            let ecos = if ecos.is_empty() { &all[..] } else { ecos };
            if let Some(e) = ecos.iter().find(|e| !all.contains(e)) {
                bail!("Chưa hỗ trợ {e}. Có: {}", all.join(", "));
            }
            let mut d = db::Db::open(&db_path()?)?;
            let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() as i64;
            let mut failed = false;
            for e in ecos {
                let done = if let (&db::ZEROWIRE, Some(t)) = (e, &token) { d.update_briefings(t.trim(), now) } else if db::INTEL.contains(e) { d.update_intel(e, now) } else { d.update(e, now) };
                match done {
                    Ok(u) => println!("{}", serde_json::to_string(&u)?),
                    Err(err) => {
                        failed = true;
                        eprintln!("{e}: {err:#}");
                    }
                }
            }
            return Ok(if failed { 2 } else { 0 });
        }
        ["scan", dir] | ["scan", dir, "--json"] | ["scan", "--json", dir] => {
            let root = std::fs::canonicalize(dir).with_context(|| format!("Không mở được {dir}"))?;
            let r = scan::scan(&root, &db::Db::open_read(&db_path()?)?, local_go().as_deref())?;
            if args.contains(&"--json") {
                println!("{}", serde_json::to_string(&r)?);
            } else {
                for f in &r.findings {
                    let fix = f.fixed.as_deref().unwrap_or("chưa có bản vá");
                    let dev = if f.dev { " (dev)" } else { "" };
                    let hot = if f.exploited.is_some() { "  ĐANG BỊ KHAI THÁC" } else { "" };
                    let epss = f.epss.map(|e| format!("  EPSS {:.1}%", e * 100.0)).unwrap_or_default();
                    println!("{:<8} {:<20} {} {} → {fix}{dev}{hot}{epss}  [{} file]", format!("{:?}", f.level), f.id, f.package, f.version, f.files.len());
                }
                let n = |l| r.findings.iter().filter(|f| f.level == l).count();
                println!(
                    "\n{} file, {} gói: {} nghiêm trọng, {} cao, {} trung bình, {} thấp, {} chưa rõ",
                    r.files, r.packages, n(Level::Critical), n(Level::High), n(Level::Medium), n(Level::Low), n(Level::Unknown)
                );
                if !r.early.is_empty() {
                    println!("\nCảnh báo sớm (CVE List, OSV chưa có bản ghi):");
                }
                for e in &r.early {
                    let sure = if e.version_confirmed { "phiên bản dính" } else { "chưa rõ phiên bản" };
                    println!("{:<8} {:<20} {} {}  [{sure}, khớp theo {:?}]  {}", format!("{:?}", e.level), e.id, e.package, e.version, e.via, e.title);
                }
                for g in &r.gaps {
                    println!("Chưa kiểm tra được: {}: {}", g.file.display(), g.reason);
                }
            }
            return Ok(i32::from(!r.findings.is_empty()));
        }
        _ => println!("{HELP}"),
    }
    Ok(0)
}

fn main() {
    std::process::exit(run().unwrap_or_else(|e| {
        eprintln!("{e:#}");
        2
    }));
}
