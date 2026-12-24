//! Thêm dòng import khi chọn một gợi ý ở file khác, và tìm mã nguồn của thư viện đã cài.
use crate::symbols::{File, Unit, family, go_name, parse};
use regex::Regex;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

type Edit = (Range<usize>, String);

/// Dòng import cuối cùng ở đầu file: vị trí kết thúc, và mọi câu import.
fn existing(language: &str, text: &str) -> Vec<Range<usize>> {
    let kinds: &[&str] = match family(language) {
        "js" => &["import_statement"],
        "python" => &["import_statement", "import_from_statement", "future_import_statement"],
        "jvm" => &["import_declaration", "import_header"],
        "php" => &["namespace_use_declaration"],
        "go" => &["import_declaration"],
        "rust" => &["use_declaration"],
        "c" => &["preproc_include"],
        "csharp" => &["using_directive"],
        "dart" => {
            let mut at = 0;
            return text.split_inclusive('\n').filter_map(|l| { let s = at; at += l.len(); (l.starts_with("import ") || l.starts_with("export ")).then_some(s..s + l.trim_end().len()) }).collect();
        }
        _ => return vec![],
    };
    let Some(tree) = parse(language, text) else { return vec![] };
    let mut out = vec![];
    // Import nằm ở cấp ngoài cùng, hoặc trong namespace / nhóm import.
    let mut c = tree.walk();
    for n in tree.root_node().children(&mut c) {
        if kinds.contains(&n.kind()) { out.push(n.byte_range()); continue }
        if matches!(n.kind(), "import_list" | "namespace_definition" | "preproc_ifdef" | "ERROR" | "declaration_list") {
            let mut c = n.walk();
            for k in n.children(&mut c) { if kinds.contains(&k.kind()) { out.push(k.byte_range()) } }
        }
    }
    for r in &mut out { r.end = r.start + text[r.clone()].trim_end().len() }
    out
}

