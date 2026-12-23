//! Đọc lockfile để biết chính xác dự án đang dùng gì.
use anyhow::{Context, Result};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Dep {
    pub eco: &'static str,
    pub name: String,
    pub version: String,
    /// Chỉ dùng khi phát triển, không có trong bản phát hành.
    pub dev: bool,
}

fn dep(eco: &'static str, name: impl Into<String>, version: impl Into<String>) -> Dep {
    Dep { eco, name: name.into(), version: version.into(), dev: false }
}

type Parser = fn(&str) -> Result<(Vec<Dep>, Vec<String>)>;

pub enum Kind {
    Parse(Parser),
    /// Biết là file khai báo thư viện nhưng chưa đọc được: phải báo ra.
    Unsupported,
}

pub fn kind(name: &str) -> Option<Kind> {
    Some(Kind::Parse(match name {
        "go.mod" => go_mod,
        "Cargo.lock" => |t| toml_lock(t, "crates.io"),
        "poetry.lock" | "uv.lock" => |t| toml_lock(t, "PyPI"),
        "package-lock.json" | "npm-shrinkwrap.json" => npm,
        "pnpm-lock.yaml" => pnpm,
        "yarn.lock" => yarn,
        "pubspec.lock" => pubspec,
        "composer.lock" => composer,
        "requirements.txt" => requirements,
        "bun.lock" | "bun.lockb" | "Gemfile.lock" | "gradle.lockfile" | "pom.xml" | "Pipfile.lock"
        | "packages.lock.json" | "mix.lock" | "Podfile.lock" | "Package.resolved" => return Some(Kind::Unsupported),
        _ => return None,
    }))
}

const SKIP: [&str; 9] =
    ["node_modules", "target", "vendor", "build", "dist", ".git", ".dart_tool", "Pods", ".next"];

pub fn find(root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<_> = ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| !e.file_name().to_str().is_some_and(|n| SKIP.contains(&n)))
        .build()
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .filter(|e| e.file_name().to_str().is_some_and(|n| kind(n).is_some()))
        .map(ignore::DirEntry::into_path)
        .collect();
    out.sort();
    out
}

fn go_mod(text: &str) -> Result<(Vec<Dep>, Vec<String>)> {
    let mut deps = vec![];
    let mut replaced: Vec<(String, Option<String>, Option<(String, String)>)> = vec![];
    let mut block = String::new();
    let mut std = String::new();
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line == ")" {
            block.clear();
            continue;
        }
        if let Some(b) = line.strip_suffix('(') {
            block = b.trim().into();
            continue;
        }
        let words: Vec<_> = line.split_whitespace().map(|w| w.trim_matches('"')).collect();
        let (verb, w) = if block.is_empty() { (words[0], &words[1..]) } else { (block.as_str(), &words[..]) };
        match (verb, w) {
            ("require", [name, ver]) => deps.push(dep("Go", *name, *ver)),
            ("go", [v]) if std.is_empty() => std = (*v).into(),
            ("toolchain", [v]) if v.starts_with("go") => std = v[2..].into(),
            ("replace", w) => {
                let at = w.iter().position(|x| *x == "=>").context("dòng replace sai")?;
                let old = w[1..at].first().map(|v| v.to_string());
                let new = match &w[at + 1..] {
                    [n, v] => Some((n.to_string(), v.to_string())),
                    _ => None, // thư mục cục bộ
                };
                replaced.push((w[0].into(), old, new));
            }
            _ => {}
        }
    }
    deps.retain_mut(|d| {
        match replaced.iter().find(|r| r.0 == d.name && r.1.as_ref().is_none_or(|v| *v == d.version)) {
            None => true,
            Some((_, _, Some((n, v)))) => {
                (d.name, d.version) = (n.clone(), v.clone());
                true
            }
            Some(_) => false,
        }
    });
    if !std.is_empty() {
        deps.push(dep("Go", "stdlib", std));
    }
    Ok((deps, vec![]))
}

