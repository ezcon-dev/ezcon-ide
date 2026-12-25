//! Phần dòng lệnh: MCP server cho Claude, và công cụ cho người viết extension.
use anyhow::{Context, Result, bail};
use esu_core::store::Store;
use esu_ext::{engine, package, sign};
use serde_json::json;
use std::path::{Path, PathBuf};

const HELP: &str = "esu [thư mục…]                   mở IDE với các dự án này
esu --version                    số phiên bản
esu mcp [--project <thư mục>]    MCP server cho Claude Desktop và Claude Code
esu ext check <thư mục|gói>      kiểm extension.json và các quyền
esu ext pack <thư mục>           tạo gói .esuext cạnh thư mục
esu key new <file>               tạo khoá ký, in khoá công khai cho registry.json
esu key public <file>            in khoá công khai của một khoá đã có
esu sign ext <gói> --key <file>  in mục phát hành cho /v1/extensions/<id>
esu sign engine <esu-sec> --key <file>  in nội dung /v1/engine/esu-sec/<máy>.json
esu sign update <SHA256SUMS> --key <file>  ký checksum của bản phát hành IDE (scripts/release.sh gọi)";

fn key(args: &[String]) -> Result<String> {
    let i = args.iter().position(|a| a == "--key").context("Thiếu --key <file>")?;
    let f = args.get(i + 1).context("Thiếu đường dẫn sau --key")?;
    Ok(std::fs::read_to_string(f).with_context(|| format!("Không đọc được {f}"))?.trim().into())
}

fn run(a: &[String]) -> Result<()> {
    let at = |i: usize| a.get(i).map(String::as_str);
    match (at(0), at(1), at(2)) {
        (Some("--version" | "-V"), ..) => { println!("Esu IDE {}", crate::menus::version()); Ok(()) }
        (Some("mcp"), flag, dir) => {
            let only = match (flag, dir) {
                (Some("--project"), Some(d)) => Some(PathBuf::from(d)),
                (None, _) => None,
                _ => bail!("{HELP}"),
            };
            let dir = std::env::var_os("ESU_STATE_DIR").map(PathBuf::from).unwrap_or_else(|| Store::default_dir(&esu_core::os::home()));
            let mut extra: Vec<Box<dyn esu_core::mcp::Extra>> = vec![Box::new(esu_sim::tools::Tools::default())];
            if crate::web::HERE && !a.iter().any(|a| a == "--no-browser") { extra.push(Box::new(esu_core::browser::tools::Tools::new(a.iter().position(|a| a == "--session").and_then(|i| a.get(i + 1)).cloned()))) }
            esu_core::mcp::Server { store: Store::open(dir)?, only, extra }.serve()
        }
        (Some("ext"), Some(op @ ("check" | "pack")), Some(p)) => {
            let p = Path::new(p);
            let (m, bytes) = if p.is_dir() { package::pack(p)? } else { let b = std::fs::read(p)?; (package::inspect(&b)?, b) };
            println!("{} {} ({} KB)", m.id, m.version, bytes.len().div_ceil(1024));
            let needs = m.needs().describe();
            println!("{}", if needs.is_empty() { "Không cần quyền nào".into() } else { format!("Quyền:\n- {}", needs.join("\n- ")) });
            if op == "pack" {
                let out = PathBuf::from(format!("{}-{}.esuext", m.id, m.version));
                std::fs::write(&out, bytes)?;
                println!("Đã tạo {}", out.display());
            }
            Ok(())
        }
        (Some("key"), Some("new"), Some(f)) => {
            use std::io::Write;
            let k = sign::new_key()?;
            // Không ghi đè: mất khoá cũ là mọi máy đã thêm marketplace phải thêm lại.
            let mut out = esu_core::os::private_file(Path::new(f)).with_context(|| format!("Không tạo được {f} (file đã có?)"))?;
            writeln!(out, "{k}")?;
            println!("Khoá công khai: {}\nVân tay: {}", sign::public(&k)?, sign::fingerprint(&sign::public(&k)?));
            Ok(())
        }
        (Some("key"), Some("public"), Some(f)) => {
            println!("{}", sign::public(&std::fs::read_to_string(f).with_context(|| format!("Không đọc được {f}"))?)?);
            Ok(())
        }
        (Some("sign"), Some("ext"), Some(f)) => {
            let b = std::fs::read(f)?;
            let (m, sha) = (package::inspect(&b)?, sign::sha256(&b));
            let sig = sign::sign(&key(a)?, sign::EXTENSION, &[&m.id, &m.version, &sha])?;
            let name = Path::new(f).file_name().unwrap_or_default().to_string_lossy().into_owned();
            println!("{:#}", json!({"version": m.version, "api": m.api, "url": format!("/files/{name}"), "size": b.len(), "sha256": sha, "sig": sig, "yanked": false}));
            Ok(())
        }
        (Some("sign"), Some("update"), Some(f)) => {
            let sig = esu_ext::update::sign_sums(&std::fs::read(f)?, &key(a)?)?;
            std::fs::write(format!("{f}.sig"), sig)?;
            println!("Đã ký {f}");
            Ok(())
        }
        (Some("sign"), Some("engine"), Some(f)) => {
            let b = std::fs::read(f)?;
            let (v, sha, t) = (esu_core::security::CVE.version(&Path::new(f).canonicalize()?)?, sign::sha256(&b), engine::target());
            let protocol = esu_core::security::CVE.protocol;
            let sig = sign::sign(&key(a)?, sign::ENGINE, &engine::fields(esu_core::security::CVE.name, &t, &v, &protocol.to_string(), &sha))?;
            println!("{:#}", json!({"version": v, "protocol": protocol, "api": 1, "url": format!("/files/esu-sec-{v}-{t}"), "size": b.len(), "sha256": sha, "sig": sig, "yanked": false}));
            Ok(())
        }
        _ => bail!("{HELP}"),
    }
}

/// `true` khi tham số là một lệnh, không phải mở IDE.
pub fn handled() -> bool {
    let a: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    // Thư mục trùng tên lệnh vẫn mở được bằng `./mcp`.
    if !a.first().is_some_and(|a| ["mcp", "ext", "key", "sign", "help", "--help", "-h", "--version", "-V"].contains(&a.as_str())) {
        return false;
    }
    esu_core::os::attach_console();
    if let Err(e) = run(&a) {
        eprintln!("{e:#}");
        std::process::exit(1);
    }
    true
}
