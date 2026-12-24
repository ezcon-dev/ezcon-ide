//! Chữ ký Ed25519 trên một câu ngắn, có tên miền dùng riêng để chữ ký của
//! extension không dùng lại được cho engine và ngược lại.
use anyhow::{Context, Result, ensure};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Các trường không được chứa xuống dòng, nếu không hai câu khác nhau có thể ghép ra giống nhau.
fn message(domain: &str, fields: &[&str]) -> Result<Vec<u8>> {
    ensure!(fields.iter().all(|f| !f.contains(['\n', '\r'])), "Trường ký chứa ký tự xuống dòng");
    Ok(format!("{domain}\n{}\n", fields.join("\n")).into_bytes())
}

pub const EXTENSION: &str = "esu-ext-v1";
pub const ENGINE: &str = "esu-engine-v1";
/// Bản phát hành của chính IDE. Workflow ký bằng openssl, đổi ở đây thì đổi cả ở đó.
pub const UPDATE: &str = "esu-update-v1";

/// Khoá riêng 32 byte, mã base64.
pub fn new_key() -> Result<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| anyhow::anyhow!("Hệ điều hành không cấp được số ngẫu nhiên: {e}"))?;
    Ok(STANDARD.encode(b))
}

fn private(key: &str) -> Result<SigningKey> {
    let b: [u8; 32] = STANDARD.decode(key.trim())?.try_into().ok().context("Khoá riêng phải dài 32 byte")?;
    Ok(SigningKey::from_bytes(&b))
}

pub fn public(key: &str) -> Result<String> {
    Ok(STANDARD.encode(private(key)?.verifying_key().as_bytes()))
}

pub fn sign(key: &str, domain: &str, fields: &[&str]) -> Result<String> {
    Ok(STANDARD.encode(private(key)?.sign(&message(domain, fields)?).to_bytes()))
}

pub fn verify(public: &str, domain: &str, fields: &[&str], sig: &str) -> Result<()> {
    let k: [u8; 32] = STANDARD.decode(public.trim())?.try_into().ok().context("Khoá công khai phải dài 32 byte")?;
    let s: [u8; 64] = STANDARD.decode(sig.trim())?.try_into().ok().context("Chữ ký phải dài 64 byte")?;
    VerifyingKey::from_bytes(&k)?.verify_strict(&message(domain, fields)?, &Signature::from_bytes(&s)).ok().context("Chữ ký không khớp")
}

/// Dạng ngắn cho người đọc đối chiếu.
pub fn fingerprint(public: &str) -> String {
    let h = sha256(public.trim().as_bytes());
    h[..24].as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures() {
        let k = new_key().unwrap();
        let p = public(&k).unwrap();
        let s = sign(&k, EXTENSION, &["a.b", "1.0.0", "ff"]).unwrap();
        verify(&p, EXTENSION, &["a.b", "1.0.0", "ff"], &s).unwrap();
        assert!(verify(&p, ENGINE, &["a.b", "1.0.0", "ff"], &s).is_err());
        assert!(verify(&p, EXTENSION, &["a.b", "1.0.1", "ff"], &s).is_err());
        assert!(verify(&public(&new_key().unwrap()).unwrap(), EXTENSION, &["a.b", "1.0.0", "ff"], &s).is_err());
        assert!(sign(&k, EXTENSION, &["a\nb"]).is_err());
    }
}