/// Đặt một dòng mới vào khối import.
fn line(language: &str, text: &str, all: &[Range<usize>], new: String) -> Edit {
    let eol = |at: usize| text[at..].find('\n').map_or(text.len(), |i| at + i);
    if let Some(l) = all.last() {
        let at = eol(l.end);
        return (at..at, format!("\n{new}"));
    }
    // Chưa có import nào: sau package/namespace, chú thích đầu file, `'use client'`, `<script>`.
    let after = match family(language) {
        "jvm" | "go" => Regex::new(r"(?m)^package\s.*$"),
        "php" => Regex::new(r"(?m)^(?:namespace\s.*|<\?php.*|declare\(.*)$"),
        "rust" => Regex::new(r"(?m)^(?://!.*|#!\[.*)$"),
        "python" => Regex::new(r#"\A(?:#.*\n)*(?:"""(?s:.*?)""")?"#),
        "js" if matches!(language, "vue" | "svelte") => Regex::new(r"(?m)<script[^>]*>"),
        "js" => Regex::new(r#"(?m)\A(?:#!.*|\s*['"]use \w+['"];?)$"#),
        "c" => Regex::new(r"(?m)^\s*#\s*(?:pragma once|define\s+\w+_H\w*).*$"),
        _ => Regex::new(r"\A$x"),
    };
    let at = after.ok().and_then(|r| r.find_iter(text).last()).map_or(0, |m| m.end());
    if at == 0 { return (0..0, format!("{new}\n{}", if text.starts_with('\n') || text.is_empty() { "" } else { "\n" })) }
    let blank = !matches!(language, "vue" | "svelte" | "rust" | "c" | "cpp");
    (at..at, format!("{}{new}", if blank { "\n\n" } else { "\n" }))
}

/// Sửa đổi để `name` dùng được trong file. `item` rỗng là cả module, `default` là xuất mặc định.
pub fn library(language: &str, text: &str, name: &str, module: &str, item: &str) -> Option<Edit> {
    let all = existing(language, text);
    let same = |ok: &dyn Fn(&str) -> bool| all.iter().find(|r| ok(&text[(*r).clone()])).cloned();
    let spec = if item == name || item.is_empty() { name.to_string() } else { format!("{item} as {name}") };
    Some(match family(language) {
        "js" => {
            let quoted = |s: &str| s.contains(&format!("'{module}'")) || s.contains(&format!("\"{module}\""));
            let braces = !matches!(item, "" | "default");
            if braces && let Some(r) = same(&|s| quoted(s) && s.contains('{') && !s.starts_with("import type")) {
                let s = &text[r.clone()];
                let close = r.start + s.rfind('}')?;
                let body = text[..close].trim_end();
                let comma = if body.ends_with([',', '{']) { "" } else { "," };
                let many = s[..s.rfind('}')?].contains('\n');
                return Some((body.len()..body.len(), format!("{comma}{}{spec}{}", if many { "\n  " } else { " " }, if many && body.ends_with(',') { "," } else { "" })));
            }
            if braces && let Some(r) = same(&|s| quoted(s) && !s.contains('*') && !s.starts_with("import type") && s.contains(" from ")) {
                let at = r.start + text[r].find(" from ")?;
                return Some((at..at, format!(", {{ {spec} }}")));
            }
            let double = text.matches("from \"").count() + text.matches("require(\"").count() > text.matches("from '").count() + text.matches("require('").count();
            let q = if double { '"' } else { '\'' };
            let semi = if all.first().map_or(true, |r| text[r.clone()].ends_with(';')) { ";" } else { "" };
            let require = all.is_empty() && language == "javascript" && Regex::new(r"\brequire\(").unwrap().is_match(text);
            let what = match item { "" if !require => format!("* as {name}"), "" | "default" => name.into(), _ => format!("{{ {} }}", if require { spec.replace(" as ", ": ") } else { spec }) };
            if require {
                // Sau dòng require cuối ở đầu file.
                let last = Regex::new(r"(?m)^(?:const|let|var)\s.*\brequire\(.*$").unwrap().find_iter(text).last().map(|m| m.range()).into_iter().collect::<Vec<_>>();
                return Some(line(language, text, &last, format!("const {what} = require({q}{module}{q});")));
            }
            line(language, text, &all, format!("import {what} from {q}{module}{q}{semi}"))
        }
        "python" => {
            if item.is_empty() { return Some(line(language, text, &all, if name == module { format!("import {module}") } else { format!("import {module} as {name}") })) }
            let head = format!("from {module} import ");
            if let Some(r) = same(&|s| s.starts_with(&head) && !s.contains('*')) {
                let s = &text[r.clone()];
                let end = r.start + s.trim_end().trim_end_matches(')').trim_end().trim_end_matches(',').len();
                let many = s.contains("(\n");
                return Some((end..end, if many { format!(",\n    {spec}") } else { format!(", {spec}") }));
            }
            line(language, text, &all, format!("{head}{spec}"))
        }
        "jvm" => {
            let semi = if language == "java" { ";" } else { "" };
            let tail = if item != name && language != "java" { format!(" as {name}") } else { String::new() };
            line(language, text, &all, format!("import {module}.{item}{tail}{semi}"))
        }
        "php" => {
            if module == "\\" { return None }
            line(language, text, &all, format!("use {module}\\{item}{};", if item == name { String::new() } else { format!(" as {name}") }))
        }
        "go" => {
            let new = if go_name(module) == name { format!("\"{module}\"") } else { format!("{name} \"{module}\"") };
            if let Some(r) = same(&|s| s.contains('(')) {
                let close = r.start + text[r].rfind(')')?;
                let at = text[..close].trim_end().len();
                return Some((at..at, format!("\n\t{new}")));
            }
            line(language, text, &all, format!("import {new}"))
        }
        "rust" => {
            if item.is_empty() { return Some(line(language, text, &all, format!("use {module};"))) }
            let spec = if item == name { item.to_string() } else { format!("{item} as {name}") };
            let head = format!("use {module}::");
            if let Some(r) = same(&|s| s.starts_with(&head) && !s.ends_with("*;")) {
                let tail = text[r.start + head.len()..r.end].trim_end_matches(';');
                let one = !tail.contains("::");
                if let Some(t) = tail.strip_suffix('}') && tail.starts_with('{') {
                    let end = r.start + head.len() + t.trim_end().trim_end_matches(',').len();
                    return Some((end..end, format!(", {spec}")));
                }
                if one { return Some((r.start + head.len()..r.end, format!("{{{tail}, {spec}}};"))) }
            }
            line(language, text, &all, format!("use {module}::{spec};"))
        }
        "c" => line(language, text, &all, format!("#include \"{module}\"")),
        "csharp" => line(language, text, &all, format!("using {module};")),
        "dart" => line(language, text, &all, format!("import '{module}';")),
        _ => return None,
    })
}

fn slashes(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// Đường dẫn tương đối từ thư mục này tới file kia.
fn relative(dir: &Path, to: &Path) -> String {
    let same = dir.components().zip(to.components()).take_while(|(a, b)| a == b).count();
    let up = dir.components().count() - same;
    let tail: PathBuf = to.components().skip(same).collect();
    format!("{}{}", "../".repeat(up), slashes(&tail))
}

/// Tên module để import file `to` từ file `from`; `None` là không cần hoặc không import được.
#[allow(clippy::too_many_arguments)]
pub fn module_for(language: &str, from: &Path, to: &Path, file: &File, mine: Option<&Unit>, theirs: Option<&Unit>, here: &File, known: impl Fn() -> Option<String>) -> Option<String> {
    let dir = from.parent().unwrap_or(Path::new(""));
    let root = theirs.map(|u| u.dir.clone()).unwrap_or_default();
    let inside = to.strip_prefix(&root).unwrap_or(to);
    let imported = |m: &str| here.imports.iter().any(|i| *i.module == *m);
    match family(language) {
        "js" => {
            if let Some(m) = known() { return Some(m) }
            let bare = |p: &Path| {
                let s = slashes(p);
                let s = [".d.ts", ".tsx", ".ts", ".jsx", ".mjs", ".js"].iter().find_map(|e| s.strip_suffix(e).map(str::to_string)).unwrap_or(s);
                s.strip_suffix("/index").map(str::to_string).unwrap_or(s)
            };
            let rel = bare(Path::new(&relative(dir, to)));
            let rel = if rel.starts_with('.') { rel } else { format!("./{rel}") };
            // Dự án có bí danh `@/` và đường tương đối phải leo lên: dùng bí danh.
            let alias = mine.and_then(|u| u.alias.iter().find_map(|(a, d)| bare(inside).strip_prefix(&format!("{}/", d.trim_end_matches('/')).trim_start_matches('/').to_string()).map(|r| format!("{a}{r}"))));
            Some(match alias { Some(a) if rel.starts_with("../") => a, _ => rel })
        }
        "python" => {
            if let Some(m) = known() { return Some(m) }
            let relative_style = here.imports.iter().any(|i| i.module.starts_with('.')) && !here.imports.iter().any(|i| i.module.contains('.') && !i.module.starts_with('.'));
            if relative_style && to.parent() == Some(dir) { return Some(format!(".{}", to.file_stem()?.to_str()?)) }
            let s = slashes(&inside.with_extension("")).replace('/', ".");
            let s = s.strip_suffix(".__init__").unwrap_or(&s);
            Some(s.strip_prefix("src.").unwrap_or(s).to_string())
        }
        "jvm" | "php" => (!file.package.is_empty() && file.package != here.package).then(|| file.package.to_string()),
        "csharp" => (!file.package.is_empty() && !here.package.starts_with(&*file.package) && !imported(&file.package)).then(|| file.package.to_string()),
        "rust" => {
            let s = slashes(&inside.strip_prefix("src").unwrap_or(inside).with_extension(""));
            let s = s.strip_suffix("/mod").unwrap_or(&s).replace('/', "::");
            let head = if mine.map(|u| &u.dir) == theirs.map(|u| &u.dir) { "crate".to_string() } else { theirs?.name.clone() };
            if inside.starts_with("tests") || inside.starts_with("examples") || (head != "crate" && s == "main") { return None }
            Some(if matches!(&*s, "lib" | "main") { head } else { format!("{head}::{s}") })
        }
        "c" => {
            let header = to.extension().is_some_and(|e| matches!(e.to_str(), Some("h" | "hpp" | "hh" | "hxx")));
            let name = to.file_name()?.to_str()?;
            (header && !here.imports.iter().any(|i| i.module.ends_with(name))).then(|| known().unwrap_or(relative(dir, to)))
        }
        "dart" => {
            let m = match (inside.strip_prefix("lib"), theirs) { (Ok(r), Some(u)) if !u.name.is_empty() => format!("package:{}/{}", u.name, slashes(r)), _ => relative(dir, to) };
            (!imported(&m) && !imported(&relative(dir, to))).then_some(m)
        }
        _ => None,
    }
}

// ---- Thư viện đã cài ----

/// File khai báo kiểu của một gói npm.
pub fn node_module(root: &Path, from: &Path, name: &str) -> Option<PathBuf> {
    let at = root.join(from);
    let (package, sub) = match name.strip_prefix('@') {
        Some(_) => { let i = name.match_indices('/').nth(1).map(|x| x.0); (&name[..i.unwrap_or(name.len())], i.map(|i| &name[i + 1..])) }
        None => name.split_once('/').map_or((name, None), |(a, b)| (a, Some(b))),
    };
    let types = format!("@types/{}", package.trim_start_matches('@').replace('/', "__"));
    for d in at.ancestors().skip(1) {
        let m = d.join("node_modules");
        if !m.is_dir() { if d == root { break } continue }
        for p in [m.join(package), m.join(&types)] {
            if let Some(s) = sub {
                let f = [format!("{s}.d.ts"), format!("{s}/index.d.ts"), format!("dist/{s}.d.ts"), format!("{s}.ts")].iter().map(|x| p.join(x)).find(|x| x.is_file());
                if f.is_some() { return f }
                continue;
            }
            let Ok(t) = std::fs::read_to_string(p.join("package.json")) else { continue };
            let v: serde_json::Value = serde_json::from_str(&t).unwrap_or_default();
            let dot = &v["exports"]["."];
            let file = [&v["types"], &v["typings"], &dot["types"], &dot["import"]["types"], &dot["require"]["types"]].into_iter().find_map(|x| x.as_str());
            let f = p.join(file.unwrap_or("index.d.ts"));
            if f.is_file() { return Some(f) }
        }
        if d == root { break }
    }
    None
}

fn folders(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    v.sort();
    v
}

/// File nguồn của một module Python ngoài dự án: môi trường ảo, rồi thư viện chuẩn.
pub fn python_module(root: &Path, from: &Path, tail: &str) -> Option<PathBuf> {
    static STD: OnceLock<Vec<PathBuf>> = OnceLock::new();
    let mut dirs = vec![];
    let at = root.join(from);
    for d in at.ancestors().skip(1) {
        for v in [".venv", "venv", "env"] {
            for l in folders(&d.join(v).join("lib")) { dirs.push(l.join("site-packages")) }
            dirs.push(d.join(v).join("Lib/site-packages"));
        }
        if d == root { break }
    }
    dirs.extend(STD.get_or_init(|| {
        let mut out = vec![];
        for base in ["/opt/homebrew/Frameworks/Python.framework/Versions", "/usr/local/Frameworks/Python.framework/Versions", "/Library/Frameworks/Python.framework/Versions", "/Library/Developer/CommandLineTools/Library/Frameworks/Python3.framework/Versions"] {
            for v in folders(Path::new(base)).into_iter().rev() { out.extend(folders(&v.join("lib")).into_iter().filter(|p| p.join("os.py").is_file())) }
        }
        for o in folders(Path::new("/opt/homebrew/opt")).into_iter().rev().filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("python@3"))) {
            for v in folders(&o.join("Frameworks/Python.framework/Versions")) { out.extend(folders(&v.join("lib")).into_iter().filter(|p| p.join("os.py").is_file())) }
        }
        let home = crate::os::home();
        for base in [home.join(".local/share/uv/python"), home.join(".pyenv/versions")] { for v in folders(&base).into_iter().rev() { out.extend(folders(&v.join("lib")).into_iter().filter(|p| p.join("os.py").is_file())) } }
        for base in ["/usr/lib", "/usr/local/lib"] { out.extend(folders(Path::new(base)).into_iter().rev().filter(|p| p.join("os.py").is_file())) }
        if cfg!(windows) && let Some(l) = std::env::var_os("LOCALAPPDATA") { for v in folders(&Path::new(&l).join("Programs/Python")).into_iter().rev() { out.push(v.join("Lib")) } }
        out.truncate(1);
        out
    }).iter().cloned());
    dirs.iter().find_map(|d| [d.join(format!("{tail}.pyi")), d.join(format!("{tail}.py")), d.join(tail).join("__init__.pyi"), d.join(tail).join("__init__.py")].into_iter().find(|p| p.is_file()))
}

pub fn go_files(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.to_str().is_some_and(|s| s.ends_with(".go") && !s.ends_with("_test.go"))).collect();
    v.sort();
    v
}