fn toml_lock(text: &str, eco: &'static str) -> Result<(Vec<Dep>, Vec<String>)> {
    let v: toml::Table = toml::from_str(text)?;
    let list = v.get("package").and_then(|p| p.as_array()).into_iter().flatten();
    let deps = list
        .filter_map(|p| {
            let source = p.get("source");
            let public = match (eco, source) {
                // Không có `source` là crate trong workspace; git thì không khớp theo số phiên bản.
                ("crates.io", s) => s.and_then(|s| s.as_str()).is_some_and(|s| s.starts_with("registry+")),
                // uv: { registry = … } là gói công khai; poetry không ghi source cho PyPI.
                (_, None) => true,
                (_, Some(s)) => s.get("registry").is_some(),
            };
            let get = |k| p.get(k)?.as_str();
            public.then(|| Some(dep(eco, get("name")?, get("version")?)))?
        })
        .collect();
    Ok((deps, vec![]))
}

fn npm(text: &str) -> Result<(Vec<Dep>, Vec<String>)> {
    let v: Value = serde_json::from_str(text)?;
    let mut deps = vec![];
    if let Some(p) = v["packages"].as_object() {
        for (path, p) in p {
            let Some((_, tail)) = path.rsplit_once("node_modules/") else { continue };
            if p["link"] == true {
                continue;
            }
            let Some(ver) = p["version"].as_str() else { continue };
            let mut d = dep("npm", p["name"].as_str().unwrap_or(tail), ver);
            d.dev = p["dev"] == true || p["devOptional"] == true;
            deps.push(d);
        }
    } else {
        fn walk(v: &Value, out: &mut Vec<Dep>) {
            for (name, p) in v["dependencies"].as_object().into_iter().flatten() {
                if let Some(ver) = p["version"].as_str() {
                    // "npm:thật@1.0.0" là bí danh.
                    let alias = ver.strip_prefix("npm:").and_then(|a| a.rsplit_once('@'));
                    let (name, ver) = alias.unwrap_or((name, ver));
                    let mut d = dep("npm", name, ver);
                    d.dev = p["dev"] == true;
                    out.push(d);
                }
                walk(p, out);
            }
        }
        walk(&v, &mut deps);
    }
    Ok((deps, vec![]))
}

fn pnpm(text: &str) -> Result<(Vec<Dep>, Vec<String>)> {
    let mut deps = vec![];
    let old = text.lines().any(|l| l.starts_with("lockfileVersion: 5"));
    let mut inside = false;
    let mut bad = 0;
    for line in text.lines() {
        if !line.starts_with(' ') && !line.is_empty() {
            inside = line.trim_end() == "packages:";
            continue;
        }
        let Some(key) = line.strip_prefix("  ").filter(|k| inside && !k.starts_with([' ', '#'])) else { continue };
        let Some(key) = key.trim_end().strip_suffix(": {}").or(key.trim_end().strip_suffix(':')) else { continue };
        let key = key.trim_matches(['\'', '"']);
        let key = key.split('(').next().unwrap_or(key);
        let bare = key.strip_prefix('/').unwrap_or(key);
        // v6 trở lên: tên@1.0.0; v5: /tên/1.0.0_peer
        let pair = match bare.rfind('@').filter(|i| *i > 0 && !old) {
            Some(i) => Some((&bare[..i], &bare[i + 1..])),
            None => bare.rsplit_once('/').map(|(n, v)| (n, v.split('_').next().unwrap_or(v))),
        };
        match pair {
            Some((n, v)) if v.starts_with(|c: char| c.is_ascii_digit()) => deps.push(dep("npm", n, v)),
            _ => bad += 1,
        }
    }
    let notes = if bad > 0 { vec![format!("{bad} gói từ git, file hoặc URL không kiểm tra được")] } else { vec![] };
    Ok((deps, notes))
}

fn yarn(text: &str) -> Result<(Vec<Dep>, Vec<String>)> {
    let mut deps = vec![];
    let mut name: Option<String> = None;
    for line in text.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        if !line.starts_with(' ') {
            let first = line.trim_end_matches(':').split(',').next().unwrap_or("").trim().trim_matches('"');
            let at = first[first.len().min(1)..].find('@').map(|i| i + 1);
            name = at.and_then(|i| {
                let (n, spec) = (&first[..i], &first[i + 1..]);
                if spec.starts_with("workspace:") || spec.starts_with("link:") || first.starts_with("__metadata") {
                    return None;
                }
                let real = spec.strip_prefix("npm:").and_then(|s| Some(&s[..s[1..].find('@')? + 1]));
                Some(real.unwrap_or(n).to_string())
            });
        } else if let Some(v) = line.strip_prefix("  version")
            && let Some(n) = name.take()
        {
            deps.push(dep("npm", n, v.trim_start_matches(':').trim().trim_matches('"')));
        }
    }
    Ok((deps, vec![]))
}

