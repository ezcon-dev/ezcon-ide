//! Cập nhật các engine bảo mật (`esu-sec`, `esu-pentest`) độc lập với IDE, qua cùng marketplace và cùng khoá ký.
use crate::manifest::version;
use crate::registry::{Registry, Release};
use crate::sign;
use anyhow::{Context, Result, ensure};
use esu_core::security::Engine;
use serde::Deserialize;
use std::path::Path;

const MAX: u64 = 64 << 20;

#[derive(Clone, Debug, Deserialize)]
pub struct Offer {
    pub protocol: u32,
    #[serde(flatten)]
    pub release: Release,
}

/// Vd. `aarch64-macos`.
pub fn target() -> String {
    format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
}

/// Có tên engine, để chữ ký của engine này không dùng được cho engine kia.
pub fn fields<'a>(name: &'a str, target: &'a str, version: &'a str, protocol: &'a str, sha: &'a str) -> [&'a str; 5] {
    [name, target, version, protocol, sha]
}

/// Bản mới hơn bản đang dùng, nếu marketplace này có phát hành engine.
pub fn check(r: &Registry, e: Engine, have: &str) -> Result<Option<Offer>> {
    let t = target();
    let b = crate::registry::get(&format!("{}/v1/engine/{}/{t}.json", r.url, e.name), 64 << 10)?;
    let o: Offer = serde_json::from_slice(&b)?;
    let p = o.protocol.to_string();
    sign::verify(&r.key, sign::ENGINE, &fields(e.name, &t, &o.release.version, &p, &o.release.sha256), &o.release.sig)?;
    let newer = version(&o.release.version).context("Phiên bản engine không hợp lệ")? > version(have).unwrap_or_default();
    Ok((newer && !o.release.yanked && o.protocol == e.protocol).then_some(o))
}

/// Tải, kiểm, chạy thử rồi mới thay. Bản cũ giữ lại để quay về.
pub fn install(r: &Registry, e: Engine, o: &Offer, to: &Path) -> Result<()> {
    let t = target();
    sign::verify(&r.key, sign::ENGINE, &fields(e.name, &t, &o.release.version, &o.protocol.to_string(), &o.release.sha256), &o.release.sig)?;
    let bytes = r.download(&o.release, MAX)?;
    std::fs::create_dir_all(to.parent().context("Thiếu thư mục engine")?)?;
    // Giữ đuôi `.exe`: Windows không chạy file có đuôi lạ.
    let tmp = to.with_file_name(esu_core::os::exe(&format!("{}-new", e.name)));
    std::fs::write(&tmp, bytes)?;
    esu_core::os::set_mode(&tmp, 0o755)?;
    let tried = e.version(&tmp);
    let ok = tried.as_ref().is_ok_and(|v| *v == o.release.version);
    if !ok {
        let _ = std::fs::remove_file(&tmp);
        ensure!(false, "Engine tải về không chạy đúng: {}", tried.map_or_else(|e| format!("{e:#}"), |v| format!("tự nhận là {v}")));
    }
    if to.exists() {
        std::fs::rename(to, to.with_extension("old"))?;
    }
    std::fs::rename(tmp, to)?;
    Ok(())
}
