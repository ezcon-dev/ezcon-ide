//! Gói `.esuext`: một file zip có `extension.json` ở gốc.
use crate::manifest::Manifest;
use anyhow::{Context, Result, bail, ensure};
use std::io::{Cursor, Read, Write};
use std::path::{Component, Path, PathBuf};

pub const MAX_PACKAGE: u64 = 32 << 20;
const MAX_UNPACKED: u64 = 128 << 20;
const MAX_FILES: usize = 2000;

fn safe(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    (!name.is_empty() && !name.contains(['\\', '\0']) && p.components().all(|c| matches!(c, Component::Normal(_)))).then(|| p.into())
}

/// Đọc manifest mà chưa bung ra đĩa.
pub fn inspect(bytes: &[u8]) -> Result<Manifest> {
    let mut z = zip::ZipArchive::new(Cursor::new(bytes)).context("Không phải gói .esuext")?;
    ensure!(z.len() <= MAX_FILES, "Gói có quá nhiều file");
    let mut v = vec![];
    z.by_name("extension.json").context("Gói thiếu extension.json")?.take(1 << 20).read_to_end(&mut v)?;
    let m = Manifest::parse(&v)?;
    if let Some(w) = &m.main {
        let mut head = [0; 4];
        z.by_name(w).with_context(|| format!("Gói thiếu {w}"))?.read_exact(&mut head).context("File WASM trống")?;
        ensure!(&head == b"\0asm", "{w} không phải file WASM");
    }
    Ok(m)
}

/// Bung vào `dir` (phải chưa tồn tại).
pub fn unpack(bytes: &[u8], dir: &Path) -> Result<Manifest> {
    let m = inspect(bytes)?;
    let mut z = zip::ZipArchive::new(Cursor::new(bytes))?;
    std::fs::create_dir(dir)?;
    let mut left = MAX_UNPACKED;
    for i in 0..z.len() {
        let mut f = z.by_index(i)?;
        let name = f.name()?.to_string();
        if f.is_dir() {
            continue;
        }
        ensure!(!f.is_symlink(), "Gói chứa liên kết: {name}");
        let Some(p) = safe(&name) else { bail!("Đường dẫn không an toàn trong gói: {name}") };
        let p = dir.join(p);
        std::fs::create_dir_all(p.parent().unwrap())?;
        // `create_new`: hai mục trùng tên (kể cả khác hoa thường) là gói hỏng.
        let mut out = std::fs::File::create_new(&p).with_context(|| format!("Mục trùng trong gói: {name}"))?;
        let n = std::io::copy(&mut (&mut f).take(left + 1), &mut out)?;
        ensure!(n <= left, "Gói bung ra quá lớn");
        left -= n;
    }
    Ok(m)
}

/// Đóng gói một thư mục. Bỏ qua file ẩn, `target` và `node_modules`; kết quả giống nhau giữa các lần.
pub fn pack(dir: &Path) -> Result<(Manifest, Vec<u8>)> {
    fn walk(root: &Path, d: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
        for e in std::fs::read_dir(d)? {
            let e = e?;
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || ["target", "node_modules"].contains(&name.as_str()) || name.ends_with(".esuext") {
                continue;
            }
            let t = e.file_type()?;
            if t.is_dir() {
                walk(root, &e.path(), out)?;
            } else if t.is_file() {
                out.push(e.path().strip_prefix(root)?.into());
            }
        }
        Ok(())
    }
    let mut files = vec![];
    walk(dir, dir, &mut files)?;
    files.sort();
    let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
    let o = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).last_modified_time(zip::DateTime::default());
    for f in files {
        let name = f.to_str().context("Tên file không phải UTF-8")?;
        // Trong gói luôn dùng `/`, nếu không gói đóng trên Windows sẽ bị từ chối khi cài.
        z.start_file(if cfg!(windows) { name.replace('\\', "/") } else { name.into() }, o)?;
        z.write_all(&std::fs::read(dir.join(&f))?)?;
    }
    let bytes = z.finish()?.into_inner();
    ensure!(bytes.len() as u64 <= MAX_PACKAGE, "Gói lớn hơn {} MB", MAX_PACKAGE >> 20);
    Ok((inspect(&bytes)?, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
        for (n, b) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(b).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    #[test]
    fn round_trip_and_rejects() {
        let d = crate::test_dir("pack");
        let m = br#"{"id":"a.b","name":"n","version":"1.0.0","api":1}"#;
        std::fs::write(d.join("extension.json"), m).unwrap();
        std::fs::write(d.join(".env"), "bí mật").unwrap();
        std::fs::create_dir(d.join("anh")).unwrap();
        std::fs::write(d.join("anh/a.svg"), "x").unwrap();
        let (_, a) = pack(&d).unwrap();
        assert_eq!(a, pack(&d).unwrap().1);
        let out = d.join("out");
        assert_eq!(unpack(&a, &out).unwrap().id, "a.b");
        assert!(out.join("extension.json").exists() && out.join("anh/a.svg").exists() && !out.join(".env").exists());
        for (i, bad) in ["../x", "/etc/x", "a/../../x"].into_iter().enumerate() {
            assert!(unpack(&zip(&[("extension.json", m), (bad, b"1")]), &d.join(format!("bad{i}"))).is_err(), "{bad}");
        }
        assert!(!d.join("x").exists());
        assert!(inspect(&zip(&[("a", b"1")])).is_err());
    }
}
