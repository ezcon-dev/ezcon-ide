//! Báo lỗi ngay khi gõ, không cần build và không cần language server: sai cú pháp, tên
//! chưa khai báo, import hỏng, sai số tham số… Nguyên tắc: thà bỏ sót còn hơn báo nhầm;
//! chỗ nào chưa lần được đủ thông tin thì im lặng.
use super::*;
use crate::symbols::{field, kids};
use std::sync::Mutex;

#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub line: u32,
    pub col: u32,
    pub end_line: u32,
    pub end_col: u32,
    /// Như LSP: 1 lỗi, 2 cảnh báo, 4 gợi ý.
    pub severity: u8,
    pub code: &'static str,
    pub message: String,
}

const MAX: usize = 200;
/// Quá mức này thì file đang gõ dở hoặc bộ phân tích không hiểu; suy luận tiếp dễ nhầm.
const BROKEN: usize = 8;

struct Check<'e, 'r, 't> {
    eye: &'e mut Eye<'r>,
    out: Vec<Problem>,
    /// Nút cha; hỏi thẳng tree-sitter thì mỗi lần phải đi từ gốc xuống.
    up: HashMap<usize, Node<'t>>,
}

pub fn check(r: &Request, open: &HashMap<PathBuf, String>) -> Vec<Problem> {
    if let Some(v) = data(r).or_else(|| shell(r)) { return v }
    let mut eye = Eye::new(r, false);
    let texts = open.iter().filter_map(|(p, t)| Some((p.strip_prefix(&r.index.root).ok()?.to_path_buf(), Arc::from(t.as_str())))).collect();
    eye.open = Arc::new(texts);
    eye.strict = true;
    let Some(tree) = eye.tree.clone() else { return vec![] };
    let mut c = Check { eye: &mut eye, out: vec![], up: HashMap::new() };
    let broken = c.syntax(tree.root_node());
    if broken <= BROKEN { c.meaning(tree.root_node(), broken > 0) }
    let mut v = c.out;
    v.sort_by_key(|p| (p.line, p.col, p.severity));
    v.dedup_by(|a, b| a.line == b.line && a.col == b.col && a.code == b.code);
    v.truncate(MAX);
    v
}

fn each<'t>(n: Node<'t>, f: &mut dyn FnMut(Node<'t>) -> bool) {
    if f(n) { for k in kids(n) { each(k, f) } }
}

/// JSON: có sẵn bộ đọc chính xác, kèm vị trí lỗi.
fn data(r: &Request) -> Option<Vec<Problem>> {
    if r.language != "json" { return None }
    let name = r.path.file_name()?.to_str()?;
    let path = r.path.to_string_lossy();
    // Những file JSON cho phép chú thích và dấu phẩy cuối.
    let loose = name.ends_with(".jsonc") || name.ends_with(".json5") || name.starts_with("tsconfig") || name.starts_with("jsconfig") || name.starts_with(".") || path.contains("/.vscode/") || path.contains("/.zed/") || name.ends_with(".code-workspace") || r.text.trim_start().starts_with("//");
    if loose || r.text.trim().is_empty() { return Some(vec![]) }
    let e = serde_json::from_str::<serde::de::IgnoredAny>(r.text).err()?;
    let line = (e.line().max(1) - 1) as u32;
    let l = r.text.lines().nth(line as usize).unwrap_or("");
    let at = l.floor_char_boundary(e.column().saturating_sub(1).min(l.len()));
    let col = l[..at].encode_utf16().count() as u32;
    let message = match e.classify() {
        serde_json::error::Category::Eof => "JSON chưa đóng đủ ngoặc".into(),
        _ => format!("JSON sai cú pháp: {}", e.to_string().split(" at line").next().unwrap_or("")),
    };
    Some(vec![Problem { line, col, end_line: line, end_col: col + 1, severity: 1, code: "syntax", message }])
}

/// Shell: hỏi chính bash. `-n` chỉ đọc cú pháp, không chạy lệnh nào.
fn shell(r: &Request) -> Option<Vec<Problem>> {
    use std::io::Write as _;
    if r.language != "bash" { return None }
    let first = r.text.lines().next().unwrap_or("");
    let other = first.starts_with("#!") && !first.contains("bash") && !first.ends_with("/sh") && !first.ends_with("env sh");
    if other || r.path.extension().is_some_and(|e| e == "zsh" || e == "fish") || r.path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(".z")) { return Some(vec![]) }
    let Some(program) = crate::rpc::which("bash").filter(|_| cfg!(unix)) else { return Some(vec![]) };
    let run = || -> std::io::Result<String> {
        let mut c = std::process::Command::new(program).args(["--noprofile", "--norc", "-n"]).env_remove("BASH_ENV").env_remove("ENV").env("LC_ALL", "C")
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn()?;
        let mut pipe = c.stdin.take().unwrap();
        let text = r.text.to_string();
        let w = std::thread::spawn(move || drop(pipe.write_all(text.as_bytes())));
        let out = c.wait_with_output()?;
        drop(w.join());
        Ok(String::from_utf8_lossy(&out.stderr).into_owned())
    };
    static LINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"line (\d+): (.*)").unwrap());
    let out = run().unwrap_or_default();
    let lines: Vec<&str> = r.text.lines().collect();
    let c = LINE.captures_iter(&out).find(|c| c[2].contains("syntax error") || c[2].contains("unexpected EOF"));
    Some(c.map(|c| {
        let line = c[1].parse::<usize>().unwrap_or(1).clamp(1, lines.len().max(1)) - 1;
        let l = lines.get(line).copied().unwrap_or("");
        let from = l.len() - l.trim_start().len();
        Problem { line: line as u32, col: from as u32, end_line: line as u32, end_col: l.trim_end().encode_utf16().count() as u32, severity: 1, code: "syntax", message: format!("Bash: {}", c[2].replace("syntax error: ", "").replace("syntax error ", "")) }
    }).into_iter().collect())
}

