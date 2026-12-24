//! Lệnh chạy, build, test mà dự án đã khai báo sẵn.
use serde_json::Value;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub label: String,
    pub command: String,
}

pub fn detect(root: &Path) -> Vec<Task> {
    let mut out = vec![];
    let mut add = |label: String, command: String| out.push(Task { label, command });
    let has = |f: &str| root.join(f).exists();
    if let Some(v) = std::fs::read(root.join("package.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
        let pm = if has("pnpm-lock.yaml") { "pnpm" } else if has("yarn.lock") { "yarn" } else if has("bun.lock") || has("bun.lockb") { "bun" } else { "npm" };
        for name in v["scripts"].as_object().into_iter().flat_map(|m| m.keys()) {
            add(format!("{pm}: {name}"), format!("{pm} run {}", quote(name)));
        }
    }
    if has("Cargo.toml") {
        for c in ["build", "run", "test", "clippy"] {
            add(format!("cargo: {c}"), format!("cargo {c}"));
        }
    }
    if has("go.mod") {
        for c in ["build ./...", "test ./...", "vet ./...", "run ."] {
            add(format!("go: {}", c.split(' ').next().unwrap()), format!("go {c}"));
        }
    }
    if has("pubspec.yaml") {
        for c in ["run", "test", "analyze"] {
            add(format!("flutter: {c}"), format!("flutter {c}"));
        }
    }
    if has("pyproject.toml") || has("pytest.ini") {
        add("python: pytest".into(), if cfg!(windows) { "python -m pytest" } else { "python3 -m pytest" }.into());
    }
    if has("docker-compose.yml") || has("compose.yaml") || has("compose.yml") {
        add("docker: compose up".into(), "docker compose up".into());
    }
    if let Ok(m) = std::fs::read_to_string(root.join("Makefile")) {
        for l in m.lines() {
            let Some((name, rest)) = l.split_once(':') else { continue };
            let plain = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
            if plain && !rest.starts_with('=') {
                add(format!("make: {name}"), format!("make {name}"));
            }
        }
    }
    out
}

/// Tên do dự án đặt, có thể là dự án lạ: không để nó thành lệnh khác.
pub fn quote(s: &str) -> String {
    let safe = !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:@".contains(c));
    if safe { s.into() } else { format!("'{}'", s.replace('\'', if cfg!(windows) { "''" } else { r"'\''" })) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_quotes() {
        let d = std::env::temp_dir().join(format!("esu-tasks-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("package.json"), r#"{"scripts":{"dev":"vite","x; rm -rf /":"no"}}"#).unwrap();
        std::fs::write(d.join("pnpm-lock.yaml"), "").unwrap();
        std::fs::write(d.join("Makefile"), "V := 1\n.PHONY: a\nbuild: x\n\tcc\n").unwrap();
        let t: Vec<_> = detect(&d).into_iter().map(|t| t.command).collect();
        assert_eq!(t, ["pnpm run dev", "pnpm run 'x; rm -rf /'", "make build"]);
        std::fs::remove_dir_all(d).unwrap();
    }
}