/// File nguồn của một gói Go: thư viện chuẩn, `vendor`, hoặc bộ đệm module.
pub fn go_package(unit: &Path, module: &str) -> Vec<PathBuf> {
    static ROOT: OnceLock<Option<PathBuf>> = OnceLock::new();
    let std = ROOT.get_or_init(|| {
        let home = crate::os::home();
        let mut all: Vec<PathBuf> = std::env::var_os("GOROOT").map(PathBuf::from).into_iter().collect();
        all.extend(["/opt/homebrew/opt/go/libexec", "/usr/local/go", "/usr/local/opt/go/libexec", "/usr/lib/go", "C:\\Program Files\\Go"].map(PathBuf::from));
        all.extend(folders(&home.join("sdk")).into_iter().rev());
        all.into_iter().find(|p| p.join("src/fmt").is_dir())
    });
    if !module.split('/').next().is_some_and(|h| h.contains('.')) {
        return std.as_ref().map(|r| go_files(&r.join("src").join(module))).unwrap_or_default();
    }
    let v = go_files(&unit.join("vendor").join(module));
    if !v.is_empty() { return v }
    let text = std::fs::read_to_string(unit.join("go.mod")).unwrap_or_default();
    let cache = std::env::var_os("GOMODCACHE").map(PathBuf::from).unwrap_or_else(|| std::env::var_os("GOPATH").map(PathBuf::from).unwrap_or_else(|| crate::os::home().join("go")).join("pkg/mod"));
    // Dòng `đường/dẫn v1.2.3` dài nhất là tiền tố của gói cần tìm.
    let best = text.lines().filter_map(|l| {
        let mut w = l.trim().trim_start_matches("require ").split_whitespace();
        let (p, v) = (w.next()?, w.next()?);
        (v.starts_with('v') && module.strip_prefix(p).is_some_and(|r| r.is_empty() || r.starts_with('/'))).then_some((p, v))
    }).max_by_key(|x| x.0.len());
    let Some((p, v)) = best else { return vec![] };
    // Chữ hoa trong bộ đệm được viết `!x`.
    let esc = |s: &str| s.chars().flat_map(|c| if c.is_uppercase() { vec!['!', c.to_ascii_lowercase()] } else { vec![c] }).collect::<String>();
    go_files(&cache.join(format!("{}@{v}{}", esc(p), &module[p.len()..])))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(l: &str, text: &str, name: &str, module: &str, item: &str) -> String {
        let (r, s) = library(l, text, name, module, item).unwrap();
        format!("{}{s}{}", &text[..r.start], &text[r.end..])
    }

    #[test]
    fn adds_imports_in_place() {
        assert_eq!(add("typescript", "import { a } from './m';\nx", "b", "./m", "b"), "import { a, b } from './m';\nx");
        assert_eq!(add("typescript", "import {\n  a,\n} from './m';\nx", "b", "./m", "b"), "import {\n  a,\n  b,\n} from './m';\nx");
        assert_eq!(add("typescript", "import D from './m'\nx", "b", "./m", "b"), "import D, { b } from './m'\nx");
        assert_eq!(add("tsx", "'use client';\nx", "D", "./d", "default"), "'use client';\n\nimport D from './d';\nx");
        assert_eq!(add("tsx", "import x from \"x\"\n\ny", "b", "@/m", "b"), "import x from \"x\"\nimport { b } from \"@/m\"\n\ny");
        assert_eq!(add("javascript", "const a = require('a');\nx", "b", "./m", "b"), "const a = require('a');\nconst { b } = require('./m');\nx");
        assert_eq!(add("vue", "<script setup>\nx\n</script>", "b", "./m", "b"), "<script setup>\nimport { b } from './m';\nx\n</script>");
        assert_eq!(add("python", "from a.b import c\nx", "d", "a.b", "d"), "from a.b import c, d\nx");
        assert_eq!(add("python", "x = 1", "d", "a.b", "d"), "from a.b import d\n\nx = 1");
        assert_eq!(add("go", "package p\n\nimport (\n\t\"fmt\"\n)\n", "q", "m/q", ""), "package p\n\nimport (\n\t\"fmt\"\n\t\"m/q\"\n)\n");
        assert_eq!(add("go", "package p\n\nfunc a() {}", "q", "m/q", ""), "package p\n\nimport \"m/q\"\n\nfunc a() {}");
        assert_eq!(add("rust", "use a::b;\nfn x() {}", "D", "crate::c", "D"), "use a::b;\nuse crate::c::D;\nfn x() {}");
        assert_eq!(add("rust", "use crate::c::{E, F};\n", "D", "crate::c", "D"), "use crate::c::{E, F, D};\n");
        assert_eq!(add("rust", "use crate::c::E;\n", "D", "crate::c", "D"), "use crate::c::{E, D};\n");
        assert_eq!(add("java", "package a;\n\nclass X {}", "C", "b", "C"), "package a;\n\nimport b.C;\n\nclass X {}");
        assert_eq!(add("php", "<?php\n\nnamespace A;\n\nuse B\\C;\n\nclass X {}", "D", "E", "D"), "<?php\n\nnamespace A;\n\nuse B\\C;\nuse E\\D;\n\nclass X {}");
        assert_eq!(add("dart", "import 'a.dart';\n\nvoid f() {}", "X", "package:p/x.dart", "X"), "import 'a.dart';\nimport 'package:p/x.dart';\n\nvoid f() {}");
        assert_eq!(add("c", "#include <a.h>\nint x;", "y", "y.h", "y"), "#include <a.h>\n#include \"y.h\"\nint x;");
    }

    #[test]
    fn relative_paths() {
        assert_eq!(relative(Path::new("a/b"), Path::new("a/c/d.ts")), "../c/d.ts");
        assert_eq!(relative(Path::new("a"), Path::new("a/d.ts")), "d.ts");
    }
}