impl<'r, 't> Check<'_, 'r, 't> {
    fn parent(&self, n: Node<'t>) -> Option<Node<'t>> {
        self.up.get(&n.id()).copied()
    }

    /// Đường đi từ một nút lên gốc.
    fn above(&self, n: Node<'t>) -> impl Iterator<Item = Node<'t>> + '_ {
        std::iter::successors(self.parent(n), |x| self.parent(*x))
    }

    fn say(&mut self, from: usize, end: usize, severity: u8, code: &'static str, message: String) {
        if self.out.len() > MAX * 2 { return }
        let ((line, col), (end_line, end_col)) = (self.eye.spot(from), self.eye.spot(end.max(from)));
        self.out.push(Problem { line, col, end_line, end_col, severity, code, message });
    }

    fn on(&mut self, n: Node, severity: u8, code: &'static str, message: String) {
        self.say(n.start_byte(), n.end_byte(), severity, code, message);
    }

    fn t(&self, n: Node) -> &'r str {
        self.eye.r.text.get(n.byte_range()).unwrap_or("")
    }

    // ---- Cú pháp ----

    /// Trả về số chỗ sai.
    fn syntax(&mut self, root: Node) -> usize {
        if !root.has_error() { return 0 }
        let (mut bad, mut open, mut stray) = (vec![], vec![], vec![]);
        each(root, &mut |n| {
            if n.is_error() || n.is_missing() { bad.push(n) }
            if n.child_count() == 0 && !n.is_missing() {
                match n.kind() {
                    "(" | "[" | "{" => open.push(n),
                    ")" | "]" | "}" => match open.last() {
                        Some(o) if matches!((o.kind(), n.kind()), ("(", ")") | ("[", "]") | ("{", "}")) => { open.pop(); }
                        // Ngoặc trước đó quên đóng: `f(a }`.
                        Some(_) if open.len() > 1 && matches!((open[open.len() - 2].kind(), n.kind()), ("(", ")") | ("[", "]") | ("{", "}")) => { stray.push((open[open.len() - 1], false)); open.truncate(open.len() - 2); }
                        _ => stray.push((n, true)),
                    },
                    _ => {}
                }
            }
            n.has_error() || n.is_error()
        });
        let count = bad.len();
        let brackets = !matches!(self.eye.fam, "c" | "csharp" | "bash" | "make" | "css" | "sql") && !matches!(self.eye.r.language, "vue" | "svelte");
        if brackets {
            stray.extend(open.into_iter().map(|n| (n, false)));
            if stray.len() <= 3 && !stray.is_empty() {
                for (n, extra) in stray { let k = n.kind(); self.on(n, 1, "syntax", if extra { format!("Thừa dấu {k}") } else { format!("Dấu {k} chưa được đóng") }) }
                return count;
            }
        }
        // C và C++ đầy macro, chỉ trình biên dịch mới đọc đúng; `#if` xen giữa code C# cũng vậy.
        if self.eye.fam == "c" || self.eye.fam == "csharp" && self.eye.r.text.contains("#if") { return count }
        // Lỗi lồng nhau chỉ báo ở trong cùng; lỗi kéo theo phía sau thì bỏ.
        for n in bad.into_iter().take(20) {
            // Cú pháp mới mà bộ phân tích chưa biết: `new(giá trị)` của Go 1.26, `typeof import(…)>()` và
            // dấu & trong chữ của JSX.
            let whole = { let s = self.eye.lines[self.eye.line(n.start_byte()) as usize]; self.eye.r.text[s..].lines().next().unwrap_or("") };
            if match self.eye.fam { "go" => whole.contains("new("), "js" => whole.contains("typeof import(") || self.t(n).trim_start().starts_with('&'), _ => false } { continue }
            if n.is_missing() {
                let end = self.eye.r.text[..n.start_byte()].trim_end().len();
                let from = self.eye.r.text[..end].char_indices().next_back().map_or(0, |x| x.0);
                let what = n.kind();
                let message = if n.is_named() || what.starts_with('_') { "Viết chưa xong ở đây".to_string() } else { format!("Thiếu {what}") };
                self.say(from, end, 1, "syntax", message);
                continue;
            }
            let text = self.t(n).trim();
            let line = text.lines().next().unwrap_or("").trim_end();
            let short: String = line.chars().take(30).collect();
            let from = n.start_byte();
            let end = from + line.len();
            if line.is_empty() { continue }
            self.say(from, end, 1, "syntax", format!("Sai cú pháp ở {short}"));
        }
        count
    }

    // ---- Ý nghĩa ----

    fn meaning(&mut self, root: Node<'t>, broken: bool) {
        let mut all = vec![];
        let mut up = HashMap::new();
        each(root, &mut |n| { for k in kids(n) { up.insert(k.id(), n); } if n.is_error() { return false } if n.is_named() { all.push(n) } true });
        self.up = up;
        if all.len() > 60_000 { return }
        self.names(root, &all, broken);
        self.imports(&all);
        self.unused(root, broken);
        if !broken { self.flow(&all); self.types(&all) }
    }

    /// Mọi chữ có thể là một khai báo trong file.
    fn declared(&self, root: Node<'t>, all: &[Node<'t>]) -> HashSet<&'r str> {
        let mut out: HashSet<&str> = HashSet::new();
        for l in crate::locals::every(root, &self.eye.source, self.eye.fam) { if let Some(t) = self.eye.r.text.get(l.at..l.at + l.name.len()) { out.insert(t); } }
        for n in all {
            for f in ["name", "alias", "left", "pattern", "parameter", "label"] {
                let mut c = n.walk();
                for x in n.children_by_field_name(f, &mut c) {
                    let member = matches!(n.kind(), "call_expression" | "member_expression" | "jsx_opening_element" | "jsx_self_closing_element" | "jsx_closing_element" | "qualified_type" | "generic_type" | "method_invocation" | "field_access" | "keyword_argument" | "binary_expression" | "comparison_operator" | "boolean_operator" | "binary_operator" | "scoped_identifier" | "scoped_type_identifier" | "struct_expression" | "range_clause" | "decorator" | "nested_type_identifier" | "augmented_assignment_expression" | "element_value_pair" | "jsx_attribute");
                    if x.child_count() == 0 && !(member || f == "left" && n.kind() == "assignment_expression") { out.insert(self.t(x)); }
                }
            }
            if matches!(n.kind(), "case_pattern" | "global_statement" | "nonlocal_statement" | "import_specifier" | "namespace_import" | "import_clause" | "aliased_import" | "dotted_name" | "use_list" | "use_as_clause" | "use_declaration" | "extern_crate_declaration" | "type_parameter" | "type_parameters" | "dot_import" | "rest_pattern" | "infer_type" | "index_signature" | "type_predicate" | "mapped_type_clause" | "asserts" | "delete_statement") {
                each(*n, &mut |x| { if x.child_count() == 0 { out.insert(self.t(x)); } true });
            }
        }
        each(root, &mut |n| {
            if n.is_error() { out.extend(self.t(n).split(|c: char| !(word(c) || c == '$'))); return false }
            n.has_error()
        });
        out
    }

    fn names(&mut self, root: Node<'t>, all: &[Node<'t>], broken: bool) {
        let (fam, language) = (self.eye.fam, self.eye.r.language);
        let here = self.eye.here.clone();
        if !matches!(language, "typescript" | "tsx" | "javascript" | "python" | "go" | "rust" | "java" | "php") { return }
        if language == "php" { return self.php_vars(all) }
        let text = self.eye.r.text;
        let mut known = self.declared(root, all);
        let mut extra: Arc<HashSet<String>> = Arc::default();
        let mut types = true;
        let mut crates = String::new();
        let mut packages = true;
        let mut outer: HashSet<Arc<str>> = HashSet::new();
        match fam {
            "js" => {
                // Script thường thấy biến của các script khác trong trang.
                if here.imports.is_empty() && !all.iter().any(|n| matches!(n.kind(), "import_statement" | "export_statement")) { return }
                if text.contains("globals ") || text.contains("global ") && text.contains("/*") || text.contains("@ts-nocheck") { return }
                extra = ambient(&self.eye.r.index.root, &self.eye.rel);
                types = !extra.is_empty();
                known.extend(JS.split_whitespace());
            }
            "python" => {
                if here.imports.iter().any(|i| &*i.name == "*") || text.contains("import *") || text.contains("globals()") || text.contains("exec(") { return }
                known.extend(PYTHON.split_whitespace());
                // File viết để chạy bằng `exec` sau file khác thì tên đến từ file đó.
                if text.lines().take(8).any(|l| l.starts_with('#') && words_in(l, "exec")) { return }
            }
            "go" => {
                if here.imports.iter().any(|i| &*i.name == "." || &*i.name == "*") || text.contains("import . \"") || text.contains("\t. \"") { return }
                known.extend(GO.split_whitespace());
                // Tên gói thật có thể khác đường dẫn; chưa đọc được gói thì chưa biết nó tên gì.
                for i in here.imports.iter().filter(|i| i.item.is_empty()) {
                    let files = self.eye.module(&i.module, &self.eye.rel);
                    if files.is_empty() && i.module.split('/').next().is_some_and(|h| h.contains('.') || self.eye.units.iter().any(|u| i.module.starts_with(u.name.as_str()))) { packages = false }
                    outer.extend(files.iter().map(|f| f.1.package.clone()));
                }
                // File cùng gói mà chỉ mục không đọc được thì không kết luận.
                let dir = self.eye.r.path.parent().map(|d| d.to_path_buf()).unwrap_or_default();
                for f in std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "go")) {
                    if !f.strip_prefix(&self.eye.r.index.root).is_ok_and(|p| self.eye.get(p).is_some()) { return }
                }
            }
            "rust" => {
                // `thread_local! { static A … }`: khai báo nằm trong macro.
                static INNER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:static|const|fn|struct|enum|type|let|mut|ref|trait|mod)\s+(\w+)").unwrap());
                known.extend(INNER.captures_iter(text).map(|c| c.get(1).unwrap().as_str()));
                for n in all.iter().filter(|n| n.kind() == "token_tree") { for k in kids(*n) { if k.child_count() == 0 { known.insert(self.t(k)); } } }
                known.extend(RUST.split_whitespace());
                for i in here.imports.iter().filter(|i| &*i.name == "*") {
                    let m = i.module.trim_end_matches("::*");
                    let files = self.eye.module(m, &self.eye.rel);
                    if m.starts_with("super") {
                        // `use super::*` thấy cả những gì file cha đã import.
                        if files.iter().any(|f| f.0 != self.eye.rel && f.1.imports.iter().any(|i| &*i.name == "*")) { return }
                        for (_, f) in &files { outer.extend(f.symbols.iter().map(|s| s.name.clone()).chain(f.imports.iter().map(|i| i.name.clone()))) }
                        continue;
                    }
                    // File đó có macro sinh ra tên mới.
                    if files.is_empty() || files.iter().any(|f| makes(&self.eye.text(&f.0))) { return }
                }
                // Macro ở cấp ngoài cùng có thể sinh ra tên mới.
                if makes(text) || text.contains("macro_rules!") { return }
                let Some(u) = self.eye.unit(&self.eye.rel).cloned() else { return };
                crates = std::fs::read_to_string(self.eye.r.index.root.join(&u.dir).join("Cargo.toml")).unwrap_or_default().replace('-', "_");
                if crates.is_empty() { return }
            }
            "jvm" => {
                known.extend(JAVA.split_whitespace());
                if here.imports.iter().any(|i| &*i.name == "*") || text.contains(".*;") { return }
                // Kiểu lồng trong lớp cha ở ngoài thì không thấy được.
                let names: Vec<_> = here.symbols.iter().filter(|s| s.kind.is_type()).map(|s| Ty::Named(s.name.to_string(), self.eye.rel.clone())).collect();
                if names.iter().any(|t| !self.eye.known(t)) { return }
            }
            _ => return,
        }
        let imported: HashSet<Arc<str>> = here.imports.iter().map(|i| i.name.clone()).collect();
        let ctx = self.eye.ctx();
        let mut seen: HashMap<&str, bool> = HashMap::new();
        for n in all {
            if n.child_count() != 0 || !matches!(n.kind(), "identifier" | "type_identifier" | "package_identifier") { continue }
            let name = self.t(*n);
            if name.len() < 2 && fam != "go" || known.contains(name) || imported.contains(name) || outer.contains(name) || extra.contains(name) || name.starts_with("__") { continue }
            let kind = n.kind();
            if kind == "type_identifier" && (!types || fam == "js" && language == "javascript") { continue }
            let Some(p) = self.parent(*n) else { continue };
            let is = |f: &str| field(p, f).is_some_and(|x| x.id() == n.id());
            let skip = match fam {
                "js" => self.above(*n).any(|a| matches!(a.kind(), "type_query" | "jsx_attribute" | "ambient_declaration" | "with_statement" | "import_statement" | "import_alias" | "unary_expression" | "decorator") || a.kind() == "export_statement" && field(a, "source").is_some()) || p.kind() == "nested_type_identifier" && is("name") || p.kind() == "nested_identifier" && !p.child(0).is_some_and(|c| c.id() == n.id()) || (matches!(p.kind(), "jsx_opening_element" | "jsx_closing_element" | "jsx_self_closing_element") && !name.starts_with(char::is_uppercase)) || matches!(p.kind(), "jsx_namespace_name" | "labeled_statement" | "break_statement" | "continue_statement"),
                "python" => p.kind() == "attribute" && is("attribute") || p.kind() == "keyword_argument" && is("name") || self.above(*n).any(|a| matches!(a.kind(), "import_statement" | "import_from_statement" | "type" | "delete_statement" | "print_statement" | "exec_statement")),
                "go" => !packages && matches!(p.kind(), "selector_expression" | "qualified_type") || p.kind() == "literal_element" && self.parent(p).is_some_and(|k| k.kind() == "keyed_element" && k.child(0).is_some_and(|c| c.id() == p.id())) || p.kind() == "qualified_type" && is("name") || matches!(p.kind(), "package_clause" | "keyed_element" | "import_spec"),
                "rust" => self.above(*n).any(|a| matches!(a.kind(), "token_tree" | "attribute_item" | "inner_attribute_item" | "use_declaration" | "macro_invocation" | "macro_definition" | "visibility_modifier")) || matches!(p.kind(), "scoped_identifier" | "scoped_type_identifier") && is("name") || p.kind() == "type_binding" || p.kind() == "field_initializer" || p.kind() == "lifetime" || p.kind() == "label",
                "jvm" => kind != "type_identifier" || p.kind() == "scoped_type_identifier",
                _ => true,
            };
            if skip { continue }
            if fam == "rust" && matches!(p.kind(), "scoped_identifier" | "scoped_type_identifier") && words_in(&crates, name) { continue }
            let found = *seen.entry(name).or_insert_with(|| { self.eye.budget.set(3000); self.eye.named(name, &ctx).is_some() || (fam == "js" && self.eye.files.iter().any(|(p, f)| p.to_str().is_some_and(|p| p.ends_with(".d.ts")) && f.symbols.iter().any(|s| *s.name == *name))) });
            if found { continue }
            // Đang gõ dở thì tên chưa trọn; chờ hết lỗi cú pháp quanh nó.
            if broken && self.above(*n).take(4).any(|a| a.has_error() && self.parent(a).is_some()) { continue }
            let other = self.eye.global(name, &self.eye.rel, |s| s.parent.is_empty() && s.exported && s.kind != Kind::Module).into_iter().find(|h| self.eye.reachable(&h.path) && h.path != self.eye.rel);
            let message = match other { Some(h) if fam != "go" => format!("Chưa import {name} (có trong {})", h.path.display()), _ => format!("Không tìm thấy {name}") };
            self.on(*n, 1, "name", message);
        }
    }

    /// Biến PHP chỉ được đọc mà không nơi nào trong file gán.
    fn php_vars(&mut self, all: &[Node<'t>]) {
        let text = self.eye.r.text;
        if ["include", "require", "extract(", "eval(", "$$", "compact(", "parse_str"].iter().any(|w| text.contains(w)) { return }
        let mut reads: HashMap<&str, Option<Vec<Node<'t>>>> = HashMap::new();
        for n in all.iter().filter(|n| n.kind() == "variable_name") {
            let p = self.parent(*n);
            let read = p.is_some_and(|p| match p.kind() {
                "binary_expression" | "return_statement" | "echo_statement" | "encapsed_string" | "unary_op_expression" | "member_call_expression" => true,
                "member_access_expression" => self.above(p).next().is_none_or(|q| q.kind() != "assignment_expression"),
                _ => false,
            });
            let inside = self.above(*n).any(|a| matches!(a.kind(), "function_definition" | "method_declaration"));
            let e = reads.entry(self.t(*n)).or_insert(Some(vec![]));
            if read && inside { if let Some(v) = e { v.push(*n) } } else { *e = None }
        }
        for (name, v) in reads {
            if matches!(name, "$this" | "$GLOBALS" | "$_GET" | "$_POST" | "$_SERVER" | "$_SESSION" | "$_COOKIE" | "$_FILES" | "$_ENV" | "$_REQUEST" | "$argv" | "$argc" | "$php_errormsg" | "$http_response_header") { continue }
            for n in v.into_iter().flatten() { self.on(n, 1, "name", format!("Biến {name} chưa được gán")) }
        }
    }

    // ---- Import ----

    fn imports(&mut self, all: &[Node<'t>]) {
        let here = self.eye.here.clone();
        let rel = self.eye.rel.clone();
        let dir = rel.parent().unwrap_or(Path::new("")).to_path_buf();
        let root = self.eye.r.index.root.clone();
        let find = |c: &Self, module: &str, name: &str| {
            let kinds = ["import_statement", "import_from_statement", "export_statement", "use_declaration", "import_declaration"];
            all.iter().filter(|n| kinds.contains(&n.kind()) && c.t(**n).contains(module)).find_map(|n| {
                let mut hit = None;
                each(*n, &mut |x| { if x.child_count() == 0 && hit.is_none() && c.t(x) == name { hit = Some(x) } true });
                hit
            })
        };
        let mut done = HashSet::new();
        for i in &here.imports {
            self.eye.budget.set(3000);
            let m = &*i.module;
            let files = match self.eye.fam {
                "js" => {
                    if !m.starts_with('.') { continue }
                    let v = self.eye.module(m, &rel);
                    if v.is_empty() {
                        let bare = m.split(['?', '#']).next().unwrap_or(m);
                        let p = root.join(symbols::normal(&dir.join(bare)));
                        let there = p.exists() || [".json", ".node", ".css", ".scss", ".mts", ".cts", ".d.mts", ".d.cts", ".astro", ".mdx", ".graphql", ".wasm"].iter().any(|e| PathBuf::from(format!("{}{e}", p.display())).exists()) || p.with_extension("ts").exists() || p.with_extension("d.ts").exists() || p.with_extension("tsx").exists() || p.with_extension("mts").exists();
                        // File do công cụ sinh ra: có thể chưa sinh.
                        let made = ["generated", "+types", ".gen", "dist", "build", "/out", "_gen", "pkg/"].iter().any(|w| m.contains(w)) || m.contains('*');
                        if !there && !made && done.insert(i.module.clone()) {
                            let at = all.iter().find(|n| n.kind() == "string" && self.t(**n).trim_matches(['"', '\'', '`']) == m).copied();
                            if let Some(n) = at { self.on(n, 1, "import", format!("Không tìm thấy file {m}")) }
                        }
                        continue;
                    }
                    v
                }
                "python" => {
                    if !m.starts_with('.') { continue }
                    let v = self.eye.module(m, &rel);
                    if v.is_empty() {
                        let dots = m.len() - m.trim_start_matches('.').len();
                        let base = (1..dots).fold(root.join(&dir), |mut d, _| { d.pop(); d });
                        let p = base.join(m[dots..].replace('.', "/"));
                        let near = p.parent().map(|d| std::fs::read_dir(d).into_iter().flatten().flatten().any(|f| f.path().file_stem().is_some_and(|s| p.file_name().is_some_and(|n| s.to_string_lossy().split('.').next() == n.to_str())))).unwrap_or(false);
                        let guarded = all.iter().any(|n| n.kind() == "import_from_statement" && field(*n, "module_name").is_some_and(|x| self.t(x) == m) && self.above(*n).any(|a| matches!(a.kind(), "try_statement" | "if_statement")));
                        if !p.exists() && !near && !guarded && done.insert(i.module.clone()) {
                            let at = all.iter().find(|n| n.kind() == "relative_import" && self.t(**n) == m).copied();
                            if let Some(n) = at { self.on(n, 1, "import", format!("Không tìm thấy module {m}")) }
                        }
                        continue;
                    }
                    v
                }
                "rust" => { if !(m.starts_with("crate") || m.starts_with("super")) || m.contains("super") { continue } self.eye.module(m, &rel) }
                "jvm" if self.eye.r.language == "java" => self.eye.module(m, &rel),
                _ => return,
            };
            // Tên không hề xuất hiện trong module đích thì chắc chắn không được xuất ra.
            if files.is_empty() || matches!(&*i.item, "" | "*" | "default") || files.iter().any(|f| f.0 == rel) { continue }
            if self.eye.fam == "rust" && files.iter().any(|f| !Path::new(m.rsplit("::").next().unwrap_or("")).file_name().is_some_and(|n| f.0.with_extension("").ends_with(n) || f.0.parent().is_some_and(|d| d.ends_with(n))) && m != "crate") { continue }
            let texts: Vec<_> = files.iter().map(|f| if f.0.is_absolute() { std::fs::read_to_string(&f.0).unwrap_or_default().into() } else { self.eye.text(&f.0) }).collect();
            if texts.iter().any(|t| t.is_empty() || words_in(t, &i.item) || ["export *", "module.exports", "import *", "__getattr__", "globals()", "macro_rules!", "::*", "include!"].iter().any(|w| t.contains(w)) || t.contains("!{") || t.contains("! {")) { continue }
            if self.eye.fam == "jvm" && files.iter().any(|f| f.1.symbols.iter().any(|s| *s.name == *i.item)) { continue }
            if self.eye.fam == "python" && (!self.eye.module(&format!("{}{}{}", m, if m.ends_with('.') { "" } else { "." }, i.item), &rel).is_empty() || files.iter().any(|f| root.join(&f.0).with_file_name(&*i.item).exists())) { continue }
            if self.eye.fam == "rust" && !self.eye.module(&format!("{m}::{}", i.item), &rel).is_empty() { continue }
            if let Some(n) = find(self, m, &i.item) { let (item, file) = (&i.item, files[0].0.display()); self.on(n, 1, "import", format!("Không có {item} trong {file}")) }
        }
    }

    /// Import và biến khai báo mà không dùng.
    fn unused(&mut self, root: Node<'t>, broken: bool) {
        let (fam, language, text) = (self.eye.fam, self.eye.r.language, self.eye.r.text);
        if broken { return }
        let once = |name: &str| super::words(text, name).take(2).count() == 1;
        let init = self.eye.rel.file_name().is_some_and(|n| n == "__init__.py");
        if matches!(language, "typescript" | "tsx" | "javascript" | "go" | "java" | "php" | "kotlin") || language == "python" && !init {
            let here = self.eye.here.clone();
            for i in here.imports.iter().filter(|i| !matches!(&*i.name, "*" | "." | "_" | "C" | "React" | "h")) {
                let name = i.name.split('.').next().unwrap_or(&i.name);
                // `import a.b` chỉ dùng qua `a`; `from __future__` có tác dụng riêng.
                if &*i.module == "__future__" || i.name.contains('.') { continue }
                let used = if fam == "go" { !super::words(text, name).any(|at| text[at + name.len()..].starts_with('.')) } else { once(name) };
                let quoted = fam == "go" && super::words(text, name).any(|at| text[at + name.len()..].starts_with("."));
                if !used || quoted { continue }
                let mut at = None;
                each(root, &mut |n| {
                    let import = matches!(n.kind(), "import_statement" | "import_from_statement" | "import_declaration" | "import_spec" | "namespace_use_declaration" | "import_header");
                    if import && at.is_none() {
                        let t = self.t(n);
                        if fam == "go" { if n.kind() == "import_spec" && (field(n, "name").is_some_and(|x| self.t(x) == name) || field(n, "name").is_none() && field(n, "path").is_some_and(|x| self.t(x).trim_matches('"') == &*i.module)) { at = Some(n) } }
                        else if super::words(t, name).next().is_some() && !self.above(n).any(|a| matches!(a.kind(), "try_statement" | "if_statement" | "function_definition")) && !t.contains("noqa") { each(n, &mut |x| { if x.child_count() == 0 && self.t(x) == name { at = Some(x) } true }) }
                    }
                    !import || fam == "go"
                });
                let Some(n) = at else { continue };
                let noqa = text[n.start_byte()..].lines().next().is_some_and(|l| l.contains("noqa") || l.contains("eslint-disable"));
                if noqa { continue }
                // Go: tên gói có thể khác tên thư mục, chỉ chắc khi đọc được gói, đặt bí danh, hoặc là thư viện
                // chuẩn (máy chưa cài Go thì không có mã nguồn để đọc).
                let known = field(n, "name").is_some() || STD.split_whitespace().any(|s| Some(s) == i.module.split('/').next());
                if fam == "go" && !known && !self.eye.module(&i.module, &self.eye.rel).iter().any(|f| *f.1.package == *name) { continue }
                self.on(n, if fam == "go" { 1 } else { 4 }, "unused", format!("{name} được import nhưng không dùng"));
            }
        }
        if !matches!(language, "typescript" | "tsx" | "javascript" | "go" | "java" | "python" | "rust" | "csharp" | "php") { return }
        for l in crate::locals::every(root, &self.eye.source, fam) {
            let name = l.name.trim_start_matches('$');
            if l.scope == 0 || l.function || name.starts_with('_') || !once(name) { continue }
            let Some(n) = root.descendant_for_byte_range(l.at, l.at + l.name.len()) else { continue };
            let mut skip = false;
            for a in self.above(n) {
                let k = a.kind();
                if k.contains("param") || k.contains("closure") || k.contains("lambda") || k == "arrow_function" || k.contains("class") || k.contains("struct") || matches!(k, "object_pattern" | "macro_definition" | "enum_item" | "internal_module" | "ambient_declaration" | "field_declaration" | "trait_item" | "impl_item") && !matches!(k, "impl_item") { skip = true }
                if k == "block" && self.parent(a).is_some_and(|p| p.kind() == "class_definition") { skip = true }
                if matches!(k, "block" | "statement_block" | "compound_statement" | "function_item" | "function_declaration" | "function_definition" | "method_definition") || skip { break }
            }
            let declares = self.above(n).take(4).any(|a| matches!(a.kind(), "let_declaration" | "short_var_declaration" | "variable_declarator" | "var_spec" | "assignment" | "assignment_expression" | "local_variable_declaration"));
            if skip || !declares || (fam == "go" && self.above(n).any(|a| a.kind() == "const_spec")) { continue }
            self.on(n, if fam == "go" { 1 } else { 4 }, "unused", format!("{name} được khai báo nhưng không dùng"));
        }
    }

    // ---- Dòng chảy ----

    fn flow(&mut self, all: &[Node<'t>]) {
        let fam = self.eye.fam;
        for n in all {
            match (fam, n.kind()) {
                (_, "return_statement" | "throw_statement" | "raise_statement") if matches!(fam, "js" | "go" | "python" | "jvm" | "php" | "csharp") => {
                    if self.parent(*n).is_none_or(|p| !matches!(p.kind(), "statement_block" | "block" | "compound_statement" | "statement_list")) { continue }
                    let mut next = n.next_named_sibling();
                    while let Some(x) = next && (x.kind().contains("comment") || matches!(x.kind(), "empty_statement" | "text_interpolation")) { next = x.next_named_sibling() }
                    if let Some(x) = next && !x.kind().contains("function") && !x.kind().contains("class") && !matches!(x.kind(), "labeled_statement" | "interface_declaration" | "type_alias_declaration" | "case_statement" | "local_function_statement") && !self.t(x).starts_with("var ") {
                        self.on(x, 4, "unreachable", "Đoạn này không bao giờ chạy tới".into());
                    }
                }
                ("js", "await_expression") => {
                    let f = self.above(*n).find(|a| matches!(a.kind(), "arrow_function" | "function_declaration" | "function_expression" | "method_definition" | "generator_function" | "generator_function_declaration" | "class_static_block"));
                    if let Some(f) = f && !kids(f).iter().any(|k| k.kind() == "async") && !self.above(*n).take_while(|a| a.id() != f.id()).any(|a| a.kind() == "formal_parameters") { let a = n.child(0).unwrap_or(*n); self.on(a, 1, "await", "await chỉ dùng được trong hàm async".into()) }
                }
                ("python", "await") => {
                    let f = self.above(*n).find(|a| matches!(a.kind(), "function_definition" | "lambda"));
                    if let Some(f) = f && f.kind() == "function_definition" && !self.t(f).starts_with("async") { let a = n.child(0).unwrap_or(*n); self.on(a, 1, "await", "await chỉ dùng được trong hàm async".into()) }
                }
                ("js", "assignment_expression" | "augmented_assignment_expression" | "update_expression") => {
                    let Some(l) = field(*n, "left").or(field(*n, "argument")).filter(|l| l.kind() == "identifier") else { continue };
                    let name = self.t(l);
                    self.eye.look(l.end_byte());
                    let Some(at) = self.eye.locals.iter().rev().find(|x| x.name == name).map(|x| x.at) else { continue };
                    let Some(d) = self.parent(*n).map(|_| at).and_then(|at| self.root().descendant_for_byte_range(at, at + name.len())) else { continue };
                    let fixed = self.above(d).find(|a| matches!(a.kind(), "lexical_declaration" | "variable_declaration" | "formal_parameters" | "for_in_statement" | "statement_block" | "program" | "arrow_function" | "catch_clause")).is_some_and(|a| a.kind() == "lexical_declaration" && self.t(a).starts_with("const"));
                    if fixed { self.on(l, 1, "const", format!("{name} là hằng, không gán lại được")) }
                }
                _ => {}
            }
        }
    }

    fn root(&self) -> Node<'_> {
        self.eye.tree.as_ref().unwrap().root_node()
    }

    // ---- Kiểu ----

    fn types(&mut self, all: &[Node<'t>]) {
        let (fam, language) = (self.eye.fam, self.eye.r.language);
        if !matches!(language, "typescript" | "tsx" | "go" | "rust" | "java" | "python" | "csharp" | "php") { return }
        if self.eye.rel.to_str().is_some_and(|p| p.ends_with(".d.ts")) { return }
        let mut work = 0;
        for n in all {
            // Giữ cho một lượt kiểm luôn nhanh, kể cả file rất dài.
            if work > 4000 { break }
            let k = n.kind();
            let member = match (fam, k) {
                ("js", "member_expression") => field(*n, "object").zip(field(*n, "property")),
                ("go", "selector_expression") => field(*n, "operand").zip(field(*n, "field")),
                ("rust", "field_expression") => field(*n, "value").zip(field(*n, "field")),
                ("python", "attribute") => field(*n, "object").zip(field(*n, "attribute")),
                ("jvm", "field_access") => field(*n, "object").zip(field(*n, "field")),
                ("jvm", "method_invocation") => field(*n, "object").zip(field(*n, "name")),
                ("php", "member_access_expression" | "member_call_expression") => field(*n, "object").zip(field(*n, "name")),
                ("csharp", "member_access_expression") => field(*n, "expression").zip(field(*n, "name")),
                _ => None,
            };
            if let Some((o, x)) = member { work += 1; self.member(*n, o, x) }
            if matches!(k, "call_expression" | "call" | "method_invocation" | "function_call_expression" | "invocation_expression" | "member_call_expression") { work += 1; self.arity(*n) }
            if fam == "rust" && k == "struct_expression" { self.fields(*n) }
            if matches!((fam, k), ("rust", "impl_item") | ("js", "class_declaration") | ("jvm", "class_declaration")) { self.duties(*n) }
        }
    }

    /// Kiểu viết trần, không kèm tham số kiểu hay phép hợp.
    fn plain(&self, ty: &str, from: &Path) -> Option<Ty> {
        let mut s = ty.trim().trim_matches(['"', '\'']).trim();
        loop {
            let b = s;
            for p in ["&", "*", "mut ", "final ", "readonly ", "?", "dyn "] { s = s.strip_prefix(p).unwrap_or(s).trim_start() }
            if s.starts_with('\'') && let Some((_, r)) = s.split_once(' ') { s = r }
            if s == b { break }
        }
        if self.eye.fam == "csharp" { s = s.trim_end_matches('?') }
        let s = if s == "Self" { &*self.eye.class } else { s };
        (!s.is_empty() && s.chars().all(|c| word(c) || matches!(c, '.' | ':' | '\\'))).then(|| Ty::Named(s.to_string(), from.into()))
    }

    /// Kiểu ghi ở nơi khai báo của trường hoặc hàm.
    fn stated(&self, h: &Hit) -> Option<Ty> {
        if h.sym.ty.starts_with('=') { return None }
        let own = matches!(h.sym.ty.rsplit([' ', '&']).next(), Some("Self" | "static" | "self" | "this"));
        self.plain(if own { &h.sym.parent } else { &h.sym.ty }, &h.path)
    }

    /// Lớp đang viết, đọc từ cây cú pháp: lớp lồng trong hàm không có trong chỉ mục.
    fn holder(&self, n: Node<'t>) -> Option<String> {
        let c = self.above(n).find(|a| matches!(a.kind(), "impl_item" | "trait_item" | "class_declaration" | "class_definition" | "abstract_class_declaration" | "class" | "class_body" | "interface_declaration" | "struct_declaration" | "record_declaration" | "enum_declaration" | "object_creation_expression"))?;
        let c = if c.kind() == "class_body" { self.parent(c)? } else { c };
        let name = field(c, if c.kind() == "impl_item" { "type" } else { "name" })?;
        Some(bare(self.t(name)).to_string())
    }

    /// Kiểu của một biểu thức, chỉ khi mã nguồn ghi rõ nó: tham số có kiểu, `this`, `new X()`,
    /// trường và hàm có khai kiểu. Suy đoán thì đủ cho nhắc lệnh, không đủ để báo lỗi.
    fn firm(&mut self, o: Node<'t>, depth: u32) -> Option<Ty> {
        if depth == 0 { return None }
        let (fam, t, rel) = (self.eye.fam, self.t(o), self.eye.rel.clone());
        if t.len() > 400 { return None }
        match o.kind() {
            "parenthesized_expression" | "non_null_expression" => return self.firm(o.named_child(0)?, depth - 1),
            "member_expression" | "selector_expression" | "field_expression" | "attribute" | "field_access" | "member_access_expression" => {
                let inner = field(o, "object").or(field(o, "operand")).or(field(o, "value")).or(field(o, "expression"))?;
                let x = field(o, "property").or(field(o, "field")).or(field(o, "attribute")).or(field(o, "name"))?;
                let ty = self.firm(inner, depth - 1)?;
                if !self.whole(&ty) { return None }
                let name = self.t(x);
                let h = self.eye.members(&ty).into_iter().find(|h| *h.sym.name == *name && h.sym.kind == Kind::Field)?;
                return self.stated(&h);
            }
            "call_expression" | "call" | "method_invocation" | "function_call_expression" | "invocation_expression" => {
                if fam == "js" || fam == "python" && self.parent(o).is_some_and(|p| p.kind() == "await") { return None }
                let h = self.target(field(o, "function").or(field(o, "name"))?, depth - 1)?;
                return self.stated(&h);
            }
            _ => {}
        }
        if o.child_count() > 1 { return None }
        self.eye.look(o.end_byte());
        if t == "$this" || t == "this" && matches!(fam, "js" | "jvm" | "csharp") || t == "self" && matches!(fam, "rust" | "python") {
            // `this` trong hàm thường là đối tượng khác.
            let holder = self.above(o).find(|a| matches!(a.kind(), "function_declaration" | "function_expression" | "method_definition" | "function_definition" | "generator_function" | "class_static_block" | "object" | "decorator"));
            if fam == "js" && !holder.is_some_and(|h| h.kind() == "method_definition" && self.parent(h).is_some_and(|p| p.kind() == "class_body")) { return None }
            if fam == "python" && !holder.is_some_and(|h| h.kind() == "function_definition" && self.above(h).take(3).any(|p| p.kind() == "class_definition")) { return None }
            return self.plain(&self.holder(o).filter(|c| *c == self.eye.class)?, &rel);
        }
        if !matches!(o.kind(), "identifier" | "variable_name") { return None }
        let mine: Vec<&Local> = self.eye.locals.iter().filter(|l| l.name == t).collect();
        if let Some(l) = mine.last() {
            // Python, PHP gán lại một biến bằng thứ khác kiểu là chuyện thường.
            if matches!(fam, "python" | "php") && mine.iter().any(|x| x.of != l.of) { return None }
            return match &l.of {
                Of::Type(ty) => self.plain(ty, &rel),
                Of::Expr(e) => {
                    let e = e.trim();
                    let e = if fam == "go" { e.strip_prefix('&').unwrap_or(e) } else if matches!(fam, "go" | "rust" | "python") { e } else { e.strip_prefix("new ")? };
                    let i = e.find(if matches!(fam, "go" | "rust") { '{' } else { '(' })?;
                    if close(&e[i..])? + i + 1 != e.len() { return None }
                    let ty = self.plain(&e[..i], &rel)?;
                    if fam == "python" && !self.whole(&ty) { return None }
                    Some(ty)
                }
                _ => None,
            };
        }
        match self.eye.named(t, &self.eye.ctx())? {
            Ok(h) if matches!(h.sym.kind, Kind::Var | Kind::Const) && !h.sym.ty.starts_with('=') => self.plain(&h.sym.ty, &h.path),
            Err(m) => Some(m),
            _ => None,
        }
    }

    /// Chỉ mục Rust gom `impl` theo tên, nên kiểu trùng tên ở hai module thì không phân biệt được.
    fn single(&self, name: &str) -> bool {
        self.eye.all(name).filter(|(_, s)| s.kind.is_type() || s.kind == Kind::Variant).count() == 1
    }

    /// Biết trọn vẹn thành viên của kiểu này.
    fn whole(&self, t: &Ty) -> bool {
        if self.eye.fam != "rust" { return self.eye.known(t) }
        // Rust: trait chỉ thêm hàm, không thêm trường, trừ `Deref`.
        let Ty::Named(s, p) = t else { return false };
        let Some(h) = self.eye.def(s, p).filter(|h| h.sym.kind == Kind::Class && !h.path.is_absolute()) else { return false };
        self.single(&h.sym.name) && !self.eye.files.iter().any(|(_, f)| f.bases.iter().any(|b| b.0 == h.sym.name && b.1.starts_with("Deref")))
    }

    /// Hàm được gọi, khi vế trước nó có kiểu ghi rõ.
    fn target(&mut self, f: Node<'t>, depth: u32) -> Option<Hit> {
        if let Some(o) = field(f, "object").or(field(f, "operand")).or(field(f, "value")).or(field(f, "expression")) {
            let x = field(f, "property").or(field(f, "field")).or(field(f, "attribute")).or(field(f, "name"))?;
            let name = self.t(x);
            return match self.firm(o, depth)? {
                Ty::Module(_, _, files) => self.eye.exported(&files, name, 4),
                ty => { if !self.whole(&ty) { return None } self.eye.members(&ty).into_iter().find(|h| *h.sym.name == *name) }
            };
        }
        if self.t(f).contains("::<") { return None }
        if f.child_count() != 0 && !matches!(f.kind(), "scoped_identifier" | "name" | "qualified_name") { return None }
        self.eye.look(f.end_byte());
        let end = f.end_byte();
        let from = self.eye.r.text[..end].char_indices().rev().take_while(|(_, c)| word(*c)).last().map(|x| x.0)?;
        let a = self.eye.at(from, end);
        a.hits.into_iter().next().filter(|_| a.sure)
    }

    fn member(&mut self, n: Node<'t>, o: Node<'t>, x: Node<'t>) {
        if x.child_count() != 0 { return }
        let (fam, name) = (self.eye.fam, self.t(x));
        if name.is_empty() || name.starts_with(['_', '#']) || name.starts_with(|c: char| c.is_ascii_digit()) { return }
        let Some(ty) = self.firm(o, 8) else { return };
        let call = self.parent(n).is_some_and(|p| matches!(p.kind(), "call_expression" | "invocation_expression" | "call") && p.child(0).is_some_and(|c| c.id() == n.id())) || matches!(n.kind(), "method_invocation" | "member_call_expression");
        let Ty::Named(s, _) = &ty else {
            let Ty::Module(m, _, files) = &ty else { return };
            // Gói Go: tên không xuất hiện ở file nào của gói thì chắc chắn sai.
            if fam != "go" || files.is_empty() || !name.starts_with(char::is_uppercase) || self.eye.exported(files, name, 1).is_some() { return }
            let dir = files[0].0.parent().map(|d| if d.is_absolute() { d.to_path_buf() } else { self.eye.r.index.root.join(d) }).unwrap_or_default();
            let any = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "go")).any(|p| std::fs::read_to_string(p).is_ok_and(|t| words_in(&t, name)));
            if !any { let m = m.clone(); self.on(x, 1, "member", format!("Gói {m} không có {name}")) }
            return;
        };
        if !self.whole(&ty) || self.eye.members(&ty).iter().any(|h| *h.sym.name == *name) { return }
        if fam == "rust" && call || OBJECT.split(' ').any(|m| m == name) { return }
        let (c, p) = self.eye.alias(&peel(s), &self.eye.rel);
        let Some(h) = self.eye.def(&c, &p) else { return };
        // Lớp con có tên này: có thể đã thu hẹp kiểu bằng `instanceof`.
        let own = h.sym.name.clone();
        let below: Vec<Arc<str>> = self.eye.files.iter().flat_map(|(_, f)| f.bases.iter().filter(|b| b.1 == own || self.eye.fam == "go" && bare(&b.1) == &*own).map(|b| b.0.clone())).collect();
        if below.iter().any(|b| self.eye.all(name).any(|(_, s)| s.parent == *b)) { return }
        // Python gán thêm trường ở bất cứ đâu, và lớp trộn dùng trường của lớp khác.
        if fam == "python" && (self.eye.r.text.contains(&format!(".{name} = ")) || self.eye.all(name).next().is_some()) { return }
        // Tên có trong chính phần khai báo của lớp, theo một cách chỉ mục không đọc được.
        let text = self.eye.text(&h.path);
        let top = h.sym.line.saturating_sub(4);
        let body: String = text.lines().skip(top as usize).take((h.sym.end + 1 - top) as usize).collect::<Vec<_>>().join("\n");
        if body.contains("[key") || body.contains("]:") && fam == "js" || ["__getattr__", "setattr", "__dict__", "__get", "__call", "dynamic", "@Data", "@Getter", "lombok", "@dataclass_transform", "NamedTuple"].iter().any(|w| body.contains(w)) { return }
        let inside = h.path == self.eye.rel && (self.eye.line(n.start_byte()) >= h.sym.line && self.eye.line(n.start_byte()) <= h.sym.end);
        if !inside && words_in(&body, name) || inside && fam != "rust" && super::words(&body, name).count() > 1 { return }
        // Phương thức mở rộng, trait, mixin.
        if !matches!(fam, "js" | "go" | "rust") && self.eye.all(name).any(|(_, s)| s.kind.callable()) { return }
        self.on(x, 1, "member", format!("{own} không có {name}"));
    }

    fn arity(&mut self, call: Node<'t>) {
        let fam = self.eye.fam;
        if self.eye.r.language == "javascript" { return }
        let Some(args) = field(call, "arguments").or_else(|| kids(call).into_iter().find(|k| k.kind() == "argument_list")) else { return };
        if args.kind() == "template_string" { return }
        let list: Vec<_> = kids(args).into_iter().filter(|k| k.is_named() && !k.kind().contains("comment")).collect();
        if list.iter().any(|a| { let t = self.t(*a); a.kind().contains("spread") || a.kind().contains("splat") || a.kind() == "variadic_argument" || t.starts_with("...") || t.starts_with('*') || t.ends_with("...") || a.kind() == "generator_expression" || a.kind() == "attribute_item" }) { return }
        let Some(f) = field(call, "function").or(field(call, "name")) else { return };
        if self.t(f).len() > 300 || fam == "go" && list.len() == 1 && list[0].kind() == "call_expression" { return }
        // Java để đối tượng ngay trên lời gọi.
        let f = if field(call, "object").is_some() { call } else { f };
        let Some(h) = self.target(f, 8).filter(|h| matches!(h.sym.kind, Kind::Function | Kind::Method) && h.sym.line != u32::MAX && !h.path.is_absolute()) else { return };
        let end = field(call, "name").unwrap_or(f).end_byte();
        let from = self.eye.r.text[..end].char_indices().rev().take_while(|(_, c)| word(*c)).last().map_or(end, |x| x.0);
        // Hàm khai báo trong thân hàm khác không có trong chỉ mục.
        let same: Vec<Hit> = match self.eye.get(&h.path) {
            Some((p, f)) => f.symbols.iter().filter(|s| s.name == h.sym.name && s.parent == h.sym.parent).map(|s| Hit { path: p.clone(), sym: s.clone() }).collect(),
            None => return,
        };
        let method = !h.sym.parent.is_empty();
        if same.is_empty() { return }
        // Python: tên có thể bị thay bằng bản khác, hoặc hai module cùng tên ở hai thư mục.
        if fam == "python" && !method && (self.eye.context(&h.path).file.imports.iter().any(|i| i.name == h.sym.name) || self.eye.text(&h.path).contains(&format!("{} = ", h.sym.name)) || h.path != self.eye.rel && self.eye.files.iter().filter(|(p, _)| p.file_name() == h.path.file_name()).count() > 1) { return }
        // Trait và `impl` khác cũng có thể có hàm cùng tên.
        if fam == "rust" && (self.eye.all(&h.sym.name).filter(|(p, s)| if method { s.parent == h.sym.parent } else { **p == h.path || s.parent.is_empty() }).count() > 1 || method && !self.single(&h.sym.parent)) { return }
        let has = |s: &str, w: &str| words_in(s, w);
        let mut want: Vec<(usize, usize)> = vec![];
        for s in &same {
            let (params, _) = self.eye.describe(s);
            let Some(p) = params.strip_prefix('(').and_then(|p| p.strip_suffix(')')) else { return };
            // Hàm trang trí có thể đổi chữ ký.
            let src = self.eye.text(&s.path);
            let before: Vec<&str> = src.lines().skip(s.sym.line.saturating_sub(6) as usize).take(s.sym.line.min(6) as usize).collect();
            let line = src.lines().nth(s.sym.line as usize).unwrap_or("");
            let mut decorated = before.iter().rev().take_while(|l| { let l = l.trim(); l.starts_with('@') || l.starts_with(')') || l.is_empty() || l.starts_with('#') }).filter(|l| l.trim().starts_with('@'));
            if fam == "python" && decorated.clone().next().is_some() && !decorated.all(|l| matches!(l.trim(), "@staticmethod" | "@classmethod" | "@override" | "@abstractmethod")) { return }
            let fixed = before.iter().any(|l| l.trim() == "@staticmethod");
            let p = p.trim().trim_end_matches(',');
            let mut all: Vec<&str> = if p.is_empty() { vec![] } else { split_top(p, ',').into_iter().map(str::trim).filter(|x| !x.is_empty() && !x.starts_with("//") && !x.starts_with("#[")).collect() };
            if p.contains("//") || p.contains("/*") || p.contains("#[") || p.contains(" # ") { return }
            match fam {
                "python" => { if method && !fixed {
                        // `describe` đã bỏ `self` khi còn tham số khác.
                        let raw = src.lines().skip(s.sym.line as usize).take(3).collect::<Vec<_>>().join(" ");
                        let me = raw.split_once('(').map_or("", |x| x.1).split([',', ')', ':']).next().unwrap_or("").trim();
                        if all.first() == Some(&me) && (me != "self" || all.len() == 1) { all.remove(0); }
                    } if all.iter().any(|x| x.starts_with('*')) { return } }
                "js" => { if all.first().is_some_and(|x| x.starts_with("this:")) { all.remove(0); } if !line[..].contains(&format!("{}(", h.sym.name)) && !line.contains(&format!("{}<", h.sym.name)) && !line.contains("=> ") && !line.contains("= (") && !line.contains("= async") { return } }
                "rust" => {
                    let own = src.lines().skip(s.sym.line as usize).take(8).collect::<Vec<_>>().join(" ");
                    let own = own.split_once('(').map_or("", |x| x.1);
                    let me = own.trim_start().trim_start_matches(['&', ' ']).trim_start_matches("mut ");
                    let takes = me.starts_with("self") || own.trim_start().starts_with("&'") && own.contains(" self");
                    if all.first().is_some_and(|x| has(x, "self") && !x.contains("self::")) { all.remove(0); }
                    // `Kiểu::hàm(giá_trị)` truyền cả self.
                    if takes && f.kind() != "field_expression" { return }
                }
                "csharp" if line.contains("this ") || p.contains("this ") => return,
                _ => {}
            }
            let many = all.iter().any(|x| x.contains("...") || x.starts_with("params ") || x.contains("vararg "));
            let free = all.iter().filter(|x| match fam { "js" => x.split(':').next().is_some_and(|n| n.trim_end().ends_with('?')) || x.contains(" = ") || x.contains("undefined") || x.contains("void"), "python" | "php" | "csharp" => x.contains('='), _ => false } || x.contains("...")).count();
            want.push((all.len() - free, if many { usize::MAX } else { all.len() }));
        }
        let n = list.len();
        // Lớp cha hoặc nạp chồng ở lớp khác nhận số tham số khác.
        if want.iter().any(|(a, b)| (*a..=*b).contains(&n)) { return }
        if method && fam != "go" && fam != "rust" && self.eye.all(&h.sym.name).filter(|(_, s)| !s.parent.is_empty()).count() > same.len() { return }
        let (least, most) = (want.iter().map(|w| w.0).min().unwrap_or(0), want.iter().map(|w| w.1).max().unwrap_or(0));
        let name = &h.sym.name;
        let need = if most == usize::MAX { format!("{least}+") } else if least == most { least.to_string() } else { format!("{least}-{most}") };
        self.say(from, end, 1, "args", format!("{name} cần {need} tham số, đang truyền {n}"));
    }

    /// Tên có thể đến từ một thư viện ngoài qua `use x::*`.
    fn glob(&self, h: &Hit) -> bool {
        h.path != self.eye.rel && !self.eye.here.imports.iter().any(|i| i.name == h.sym.name) && self.eye.here.imports.iter().any(|i| &*i.name == "*" && self.eye.module(&i.module, &self.eye.rel).is_empty())
    }

    /// Rust: thiếu trường khi dựng struct.
    fn fields(&mut self, n: Node<'t>) {
        let (Some(t), Some(body)) = (field(n, "name"), field(n, "body")) else { return };
        if self.above(n).any(|a| a.kind() == "macro_definition") || kids(body).iter().any(|k| k.kind() == "base_field_initializer" || k.kind() == "attribute_item") { return }
        let name = self.t(t);
        self.eye.look(n.start_byte());
        let h = if name == "Self" { self.eye.def(&self.eye.class, &self.eye.rel) } else {
            let end = t.start_byte() + name.split('<').next().unwrap_or(name).trim_end_matches("::").len();
            let from = self.eye.r.text[..end].char_indices().rev().take_while(|(_, c)| word(*c)).last().map_or(end, |x| x.0);
            let a = self.eye.at(from, end);
            a.hits.into_iter().next().filter(|_| a.sure)
        };
        let Some(h) = h.filter(|h| h.sym.kind == Kind::Class && !h.path.is_absolute()) else { return };
        // Cùng tên ở nhiều nơi, hoặc biến thể enum: không chắc là struct nào.
        if !self.single(&h.sym.name) || self.glob(&h) { return }
        let src = self.eye.text(&h.path);
        let def: String = src.lines().skip(h.sym.line as usize).take((h.sym.end - h.sym.line + 1) as usize).collect::<Vec<_>>().join("\n");
        if def.contains("#[cfg") || def.contains("..") { return }
        let want: Vec<Arc<str>> = self.eye.get(&h.path).map(|(_, f)| f.symbols.iter().filter(|s| s.parent == h.sym.name && s.kind == Kind::Field).map(|s| s.name.clone()).collect()).unwrap_or_default();
        let have: Vec<&str> = kids(body).into_iter().filter_map(|k| match k.kind() { "field_initializer" => field(k, "field").or_else(|| k.named_child(0)), "shorthand_field_initializer" => k.named_child(0), _ => None }).map(|k| self.t(k)).collect();
        if want.is_empty() { return }
        let miss: Vec<&str> = want.iter().filter(|w| !have.contains(&&***w)).map(|w| &**w).collect();
        if !miss.is_empty() { let (own, miss) = (&h.sym.name, miss.join(", ")); self.on(t, 1, "fields", format!("{own} còn thiếu trường {miss}")) }
        for x in have { if !want.iter().any(|w| **w == *x) { let own = h.sym.name.clone(); if let Some(k) = kids(body).into_iter().filter_map(|k| k.named_child(0)).find(|k| self.t(*k) == x) { self.on(k, 1, "member", format!("{own} không có {x}")) } } }
    }

    /// Lớp nhận một interface trong dự án mà chưa viết đủ hàm.
    fn duties(&mut self, n: Node<'t>) {
        let fam = self.eye.fam;
        let (own, faces, at): (String, Vec<String>, Node) = match fam {
            "rust" => {
                let (Some(t), Some(ty)) = (field(n, "trait"), field(n, "type")) else { return };
                (self.t(ty).into(), vec![self.t(t).into()], t)
            }
            _ => {
                let Some(x) = field(n, "name") else { return };
                let own = self.t(x).to_string();
                let head = &self.eye.r.text[n.start_byte()..field(n, "body").map_or(n.end_byte(), |b| b.start_byte())];
                let Some((_, list)) = head.split_once(" implements ") else { return };
                // Lớp cha có thể đã viết sẵn.
                if words_in(head, "extends") || words_in(head, "abstract") { return }
                (own, split_top(list, ',').into_iter().map(|s| s.trim().to_string()).collect(), x)
            }
        };
        let have: HashSet<&str> = field(n, "body").map(kids).unwrap_or_default().into_iter().flat_map(|k| { let mut v = vec![]; let name = field(k, "name").or(field(k, "property")); v.extend(name.map(|x| self.t(x))); if let Some(d) = field(k, "declarator") { v.extend(field(d, "name").map(|x| self.t(x))) } v }).collect();
        if field(n, "body").is_some_and(|b| kids(b).iter().any(|k| k.kind().contains("macro") || k.kind() == "expression_statement" || k.kind() == "attribute_item")) || self.t(n).contains("constructor(") { return }
        for face in faces {
            let name = bare(&face).to_string();
            self.eye.budget.set(3000);
            let Some(h) = self.eye.def(&face, &self.eye.rel).filter(|h| h.sym.kind == Kind::Interface && !h.path.is_absolute()) else { continue };
            if self.eye.global(&name, &self.eye.rel, |s| s.kind.is_type()).len() != 1 || !self.eye.known(&Ty::Named(name.clone(), h.path.clone())) { continue }
            let src = self.eye.text(&h.path);
            let lines: Vec<&str> = src.lines().collect();
            let body = lines.get(h.sym.line as usize..=(h.sym.end as usize).min(lines.len().saturating_sub(1))).map(|l| l.join("\n")).unwrap_or_default();
            if body.contains("#[cfg") || body.contains("macro") { continue }
            let miss: Vec<String> = self.eye.members(&Ty::Named(name.clone(), h.path.clone())).into_iter().filter(|m| (m.path == h.path || fam != "rust") && !have.contains(&*m.sym.name)).filter(|m| {
                let t = self.eye.text(&m.path);
                let s = t.lines().skip(m.sym.line as usize).take(30).collect::<Vec<_>>().join("\n");
                let Some(i) = s.find(&*m.sym.name) else { return false };
                let (head, tail) = (&s[..i], &s[i + m.sym.name.len()..]);
                match fam {
                    "rust" => *m.sym.parent == *name && m.sym.kind == Kind::Method && { let c = tail.find('(').and_then(|o| close(&tail[o..]).map(|c| o + c)).unwrap_or(0); tail[c..].find([';', '{']).is_some_and(|e| tail[c..].as_bytes()[e] == b';') && !head.contains("type ") },
                    "js" => !tail.trim_start().starts_with('?'),
                    _ => m.sym.kind == Kind::Method && !words_in(head, "default") && !words_in(head, "static") && !words_in(head, "private"),
                }
            }).map(|m| m.sym.name.to_string()).collect();
            if !miss.is_empty() { let miss = miss.join(", "); let own = bare(&own); self.on(at, 1, "duties", format!("{own} chưa viết {miss} của {name}")) }
        }
    }
}