fn pubspec(text: &str) -> Result<(Vec<Dep>, Vec<String>)> {
    let mut deps = vec![];
    let (mut inside, mut name, mut hosted) = (false, String::new(), false);
    for line in text.lines() {
        let body = line.trim();
        match line.len() - line.trim_start().len() {
            0 if !body.is_empty() => inside = body == "packages:",
            2 if inside => {
                name = body.trim_end_matches(':').trim_matches('"').into();
                hosted = false;
            }
            4 if inside => {
                if let Some(v) = body.strip_prefix("version:").filter(|_| hosted) {
                    deps.push(dep("Pub", name.clone(), v.trim().trim_matches('"')));
                } else if body == "source: hosted" {
                    hosted = true;
                }
            }
            _ => {}
        }
    }
    Ok((deps, vec![]))
}

fn composer(text: &str) -> Result<(Vec<Dep>, Vec<String>)> {
    let v: Value = serde_json::from_str(text)?;
    let mut deps = vec![];
    for (key, dev) in [("packages", false), ("packages-dev", true)] {
        for p in v[key].as_array().into_iter().flatten() {
            if let (Some(n), Some(ver)) = (p["name"].as_str(), p["version"].as_str()) {
                deps.push(Dep { dev, ..dep("Packagist", n, ver) });
            }
        }
    }
    Ok((deps, vec![]))
}

fn requirements(text: &str) -> Result<(Vec<Dep>, Vec<String>)> {
    let mut deps = vec![];
    let mut loose = vec![];
    for line in text.lines() {
        let line = line.split(" #").next().unwrap_or("").split(';').next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with(['#', '-']) {
            continue;
        }
        let line = line.split(" --hash").next().unwrap_or(line);
        match line.split_once("==") {
            Some((n, v)) if !v.contains(['*', ',']) => {
                let n = n.trim_end_matches('=').split('[').next().unwrap_or(n);
                deps.push(dep("PyPI", n.trim(), v.trim_start_matches('=').trim()));
            }
            _ => loose.push(line.to_string()),
        }
    }
    let notes = if loose.is_empty() {
        vec![]
    } else {
        vec![format!("{} gói không ghim phiên bản nên không kiểm tra được: {}", loose.len(), loose.join(", "))]
    };
    Ok((deps, notes))
}

