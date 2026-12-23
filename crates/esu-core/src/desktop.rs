//! Khai báo MCP server của Esu IDE trong file cấu hình của Claude Desktop.
use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

const NAME: &str = "esu-ide";

pub fn config(home: &Path) -> PathBuf {
    home.join("Library/Application Support/Claude/claude_desktop_config.json")
}

#[derive(Debug, PartialEq)]
pub enum Link {
    Off,
    On,
    /// Đang trỏ tới bản IDE ở chỗ khác.
    Stale,
}

pub fn link(config: &Path, exe: &Path) -> Link {
    let Some(v) = std::fs::read(config).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { return Link::Off };
    match v["mcpServers"][NAME]["command"].as_str() {
        None => Link::Off,
        Some(c) if Path::new(c) == exe => Link::On,
        Some(_) => Link::Stale,
    }
}

/// Chỉ đụng tới mục của Esu IDE; mọi thiết lập khác giữ nguyên. Có bản sao lưu.
pub fn set(config: &Path, exe: Option<&Path>) -> Result<()> {
    let old = match std::fs::read(config) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).context("Không đọc được cấu hình của Claude Desktop"),
    };
    let mut v: Value = match &old {
        Some(b) if !b.trim_ascii().is_empty() => serde_json::from_slice(b).context("Cấu hình của Claude Desktop không phải JSON hợp lệ, nên IDE không sửa")?,
        _ => json!({}),
    };
    let Some(top) = v.as_object_mut() else { bail!("Cấu hình của Claude Desktop có dạng lạ, nên IDE không sửa") };
    let servers = top.entry("mcpServers").or_insert_with(|| Map::new().into());
    let Some(servers) = servers.as_object_mut() else { bail!("Cấu hình của Claude Desktop có dạng lạ, nên IDE không sửa") };
    match exe {
        Some(e) => servers.insert(NAME.into(), json!({"command": e, "args": ["mcp"]})),
        None => servers.remove(NAME),
    };
    std::fs::create_dir_all(config.parent().context("Đường dẫn sai")?).context("Không tạo được thư mục cấu hình")?;
    let tmp = config.with_extension("json.esu-tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&v)?)?;
    if let Some(b) = old {
        std::fs::write(config.with_extension("json.esu-backup"), b)?;
        std::fs::set_permissions(&tmp, std::fs::metadata(config)?.permissions())?;
    }
    std::fs::rename(tmp, config).map_err(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_other_settings() {
        let f = crate::files::test_dir("desktop").join("c.json");
        let (a, b) = (Path::new("/A/esu"), Path::new("/B/esu"));
        std::fs::write(&f, r#"{"preferences":{"x":1},"mcpServers":{"khac":{"command":"k"}}}"#).unwrap();
        set(&f, Some(a)).unwrap();
        assert_eq!((link(&f, a), link(&f, b)), (Link::On, Link::Stale));
        set(&f, None).unwrap();
        let v: Value = serde_json::from_slice(&std::fs::read(&f).unwrap()).unwrap();
        assert_eq!(v, json!({"preferences":{"x":1},"mcpServers":{"khac":{"command":"k"}}}));
        std::fs::write(&f, "{hỏng").unwrap();
        assert!(set(&f, Some(a)).is_err());
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "{hỏng");
    }
}