/// File Rust gọi macro ở cấp ngoài cùng: có thể sinh ra tên mà cây cú pháp không cho thấy.
fn makes(text: &str) -> bool {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^(?:\w+::)*(\w+)!\s*[\[({]").unwrap());
    RE.captures_iter(text).any(|c| !matches!(&c[1], "thread_local" | "lazy_static" | "println" | "assert" | "assert_eq" | "vec" | "format" | "panic" | "write" | "debug_assert" | "eprintln" | "matches"))
}

fn words_in(text: &str, name: &str) -> bool {
    super::words(text, name).next().is_some()
}

/// Tên có sẵn khắp nơi trong dự án JS: thư viện chuẩn của TypeScript và các gói `@types`.
fn ambient(root: &Path, rel: &Path) -> Arc<HashSet<String>> {
    static ALL: Mutex<Vec<(PathBuf, Arc<HashSet<String>>)>> = Mutex::new(vec![]);
    let Some(m) = root.join(rel).ancestors().skip(1).take_while(|d| d.starts_with(root)).map(|d| d.join("node_modules")).find(|d| d.join("typescript/lib/lib.es5.d.ts").is_file()) else { return Arc::default() };
    if let Some(x) = ALL.lock().unwrap().iter().find(|x| x.0 == m) { return x.1.clone() }
    static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*(?:export\s+)?(?:declare\s+)?(?:abstract\s+)?(?:interface|type|var|let|const|function|class|namespace|module|enum)\s+([A-Za-z_$][\w$]*)").unwrap());
    let mut names = HashSet::new();
    let mut read = |p: &Path| if let Ok(t) = std::fs::read_to_string(p) && t.len() < 4 << 20 { names.extend(NAME.captures_iter(&t).map(|c| c[1].to_string())) };
    let list = |d: &Path| std::fs::read_dir(d).into_iter().flatten().flatten().map(|f| f.path()).collect::<Vec<_>>();
    let ends = |p: &Path| p.to_str().is_some_and(|s| s.ends_with(".d.ts"));
    for p in list(&m.join("typescript/lib")).into_iter().filter(|p| ends(p) && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("lib."))) { read(&p) }
    for d in list(&m.join("@types")) { for p in list(&d).into_iter().filter(|p| ends(p)) { read(&p) } }
    let out = Arc::new(names);
    let mut all = ALL.lock().unwrap();
    if all.len() > 20 { all.clear() }
    all.push((m, out.clone()));
    out
}

const OBJECT: &str = "toString hashCode equals getClass clone notify notifyAll wait finalize constructor hasOwnProperty isPrototypeOf valueOf toLocaleString propertyIsEnumerable prototype length name call apply bind values value ordinal compareTo describeConstable ToString Equals GetHashCode GetType mro";
const JS: &str = "undefined NaN Infinity globalThis arguments eval isFinite isNaN parseFloat parseInt decodeURI decodeURIComponent encodeURI encodeURIComponent escape unescape Object Function Boolean Symbol Error AggregateError EvalError RangeError ReferenceError SyntaxError TypeError URIError Number BigInt Math Date String RegExp Array Int8Array Uint8Array Uint8ClampedArray Int16Array Uint16Array Int32Array Uint32Array BigInt64Array BigUint64Array Float32Array Float64Array Map Set WeakMap WeakSet WeakRef FinalizationRegistry ArrayBuffer SharedArrayBuffer DataView Atomics JSON Promise Reflect Proxy Intl WebAssembly Iterator
 window self document navigator location history screen console alert confirm prompt fetch setTimeout clearTimeout setInterval clearInterval setImmediate clearImmediate queueMicrotask requestAnimationFrame cancelAnimationFrame requestIdleCallback cancelIdleCallback structuredClone atob btoa localStorage sessionStorage indexedDB caches crypto performance event name parent top frames opener origin innerWidth innerHeight outerWidth outerHeight scrollX scrollY pageXOffset pageYOffset devicePixelRatio matchMedia getComputedStyle getSelection scrollTo scrollBy scroll postMessage addEventListener removeEventListener dispatchEvent open close print stop focus blur moveTo resizeTo customElements visualViewport speechSynthesis reportError createImageBitmap
 URL URLSearchParams Headers Request Response FormData Blob File FileList FileReader AbortController AbortSignal Event EventTarget CustomEvent MessageEvent MessageChannel MessagePort BroadcastChannel ErrorEvent CloseEvent ProgressEvent PopStateEvent StorageEvent KeyboardEvent MouseEvent PointerEvent TouchEvent Touch WheelEvent DragEvent FocusEvent InputEvent ClipboardEvent DataTransfer ClipboardItem UIEvent AnimationEvent TransitionEvent PromiseRejectionEvent XMLHttpRequest WebSocket EventSource Worker SharedWorker ServiceWorker Notification Image Audio Option Node NodeList Element HTMLElement HTMLCollection Text Comment Document DocumentFragment ShadowRoot Range Selection DOMParser XMLSerializer DOMRect DOMRectReadOnly DOMPoint DOMMatrix DOMException MutationObserver ResizeObserver ResizeObserverEntry IntersectionObserver IntersectionObserverEntry PerformanceObserver CSS CSSStyleSheet TextEncoder TextDecoder TextEncoderStream TextDecoderStream ReadableStream WritableStream TransformStream CompressionStream DecompressionStream ByteLengthQueuingStrategy CountQueuingStrategy Cache CacheStorage Crypto CryptoKey SubtleCrypto Storage Path2D OffscreenCanvas ImageData ImageBitmap CanvasRenderingContext2D WebGLRenderingContext WebGL2RenderingContext MediaRecorder MediaStream MediaStreamTrack MediaSource MediaQueryList RTCPeerConnection RTCSessionDescription RTCIceCandidate AudioContext OfflineAudioContext AudioWorkletNode AudioWorkletProcessor registerProcessor sampleRate currentTime SpeechSynthesisUtterance NodeFilter TreeWalker XPathResult Window Navigator Location History Screen URLPattern VideoFrame VideoEncoder VideoDecoder AudioEncoder AudioDecoder AudioData EncodedVideoChunk EncodedAudioChunk SVGElement SVGSVGElement HTMLInputElement HTMLTextAreaElement HTMLSelectElement HTMLButtonElement HTMLAnchorElement HTMLImageElement HTMLVideoElement HTMLAudioElement HTMLMediaElement HTMLCanvasElement HTMLDivElement HTMLSpanElement HTMLFormElement HTMLIFrameElement HTMLScriptElement HTMLStyleElement HTMLLinkElement HTMLOptionElement HTMLTemplateElement HTMLDialogElement HTMLDetailsElement HTMLTableElement HTMLSlotElement importScripts skipWaiting clients registration WorkerGlobalScope DedicatedWorkerGlobalScope ServiceWorkerGlobalScope FontFace IDBKeyRange IDBDatabase IDBRequest Gamepad Geolocation Lock LockManager PaymentRequest PublicKeyCredential EyeDropper trustedTypes scheduler navigation WebTransport GPUBufferUsage GPUTextureUsage GPUShaderStage GPUMapMode
 process Buffer global require module exports __dirname __filename React JSX NodeJS Deno Bun EdgeRuntime HTMLRewriter WebSocketPair chrome browser safari jQuery $ _ describe it test expect beforeEach afterEach beforeAll afterAll before after jest vi vitest cy Cypress suite context assert xit xdescribe fit fdescribe ngDevMode __DEV__ gtag dataLayer google FB YT Stripe Paypal paypal goog L THREE d3 moment axios async await get set of as from type satisfies const never any unknown string number boolean object symbol bigint void null true false this super new";
const PYTHON: &str = "abs aiter all anext any ascii bin bool breakpoint bytearray bytes callable chr classmethod compile complex copyright credits delattr dict dir divmod enumerate eval exec exit filter float format frozenset getattr globals hasattr hash help hex id input int isinstance issubclass iter len license list locals map max memoryview min next object oct open ord pow print property quit range repr reversed round set setattr slice sorted staticmethod str sum super tuple type vars zip True False None NotImplemented Ellipsis self cls match case _
 ArithmeticError AssertionError AttributeError BaseException BaseExceptionGroup BlockingIOError BrokenPipeError BufferError BytesWarning ChildProcessError ConnectionAbortedError ConnectionError ConnectionRefusedError ConnectionResetError DeprecationWarning EOFError EncodingWarning EnvironmentError Exception ExceptionGroup FileExistsError FileNotFoundError FloatingPointError FutureWarning GeneratorExit IOError ImportError ImportWarning IndentationError IndexError InterruptedError IsADirectoryError KeyError KeyboardInterrupt LookupError MemoryError ModuleNotFoundError NameError NotADirectoryError NotImplementedError OSError OverflowError PendingDeprecationWarning PermissionError ProcessLookupError PythonFinalizationError RecursionError ReferenceError ResourceWarning RuntimeError RuntimeWarning StopAsyncIteration StopIteration SyntaxError SyntaxWarning SystemError SystemExit TabError TimeoutError TypeError UnboundLocalError UnicodeDecodeError UnicodeEncodeError UnicodeError UnicodeTranslateError UnicodeWarning UserWarning ValueError Warning WindowsError ZeroDivisionError reveal_type unicode xrange raw_input basestring long reduce unichr get_ipython display";
const GO: &str = "any bool byte comparable complex64 complex128 error float32 float64 int int8 int16 int32 int64 rune string uint uint8 uint16 uint32 uint64 uintptr true false iota nil append cap clear close complex copy delete imag len make max min new panic print println real recover _ C";
const RUST: &str = "Option Some None Result Ok Err Vec String Box ToString Clone Copy Send Sync Sized Drop Fn FnMut FnOnce AsyncFn AsyncFnMut AsyncFnOnce Iterator IntoIterator DoubleEndedIterator ExactSizeIterator Extend Default PartialEq PartialOrd Eq Ord AsRef AsMut Into From TryFrom TryInto FromIterator ToOwned Future IntoFuture Unpin Debug Hash drop size_of size_of_val align_of align_of_val std core alloc proc_macro test self Self crate super str bool char i8 i16 i32 i64 i128 isize u8 u16 u32 u64 u128 usize f32 f64 f16 f128 union auto default _ static";
/// Thư mục đầu của mọi gói trong thư viện chuẩn Go.
const STD: &str = "archive bufio bytes cmp compress container context crypto database debug embed encoding errors expvar flag fmt go hash html image index io iter log maps math mime net os path plugin reflect regexp runtime slices sort strconv strings structs sync syscall testing text time unicode unique unsafe weak";

const JAVA: &str = "Object String StringBuilder StringBuffer CharSequence Character Boolean Byte Short Integer Long Float Double Number Void Math StrictMath System Runtime RuntimePermission Process ProcessBuilder ProcessHandle Thread ThreadGroup ThreadLocal InheritableThreadLocal Runnable Iterable Comparable Cloneable AutoCloseable Appendable Readable Class ClassLoader ClassValue Package Module ModuleLayer Enum Record Throwable Exception Error RuntimeException ArithmeticException ArrayIndexOutOfBoundsException ArrayStoreException ClassCastException ClassNotFoundException CloneNotSupportedException EnumConstantNotPresentException IllegalAccessException IllegalArgumentException IllegalCallerException IllegalMonitorStateException IllegalStateException IllegalThreadStateException IndexOutOfBoundsException InstantiationException InterruptedException LayerInstantiationException MatchException NegativeArraySizeException NoSuchFieldException NoSuchMethodException NullPointerException NumberFormatException ReflectiveOperationException SecurityException StringIndexOutOfBoundsException TypeNotPresentException UnsupportedOperationException AbstractMethodError AssertionError BootstrapMethodError ClassCircularityError ClassFormatError ExceptionInInitializerError IllegalAccessError IncompatibleClassChangeError InstantiationError InternalError LinkageError NoClassDefFoundError NoSuchFieldError NoSuchMethodError OutOfMemoryError StackOverflowError ThreadDeath UnknownError UnsatisfiedLinkError UnsupportedClassVersionError VerifyError VirtualMachineError Override Deprecated SuppressWarnings SafeVarargs FunctionalInterface StackTraceElement StackWalker SecurityManager ScopedValue StringTemplate IO var record sealed permits yield";

#[cfg(test)]
#[path = "check_tests.rs"]
mod tests;