pub fn parse(path: &Path, parser: Parser) -> Result<(Vec<Dep>, Vec<String>)> {
    let text = std::fs::read_to_string(path)?;
    let (deps, notes) = parser(&text).with_context(|| format!("Không đọc được {}", path.display()))?;
    // Một gói xuất hiện nhiều lần: chỉ coi là dev khi mọi lần đều là dev.
    let set: BTreeSet<_> = deps.iter().cloned().collect();
    let real: BTreeSet<_> = deps.iter().filter(|d| !d.dev).map(|d| (d.name.clone(), d.version.clone())).collect();
    let deps = set.into_iter().filter(|d| !d.dev || !real.contains(&(d.name.clone(), d.version.clone()))).collect();
    Ok((deps, notes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn got(name: &str, text: &str) -> Vec<String> {
        let Some(Kind::Parse(p)) = kind(name) else { panic!() };
        p(text).unwrap().0.iter().map(|d| format!("{}@{}{}", d.name, d.version, if d.dev { " dev" } else { "" })).collect()
    }

    #[test]
    fn go() {
        let t = "module x\ngo 1.21\ntoolchain go1.22.3\nrequire a.b/c v1.0.0 // indirect\nrequire (\n\tq.r/s v0.1.0\n\tl.m/n v1.1.1\n\tz.z/z v3.0.0\n)\nreplace l.m/n => ../n\nreplace (\n\tz.z/z v3.0.0 => y.y/y v3.0.1\n\tq.r/s v9.9.9 => ../khac\n)\nexclude a.b/c v0.9.0\n";
        assert_eq!(got("go.mod", t), ["a.b/c@v1.0.0", "q.r/s@v0.1.0", "y.y/y@v3.0.1", "stdlib@1.22.3"]);
    }

    #[test]
    fn cargo_and_python() {
        let t = "[[package]]\nname='mine'\nversion='0.1.0'\n[[package]]\nname='serde'\nversion='1.0.1'\nsource='registry+https://github.com/rust-lang/crates.io-index'\n[[package]]\nname='g'\nversion='1.0.0'\nsource='git+https://x'\n";
        assert_eq!(got("Cargo.lock", t), ["serde@1.0.1"]);
        assert_eq!(got("uv.lock", "[[package]]\nname='a'\nversion='1'\nsource={registry='https://pypi.org/simple'}\n[[package]]\nname='me'\nversion='0'\nsource={editable='.'}\n"), ["a@1"]);
        let (d, n) = requirements("# c\nFlask[async]==2.0.1 ; python_version>'3'\nrequests>=2\n-r other.txt\nnumpy\n").unwrap();
        assert_eq!((d.len(), d[0].name.as_str(), n.len()), (1, "Flask", 1));
        assert!(n[0].contains("requests>=2") && n[0].starts_with("2 gói"));
    }

    #[test]
    fn npm_locks() {
        let v3 = r#"{"packages":{"":{"version":"1.0.0"},"node_modules/a":{"version":"1.0.0"},"node_modules/a/node_modules/@s/b":{"version":"2.0.0","dev":true},"node_modules/al":{"name":"real","version":"3.0.0"},"node_modules/w":{"link":true},"packages/w":{"version":"0.0.1"}}}"#;
        let mut g = got("package-lock.json", v3);
        g.sort();
        assert_eq!(g, ["@s/b@2.0.0 dev", "a@1.0.0", "real@3.0.0"]);
        assert_eq!(got("package-lock.json", r#"{"dependencies":{"a":{"version":"1.0.0","dependencies":{"b":{"version":"npm:c@2.0.0"}}}}}"#), ["a@1.0.0", "c@2.0.0"]);
        assert_eq!(got("pnpm-lock.yaml", "lockfileVersion: '9.0'\npackages:\n\n  '@s/a@1.0.0':\n    resolution: {}\n  b@2.0.0(c@3.0.0):\n    x: y\nsnapshots:\n  z@1.0.0: {}\n"), ["@s/a@1.0.0", "b@2.0.0"]);
        assert_eq!(got("pnpm-lock.yaml", "lockfileVersion: 5.4\npackages:\n  /@s/a/1.0.0_x@2:\n    d: 1\n  /b/2.0.0:\n    d: 1\n"), ["@s/a@1.0.0", "b@2.0.0"]);
        assert_eq!(got("yarn.lock", "# v1\n\"@s/a@^1.0.0\", \"@s/a@^1.1.0\":\n  version \"1.1.0\"\nb@^2:\n  version \"2.0.0\"\n"), ["@s/a@1.1.0", "b@2.0.0"]);
        assert_eq!(got("yarn.lock", "__metadata:\n  version: 8\n\"a@npm:^1.0.0\":\n  version: 1.0.1\n\"al@npm:@r/x@1.0.0\":\n  version: 1.0.0\n\"me@workspace:.\":\n  version: 0.0.0\n"), ["a@1.0.1", "@r/x@1.0.0"]);
    }

    #[test]
    fn pub_and_composer() {
        let t = "packages:\n  http:\n    dependency: \"direct main\"\n    description:\n      name: http\n    source: hosted\n    version: \"1.2.0\"\n  mine:\n    source: path\n    version: \"0.0.1\"\nsdks:\n  dart: \"3\"\n";
        assert_eq!(got("pubspec.lock", t), ["http@1.2.0"]);
        assert_eq!(got("composer.lock", r#"{"packages":[{"name":"a/b","version":"v1.0"}],"packages-dev":[{"name":"c/d","version":"2.0"}]}"#), ["a/b@v1.0", "c/d@2.0 dev"]);
    }
}
