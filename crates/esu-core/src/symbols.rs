//! Chỉ mục ký hiệu của cả dự án: hàm, lớp, trường, hằng của mọi ngôn ngữ, đọc bằng
//! tree-sitter. Dùng cho nhắc lệnh, đi tới định nghĩa và tìm ký hiệu mà không cần
//! cài language server.
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::SystemTime;
use tree_sitter::{Language, Node, Parser, Tree};

const MAX_FILES: usize = 20_000;
const MAX_FILE: u64 = 512 << 10;
const MAX_SYMBOLS: usize = 300_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Function, Method, Class, Interface, Enum, Variant, Field, Const, Var, Module, Type, Macro, CssClass, CssId,
    Keyword, Text, File,
}

impl Kind {
    pub fn is_type(self) -> bool {
        matches!(self, Kind::Class | Kind::Interface | Kind::Enum | Kind::Type)
    }

    pub fn callable(self) -> bool {
        matches!(self, Kind::Function | Kind::Method | Kind::Macro)
    }
}

#[derive(Clone, Debug)]
pub struct Symbol {
    pub name: Arc<str>,
    pub kind: Kind,
    /// Kiểu chứa nó; rỗng là ở cấp ngoài cùng.
    pub parent: Arc<str>,
    /// Kiểu của trường hoặc kiểu trả về. `=…` là biểu thức gán, suy kiểu khi cần.
    pub ty: Arc<str>,
    pub line: u32,
    /// Cột theo UTF-16, như LSP.
    pub col: u32,
    pub end: u32,
    pub exported: bool,
    pub default: bool,
}

/// `name` là tên dùng trong file, `item` là tên gốc trong module: rỗng là cả module,
/// `default` là xuất mặc định.
#[derive(Clone, Debug, PartialEq)]
pub struct Import {
    pub name: Arc<str>,
    pub module: Arc<str>,
    pub item: Arc<str>,
}

#[derive(Clone, Debug, Default)]
pub struct File {
    pub language: &'static str,
    pub package: Arc<str>,
    pub symbols: Vec<Symbol>,
    /// Lớp và lớp cha.
    pub bases: Vec<(Arc<str>, Arc<str>)>,
    pub imports: Vec<Import>,
    modified: Option<SystemTime>,
}

/// Thư mục có file khai báo gói (package.json, go.mod…).
#[derive(Clone, Debug, Default)]
pub struct Unit {
    pub dir: PathBuf,
    pub name: String,
    /// Bí danh đường dẫn của tsconfig: `@/` → `src/`.
    pub alias: Vec<(String, String)>,
}

/// Ngôn ngữ dùng chung ký hiệu với nhau.
pub fn family(language: &str) -> &str {
    match language {
        "typescript" | "tsx" | "javascript" | "vue" | "svelte" => "js",
        "c" | "cpp" => "c",
        "java" | "kotlin" | "scala" | "groovy" => "jvm",
        "css" | "scss" => "css",
        l => l,
    }
}

fn grammar(language: &str) -> Option<Language> {
    Some(match language {
        "rust" => tree_sitter_rust::LANGUAGE.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        "typescript" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" | "vue" | "svelte" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "javascript" => tree_sitter_javascript::LANGUAGE.into(),
        "python" => tree_sitter_python::LANGUAGE.into(),
        "php" => tree_sitter_php::LANGUAGE_PHP.into(),
        "java" => tree_sitter_java::LANGUAGE.into(),
        "kotlin" => tree_sitter_kotlin_sg::LANGUAGE.into(),
        "swift" => tree_sitter_swift::LANGUAGE.into(),
        // File `.h` không cho biết là C hay C++; ngữ pháp C++ đọc được cả hai.
        "c" | "cpp" => tree_sitter_cpp::LANGUAGE.into(),
        "csharp" => tree_sitter_c_sharp::LANGUAGE.into(),
        "ruby" => tree_sitter_ruby::LANGUAGE.into(),
        "lua" => tree_sitter_lua::LANGUAGE.into(),
        "bash" => tree_sitter_bash::LANGUAGE.into(),
        "css" => tree_sitter_css::LANGUAGE.into(),
        "sql" => tree_sitter_sequel::LANGUAGE.into(),
        "proto" => tree_sitter_proto::LANGUAGE.into(),
        "make" => tree_sitter_make::LANGUAGE.into(),
        _ => return None,
    })
}

/// Cây cú pháp của một file. File Vue/Svelte chỉ đọc phần trong `<script>`.
pub fn parse(language: &str, text: &str) -> Option<Tree> {
    let mut p = Parser::new();
    p.set_language(&grammar(language)?).ok()?;
    match language {
        "vue" | "svelte" => p.parse(script_only(text), None),
        _ => p.parse(text, None),
    }
}

/// Thay mọi thứ ngoài `<script>` bằng khoảng trắng, giữ nguyên vị trí từng byte.
fn script_only(text: &str) -> String {
    static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<script[^>]*>(.*?)(?:</script>|\z)").unwrap());
    let mut out: Vec<u8> = text.bytes().map(|b| if b == b'\n' { b } else { b' ' }).collect();
    for c in RE.captures_iter(text) {
        let r = c.get(1).unwrap().range();
        out[r.clone()].copy_from_slice(&text.as_bytes()[r]);
    }
    String::from_utf8(out).unwrap_or_default()
}

pub fn kids<'a>(n: Node<'a>) -> Vec<Node<'a>> {
    let mut c = n.walk();
    n.children(&mut c).collect()
}

pub fn field<'a>(n: Node<'a>, name: &str) -> Option<Node<'a>> {
    n.child_by_field_name(name)
}

/// Gọn một kiểu viết trong mã nguồn: bỏ dấu dẫn đầu và khoảng trắng thừa.
fn tidy(s: &str) -> String {
    let s = s.trim().trim_start_matches("->").trim_start_matches(':').trim().trim_end_matches(';');
    let mut out = String::with_capacity(s.len().min(160));
    for w in s.split_whitespace() {
        if !out.is_empty() { out.push(' ') }
        out.push_str(w);
        if out.len() > 160 { break }
    }
    out.truncate(out.floor_char_boundary(160));
    out
}

/// Tên trần của một kiểu: `a::B<C>` → `B`, `*pkg.T` → `T`.
pub fn bare(ty: &str) -> &str {
    let t = ty.trim().trim_start_matches(['&', '*', '?', '\\', ':', ' ']);
    let t = t.strip_prefix("mut ").or_else(|| t.strip_prefix("dyn ")).or_else(|| t.strip_prefix("impl ")).unwrap_or(t).trim_start();
    let head = &t[..t.find(['<', '[', '(', '{', ' ', '?', '!', '|', ',', '&', '*', ';']).unwrap_or(t.len())];
    head.rsplit(['.', ':', '\\']).next().unwrap_or(head)
}

struct Reader<'a> {
    text: &'a str,
    fam: &'a str,
    language: &'a str,
    seen: HashSet<Arc<str>>,
    out: File,
}

impl<'a> Reader<'a> {
    fn new(language: &'static str, text: &'a str) -> Self {
        Self { text, fam: family(language), language, seen: HashSet::new(), out: File { language, ..Default::default() } }
    }

    fn key(&mut self, s: &str) -> Arc<str> {
        if let Some(k) = self.seen.get(s) { return k.clone() }
        let k: Arc<str> = s.into();
        self.seen.insert(k.clone());
        k
    }

    fn t(&self, n: Node) -> &'a str {
        self.text.get(n.byte_range()).unwrap_or("")
    }

    fn tf(&self, n: Node, name: &str) -> String {
        field(n, name).map(|x| tidy(self.t(x))).unwrap_or_default()
    }

    fn add(&mut self, at: Node, whole: Node, kind: Kind, parent: &str, ty: &str) {
        let name = self.t(at).trim_start_matches('$').trim_matches(['"', '\'', '`']);
        self.put(name, at, whole, kind, parent, ty);
    }

    fn put(&mut self, name: &str, at: Node, whole: Node, kind: Kind, parent: &str, ty: &str) {
        if name.is_empty() || name.len() > 120 || name.contains(['\n', '{', '(']) { return }
        let p = at.start_position();
        let from = at.start_byte() - p.column;
        let col = self.text.get(from..at.start_byte()).map_or(p.column, |s| s.encode_utf16().count()) as u32;
        let exported = self.public(whole, name);
        let s = Symbol {
            name: self.key(name), kind, parent: self.key(parent), ty: self.key(ty), line: p.row as u32, col,
            end: whole.end_position().row as u32, exported, default: false,
        };
        self.out.symbols.push(s);
    }

    /// Chỗ khác trong dự án có dùng được không.
    fn public(&self, n: Node, name: &str) -> bool {
        match self.fam {
            "go" => name.chars().next().is_some_and(char::is_uppercase),
            "python" | "dart" => !name.starts_with('_') || name.starts_with("__"),
            "rust" => n.kind() == "macro_definition" || kids(n).iter().any(|c| c.kind() == "visibility_modifier"),
            "js" => n.parent().is_some_and(|p| p.kind() == "export_statement" || p.parent().is_some_and(|q| q.kind() == "export_statement")),
            "jvm" | "csharp" | "swift" | "php" => {
                let head = self.text.get(n.start_byte()..).unwrap_or("");
                let head = &head[..head.floor_char_boundary(60)];
                !head.split(|c: char| !c.is_alphanumeric()).take(4).any(|w| matches!(w, "private" | "fileprivate"))
            }
            "c" => !self.text.get(n.start_byte()..).unwrap_or("").starts_with("static"),
            _ => true,
        }
    }

    fn base(&mut self, child: &str, parent: &str) {
        // `type Reader interface { report.Reader }`: trùng tên thì giữ cả tên gói.
        let p = if bare(parent) == child || self.fam == "go" && parent.contains('.') { let t = tidy(parent); let t = t.trim_start_matches(['*', '&']); &t[..t.find(['<', '[', '(']).unwrap_or(t.len())].to_string() } else { bare(parent) };
        if !p.is_empty() && !child.is_empty() && p != child {
            let e = (self.key(child), self.key(p));
            self.out.bases.push(e);
        }
    }

    fn import(&mut self, name: &str, module: &str, item: &str) {
        if !name.is_empty() && !module.is_empty() && self.out.imports.len() < 500 {
            let i = Import { name: self.key(name), module: self.key(module), item: self.key(item) };
            self.out.imports.push(i);
        }
    }

    fn all(&mut self, n: Node, parent: &str) {
        for k in kids(n) { self.visit(k, parent) }
    }

    fn body(&mut self, n: Node, parent: &str) {
        match field(n, "body") {
            Some(b) => self.all(b, parent),
            None => self.all(n, parent),
        }
    }

    /// `=…` cho giá trị gán, để suy kiểu sau.
    fn value(&self, n: Option<Node>) -> String {
        let Some(n) = n else { return String::new() };
        let t = self.t(n);
        // Chỉ cần phần đầu: `new X(…)`, `f(…)`, `a.b(…)`.
        if t.len() <= 200 { return format!("={}", tidy(t)) }
        match t.find('(') {
            Some(i) if i < 100 => format!("={}()", tidy(&t[..i])),
            _ => String::new(),
        }
    }

    fn member(&self, parent: &str) -> Kind {
        if parent.is_empty() { Kind::Function } else { Kind::Method }
    }

    fn visit(&mut self, n: Node, parent: &str) {
        // Code đang gõ dở: vẫn đọc phần hiểu được.
        if n.is_error() { return self.all(n, parent) }
        match self.fam {
            "rust" => self.rust(n, parent),
            "go" => self.go(n, parent),
            "js" => self.js(n, parent),
            "python" => self.python(n, parent),
            "php" => self.php(n, parent),
            "jvm" if self.language == "java" => self.java(n, parent),
            "jvm" => self.kotlin(n, parent),
            "swift" => self.swift(n, parent),
            "c" => self.c(n, parent),
            "csharp" => self.csharp(n, parent),
            "ruby" => self.ruby(n, parent),
            "lua" => self.lua(n, parent),
            _ => self.other(n, parent),
        }
    }

    fn rust(&mut self, n: Node, parent: &str) {
        let Some(name) = field(n, "name") else {
            match n.kind() {
                "impl_item" => {
                    let ty = self.tf(n, "type");
                    let ty = bare(&ty).to_string();
                    if let Some(t) = field(n, "trait") { let t = self.t(t); self.base(&ty, t) }
                    self.body(n, &ty);
                }
                "use_declaration" => if let Some(a) = field(n, "argument") { let t = self.t(a).to_string(); self.rust_use("", &t) },
                "declaration_list" | "field_declaration_list" | "enum_variant_list" | "source_file" | "foreign_mod_item" => self.all(n, parent),
                _ => {}
            }
            return;
        };
        let own = self.t(name).to_string();
        match n.kind() {
            "function_item" | "function_signature_item" => { let r = self.tf(n, "return_type"); self.add(name, n, self.member(parent), parent, &r); self.inner_imports(n) }
            "struct_item" | "union_item" => { self.add(name, n, Kind::Class, "", ""); self.body(n, &own) }
            "enum_item" => { self.add(name, n, Kind::Enum, "", ""); self.body(n, &own) }
            "trait_item" => {
                self.add(name, n, Kind::Interface, "", "");
                if let Some(b) = field(n, "bounds") { for b in kids(b) { let t = self.t(b); self.base(&own, t) } }
                self.body(n, &own);
            }
            "type_item" | "associated_type" => { let r = self.tf(n, "type"); self.add(name, n, Kind::Type, parent, &r) }
            "mod_item" => { self.add(name, n, Kind::Module, "", ""); if own != "tests" { if field(n, "body").is_some() { self.body(n, "") } } else { self.inner_imports(n) } }
            "const_item" | "static_item" => { let r = self.tf(n, "type"); self.add(name, n, Kind::Const, parent, &r) }
            "macro_definition" => self.add(name, n, Kind::Macro, "", ""),
            "field_declaration" => { let r = self.tf(n, "type"); self.add(name, n, Kind::Field, parent, &r) }
            "enum_variant" => { let r = parent.to_string(); self.add(name, n, Kind::Variant, parent, &r) }
            _ => {}
        }
    }

    /// Trải `a::{b, c::D as E}` thành từng tên.
    fn rust_use(&mut self, prefix: &str, s: &str) {
        let s = s.trim();
        if let Some(i) = s.find('{') {
            let head = format!("{prefix}{}", &s[..i]);
            for part in split_top(s[i + 1..].trim_end().trim_end_matches('}'), ',') { self.rust_use(&head, part) }
            return;
        }
        let (path, alias) = s.split_once(" as ").map_or((s, None), |(a, b)| (a.trim(), Some(b.trim())));
        let full = format!("{prefix}{path}");
        let full = full.strip_suffix("::self").unwrap_or(&full);
        let (module, item) = full.rsplit_once("::").unwrap_or(("", full));
        if module.is_empty() { self.import(alias.unwrap_or(item), item, "") } else { self.import(alias.unwrap_or(item), module, item) }
    }

    fn go(&mut self, n: Node, parent: &str) {
        match n.kind() {
            "package_clause" => if let Some(p) = n.named_child(0) { let t = self.t(p); self.out.package = self.key(t) },
            "import_spec" => if let Some(p) = field(n, "path") {
                let m = self.t(p).trim_matches(['"', '`']).to_string();
                let name = field(n, "name").map(|x| self.t(x).to_string()).unwrap_or_else(|| go_name(&m).into());
                self.import(&name, &m, "");
            },
            "function_declaration" => if let Some(x) = field(n, "name") { let r = self.tf(n, "result"); self.add(x, n, Kind::Function, "", &r) },
            "method_declaration" => {
                let recv = self.tf(n, "receiver");
                let ty = recv.trim_matches(['(', ')']).split('[').next().unwrap_or("").trim_end().rsplit([' ', '*']).find(|s| !s.is_empty()).map(bare).unwrap_or("").to_string();
                if let Some(x) = field(n, "name") { let r = self.tf(n, "result"); self.add(x, n, Kind::Method, &ty, &r) }
            }
            "type_spec" | "type_alias" => {
                let (Some(x), Some(t)) = (field(n, "name"), field(n, "type")) else { return };
                let own = self.t(x).to_string();
                match t.kind() {
                    "struct_type" => { self.add(x, n, Kind::Class, "", ""); self.all(t, &own) }
                    "interface_type" => { self.add(x, n, Kind::Interface, "", ""); self.all(t, &own) }
                    _ => { let r = tidy(self.t(t)); self.add(x, n, Kind::Type, "", &r) }
                }
            }
            "field_declaration" => {
                let ty = self.tf(n, "type");
                let mut c = n.walk();
                let names: Vec<_> = n.children_by_field_name("name", &mut c).collect();
                if names.is_empty() {
                    self.base(parent, &ty);
                    if let Some(t) = field(n, "type") { let b = bare(&ty).to_string(); self.put(&b, t, n, Kind::Field, parent, &ty) }
                }
                for x in names { self.add(x, n, Kind::Field, parent, &ty) }
            }
            "method_elem" | "method_spec" => if let Some(x) = field(n, "name") { let r = self.tf(n, "result"); self.add(x, n, Kind::Method, parent, &r) },
            "type_elem" => { let t = self.t(n); self.base(parent, t) }
            "const_spec" | "var_spec" => {
                let ty = field(n, "type").map(|t| tidy(self.t(t))).unwrap_or_else(|| self.value(field(n, "value")));
                let mut c = n.walk();
                let names: Vec<_> = n.children_by_field_name("name", &mut c).collect();
                for x in names { self.add(x, n, if n.kind() == "const_spec" { Kind::Const } else { Kind::Var }, "", &ty) }
            }
            "source_file" | "import_declaration" | "import_spec_list" | "type_declaration" | "const_declaration" | "var_declaration" | "var_spec_list" | "field_declaration_list" => self.all(n, parent),
            _ => {}
        }
    }

    fn js(&mut self, n: Node, parent: &str) {
        let name = field(n, "name");
        match (n.kind(), name) {
            ("function_declaration" | "generator_function_declaration" | "function_signature", Some(x)) => self.js_fn(x, n, n, parent),
            ("class_declaration" | "abstract_class_declaration" | "interface_declaration", Some(x)) => {
                let own = self.t(x).to_string();
                self.add(x, n, if n.kind() == "interface_declaration" { Kind::Interface } else { Kind::Class }, "", "");
                for h in kids(n) {
                    if matches!(h.kind(), "class_heritage" | "extends_type_clause") {
                        let t = self.t(h).replace("implements", ",").replace("extends", ",");
                        for b in split_top(&t, ',') { self.base(&own, b) }
                    }
                }
                self.body(n, &own);
            }
            ("enum_declaration", Some(x)) => { let own = self.t(x).to_string(); self.add(x, n, Kind::Enum, "", ""); self.body(n, &own) }
            ("type_alias_declaration", Some(x)) => {
                let (own, v) = (self.t(x).to_string(), field(n, "value"));
                let ty = v.filter(|v| v.kind() != "object_type").map(|v| tidy(self.t(v))).unwrap_or_default();
                self.add(x, n, Kind::Type, "", &ty);
                if let Some(v) = v { self.object_type(v, &own) }
            }
            ("method_definition" | "method_signature" | "abstract_method_signature", Some(x)) => {
                if self.t(x) == "constructor" {
                    for p in field(n, "parameters").map(kids).unwrap_or_default() {
                        if kids(p).iter().any(|k| matches!(k.kind(), "accessibility_modifier" | "readonly")) && let Some(x) = field(p, "pattern") {
                            let ty = self.tf(p, "type");
                            self.add(x, p, Kind::Field, parent, &ty);
                        }
                    }
                } else {
                    let ty = self.tf(n, "return_type");
                    let get = kids(n).iter().any(|k| k.kind() == "get");
                    self.add(x, n, if get { Kind::Field } else { Kind::Method }, parent, &ty);
                }
                if self.language == "javascript" && let Some(b) = field(n, "body") { self.own_fields(b, parent, None) }
            }
            ("public_field_definition" | "field_definition" | "property_signature", _) => {
                let Some(x) = name.or(field(n, "property")) else { return };
                let v = field(n, "value");
                let ty = match v {
                    Some(v) if field(n, "type").is_none() && matches!(v.kind(), "arrow_function" | "function_expression") => self.tf(v, "return_type"),
                    _ => field(n, "type").map(|t| tidy(self.t(t))).unwrap_or_else(|| self.value(v)),
                };
                let call = v.is_some_and(|v| v.kind() == "arrow_function") || ty.contains("=>");
                self.add(x, n, if call { Kind::Method } else { Kind::Field }, parent, &ty);
            }
            ("variable_declarator", Some(x)) => match x.kind() {
                "identifier" => {
                    let own = self.t(x).to_string();
                    let v = field(n, "value").map(|v| self.unwrap(v));
                    match v {
                        Some(v) if matches!(v.kind(), "arrow_function" | "function_expression" | "function") => self.js_fn(x, v, n, parent),
                        _ => {
                            let typed = field(n, "type").map(|t| tidy(self.t(t)));
                            // Đối tượng khai báo tại chỗ là một kiểu mang tên biến.
                            let object = v.and_then(|v| self.object_in(v));
                            let ty = typed.unwrap_or_else(|| if object.is_some() { own.clone() } else { self.value(v) });
                            let upper = n.parent().is_some_and(|p| self.t(p).starts_with("const"));
                            self.add(x, n, if upper { Kind::Const } else { Kind::Var }, parent, &ty);
                            if let Some(o) = object { self.object(o, &own) }
                        }
                    }
                    if let Some(v) = field(n, "value") { self.require(v, x) }
                }
                _ => for k in kids(x) {
                    if k.kind() == "shorthand_property_identifier_pattern" { self.add(k, n, Kind::Var, parent, "") }
                    if let Some(v) = field(n, "value") { self.require(v, k) }
                },
            },
            ("enum_assignment", Some(x)) => self.add(x, n, Kind::Variant, parent, parent),
            ("property_identifier", _) if n.parent().is_some_and(|p| p.kind() == "enum_body") => self.add(n, n, Kind::Variant, parent, parent),
            ("internal_module" | "module", Some(x)) => { self.add(x, n, Kind::Module, "", ""); self.body(n, "") }
            ("import_statement", _) => self.js_import(n),
            ("export_statement", _) if field(n, "source").is_some() => {
                // `export * from './x'`: file trung gian, giữ như một import để lần theo.
                let m = self.tf(n, "source").trim_matches(['"', '\'', '`']).to_string();
                let named: Vec<_> = kids(n).into_iter().filter(|k| k.kind() == "export_clause").flat_map(kids).filter(|k| k.kind() == "export_specifier").collect();
                if named.is_empty() { self.import("*", &m, "*") }
                for s in named { let (item, a) = (self.tf(s, "name"), self.tf(s, "alias")); self.import(if a.is_empty() { &item } else { &a }, &m, &item) }
            }
            ("export_statement", _) => {
                let from = self.out.symbols.len();
                self.all(n, parent);
                if kids(n).iter().any(|k| k.kind() == "default") {
                    // `export default Tên;` hoặc `export default function Tên`.
                    let named = field(n, "value").filter(|v| v.kind() == "identifier").map(|v| self.t(v).to_string());
                    let at = match named {
                        Some(v) => self.out.symbols.iter().position(|s| &*s.name == v.as_str() && s.parent.is_empty()),
                        None => (from < self.out.symbols.len()).then_some(from),
                    };
                    if let Some(i) = at { (self.out.symbols[i].default, self.out.symbols[i].exported) = (true, true) }
                }
            }
            ("export_specifier", Some(x)) => {
                let t = self.t(x);
                if let Some(s) = self.out.symbols.iter_mut().find(|s| &*s.name == t && s.parent.is_empty()) { s.exported = true }
            }
            ("expression_statement", _) => for k in kids(n) {
                if matches!(k.kind(), "internal_module") { self.js(k, parent) }
                if k.kind() == "assignment_expression" && let (Some(l), Some(r)) = (field(k, "left"), field(k, "right")) {
                    let l = self.t(l);
                    if l == "module.exports" || l.starts_with("exports.") {
                        let names: HashSet<_> = self.t(r).split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).chain([l.trim_start_matches("exports.")]).collect();
                        for s in &mut self.out.symbols { s.exported |= s.parent.is_empty() && names.contains(&*s.name) }
                    }
                }
            },
            ("program" | "lexical_declaration" | "variable_declaration" | "class_body" | "interface_body" | "enum_body" | "object_type" | "ambient_declaration" | "export_clause" | "statement_block", _) => self.all(n, parent),
            _ => {}
        }
    }

    fn js_fn(&mut self, name: Node, f: Node, whole: Node, parent: &str) {
        let mut ty = self.tf(f, "return_type");
        let own = self.t(name).to_string();
        // Hook và hàm dựng trả về đối tượng: nhớ các trường của nó.
        let object = ty.is_empty().then(|| {
            let b = field(f, "body")?;
            if b.kind() != "statement_block" { return self.object_in(b) }
            kids(b).into_iter().rev().find(|s| s.kind() == "return_statement").and_then(|s| s.named_child(0)).and_then(|v| self.object_in(v))
        }).flatten();
        if object.is_some() { ty = format!("{own}()") }
        self.add(name, whole, self.member(parent), parent, &ty);
        if let Some(o) = object { self.object(o, &format!("{own}()")) }
    }

    fn unwrap<'n>(&self, mut n: Node<'n>) -> Node<'n> {
        while matches!(n.kind(), "as_expression" | "satisfies_expression" | "parenthesized_expression" | "non_null_expression") {
            let Some(x) = n.named_child(0) else { break };
            n = x;
        }
        // `memo(() => …)`, `forwardRef(function …)`, `useCallback(…)`.
        if n.kind() == "call_expression" && let Some(a) = field(n, "arguments").and_then(|a| a.named_child(0)) && matches!(a.kind(), "arrow_function" | "function_expression")
            && field(n, "function").is_some_and(|f| matches!(self.t(f).rsplit('.').next(), Some("memo" | "forwardRef" | "useCallback" | "cache" | "debounce" | "throttle")))
        { return a }
        n
    }

    /// Đối tượng `{…}` là chính biểu thức, hoặc là tham số đầu của lời gọi kiểu `create({…})`.
    fn object_in<'n>(&self, n: Node<'n>) -> Option<Node<'n>> {
        let n = self.unwrap(n);
        match n.kind() {
            "object" => Some(n),
            "call_expression" => {
                let f = self.t(field(n, "function")?);
                let known = ["create", "freeze", "defineStore", "createSlice", "reactive"].contains(&f.rsplit('.').next()?);
                field(n, "arguments").filter(|_| known)?.named_child(0).filter(|a| a.kind() == "object")
            }
            _ => None,
        }
    }

    fn object(&mut self, o: Node, parent: &str) {
        for k in kids(o) {
            match k.kind() {
                "pair" => {
                    let (Some(x), Some(v)) = (field(k, "key"), field(k, "value")) else { continue };
                    let v = self.unwrap(v);
                    if x.kind() == "computed_property_name" { continue }
                    if matches!(v.kind(), "arrow_function" | "function_expression") {
                        let ty = self.tf(v, "return_type");
                        self.add(x, k, Kind::Method, parent, &ty);
                    } else if v.kind() == "object" {
                        let own = format!("{parent}.{}", self.t(x));
                        self.add(x, k, Kind::Field, parent, &own);
                        if own.matches('.').count() < 4 { self.object(v, &own) }
                    } else {
                        let ty = self.value(Some(v));
                        self.add(x, k, Kind::Field, parent, &ty);
                    }
                }
                "method_definition" => self.js(k, parent),
                "shorthand_property_identifier" => { let ty = format!("={}", self.t(k)); self.add(k, k, Kind::Field, parent, &ty) }
                _ => {}
            }
        }
    }

    fn object_type(&mut self, n: Node, own: &str) {
        match n.kind() {
            "object_type" => self.all(n, own),
            "intersection_type" => for k in kids(n) {
                if k.kind() == "object_type" { self.all(k, own) } else if k.is_named() { let t = self.t(k); self.base(own, t); self.object_type(k, own) }
            },
            _ => {}
        }
    }

    /// `const x = require('…')` cũng là import.
    fn require(&mut self, v: Node, x: Node) {
        if v.kind() != "call_expression" || field(v, "function").is_none_or(|f| self.t(f) != "require") { return }
        let m = field(v, "arguments").map(|a| self.t(a).trim_matches(['(', ')', '"', '\'', '`', ' ']).to_string()).unwrap_or_default();
        let name = self.t(x).to_string();
        let item = if x.kind() == "identifier" { "" } else { &*name };
        self.import(&name, &m, item);
    }

    fn js_import(&mut self, n: Node) {
        let Some(src) = field(n, "source") else { return };
        let m = self.t(src).trim_matches(['"', '\'', '`']).to_string();
        for c in kids(n).into_iter().filter(|k| k.kind() == "import_clause").flat_map(kids) {
            match c.kind() {
                "identifier" => { let t = self.t(c); self.import(t, &m, "default") }
                "namespace_import" => if let Some(x) = c.named_child(0) { let t = self.t(x); self.import(t, &m, "") },
                "named_imports" => for s in kids(c).into_iter().filter(|k| k.kind() == "import_specifier") {
                    let Some(x) = field(s, "name") else { continue };
                    let (item, name) = (self.t(x), field(s, "alias").map_or(self.t(x), |a| self.t(a)));
                    self.import(name, &m, item);
                },
                _ => {}
            }
        }
    }

    /// `this.x = …` và `self.x = …` trong thân hàm.
    fn own_fields(&mut self, n: Node, parent: &str, params: Option<Node>) {
        if matches!(n.kind(), "class_definition" | "class_declaration" | "function_definition" | "lambda") { return }
        if matches!(n.kind(), "assignment" | "assignment_expression") && let Some(l) = field(n, "left") {
            let (o, x) = (field(l, "object"), field(l, "attribute").or(field(l, "property")));
            if let (Some(o), Some(x)) = (o, x) && matches!(self.t(o), "self" | "this") {
                let name = self.t(x);
                if !self.out.symbols.iter().rev().take(400).any(|s| &*s.name == name && &*s.parent == parent) {
                    let r = field(n, "right");
                    let arg = r.filter(|r| r.kind() == "identifier").and_then(|r| {
                        let want = self.t(r);
                        params.into_iter().flat_map(kids).find(|p| p.named_child(0).is_some_and(|x| self.t(x) == want)).and_then(|p| field(p, "type")).map(|t| tidy(self.t(t)))
                    });
                    let ty = arg.or_else(|| field(n, "type").map(|t| tidy(self.t(t)))).unwrap_or_else(|| self.value(r));
                    self.add(x, n, Kind::Field, parent, &ty);
                }
            }
            return;
        }
        for k in kids(n) { self.own_fields(k, parent, params) }
    }

    /// Import viết trong thân hàm cũng dùng được trong file.
    fn inner_imports(&mut self, n: Node) {
        if !self.t(n).contains(if self.fam == "rust" { "use " } else { "import " }) { return }
        for k in kids(n) {
            match k.kind() {
                "import_statement" | "import_from_statement" => self.python(k, ""),
                "use_declaration" => self.rust(k, ""),
                _ if k.child_count() > 0 => self.inner_imports(k),
                _ => {}
            }
        }
    }

    fn python(&mut self, n: Node, parent: &str) {
        match n.kind() {
            "class_definition" => if let Some(x) = field(n, "name") {
                let own = self.t(x).to_string();
                self.add(x, n, Kind::Class, parent, "");
                for b in field(n, "superclasses").map(kids).unwrap_or_default() {
                    if matches!(b.kind(), "identifier" | "attribute" | "subscript") { let t = self.t(b); self.base(&own, t) }
                }
                self.body(n, &own);
            },
            "function_definition" => if let Some(x) = field(n, "name") {
                let ty = self.tf(n, "return_type");
                let prop = n.parent().is_some_and(|p| p.kind() == "decorated_definition" && kids(p).iter().any(|d| d.kind() == "decorator" && self.t(*d).contains("property")));
                self.add(x, n, if prop { Kind::Field } else { self.member(parent) }, parent, &ty);
                if !parent.is_empty() && let Some(b) = field(n, "body") { self.own_fields(b, parent, field(n, "parameters")) }
                self.inner_imports(n);
            },
            "assignment" => if let Some(x) = field(n, "left").filter(|x| x.kind() == "identifier") {
                let ty = field(n, "type").map(|t| tidy(self.t(t))).unwrap_or_else(|| self.value(field(n, "right")));
                let name = self.t(x);
                if self.out.symbols.iter().rev().take(200).any(|s| &*s.name == name && &*s.parent == parent) { return }
                let kind = if !parent.is_empty() { Kind::Field } else if name.chars().any(char::is_lowercase) { Kind::Var } else { Kind::Const };
                self.add(x, n, kind, parent, &ty);
            },
            "import_statement" => for k in kids(n) {
                match k.kind() {
                    "dotted_name" => { let t = self.t(k); self.import(t, t, "") }
                    "aliased_import" => { let (a, b) = (self.tf(k, "alias"), self.tf(k, "name")); self.import(&a, &b, "") }
                    _ => {}
                }
            },
            "import_from_statement" => {
                let m = self.tf(n, "module_name");
                let mut c = n.walk();
                for k in n.children_by_field_name("name", &mut c).collect::<Vec<_>>() {
                    let (a, b) = if k.kind() == "aliased_import" { (self.tf(k, "alias"), self.tf(k, "name")) } else { (self.t(k).into(), self.t(k).into()) };
                    self.import(&a, &m, &b);
                }
                if kids(n).iter().any(|k| k.kind() == "wildcard_import") { self.import("*", &m, "*") }
            }
            "module" | "block" | "decorated_definition" | "expression_statement" | "if_statement" | "else_clause" | "try_statement" | "except_clause" | "with_statement" => self.all(n, parent),
            _ => {}
        }
    }

    fn php(&mut self, n: Node, parent: &str) {
        let name = field(n, "name");
        match (n.kind(), name) {
            ("namespace_definition", Some(x)) => { let t = self.t(x); self.out.package = self.key(t); if field(n, "body").is_some() { self.body(n, "") } }
            ("namespace_use_declaration", _) => {
                let t = self.t(n).trim_start_matches("use").trim().trim_end_matches(';').to_string();
                let (head, list) = match t.split_once('{') { Some((h, l)) => (h.trim(), l.trim_end_matches('}')), None => ("", &*t) };
                for p in list.split(',') {
                    let (path, alias) = p.split_once(" as ").map_or((p.trim(), None), |(a, b)| (a.trim(), Some(b.trim())));
                    let path = format!("{head}{path}");
                    let path = path.trim_start_matches("function ").trim_start_matches("const ").trim_start_matches('\\');
                    let (m, i) = path.rsplit_once('\\').unwrap_or(("\\", path));
                    self.import(alias.unwrap_or(i), m, i);
                }
            }
            ("class_declaration" | "interface_declaration" | "trait_declaration" | "enum_declaration", Some(x)) => {
                let own = self.t(x).to_string();
                self.add(x, n, match n.kind() { "interface_declaration" => Kind::Interface, "enum_declaration" => Kind::Enum, _ => Kind::Class }, "", "");
                for k in kids(n) {
                    if matches!(k.kind(), "base_clause" | "class_interface_clause") {
                        for b in kids(k).into_iter().filter(|b| b.is_named()) { let t = self.t(b); self.base(&own, t) }
                    }
                }
                self.body(n, &own);
            }
            ("use_declaration", _) => for b in kids(n).into_iter().filter(|b| b.is_named()) { let t = self.t(b); self.base(parent, t) },
            ("function_definition" | "method_declaration", Some(x)) => {
                if self.t(x) == "__construct" {
                    for p in field(n, "parameters").map(kids).unwrap_or_default() {
                        if p.kind() == "property_promotion_parameter" && let Some(x) = field(p, "name") { let ty = self.tf(p, "type"); self.add(x, p, Kind::Field, parent, &ty) }
                    }
                }
                let ty = self.tf(n, "return_type");
                self.add(x, n, self.member(parent), parent, &ty);
            }
            ("property_declaration", _) => {
                let ty = self.tf(n, "type");
                for e in kids(n) { if let Some(x) = field(e, "name").filter(|_| e.kind() == "property_element") { self.add(x, n, Kind::Field, parent, &ty) } }
            }
            ("const_declaration", _) => for e in kids(n) { if e.kind() == "const_element" && let Some(x) = e.named_child(0) { self.add(x, n, Kind::Const, parent, "") } },
            ("enum_case", Some(x)) => self.add(x, n, Kind::Variant, parent, parent),
            ("program" | "declaration_list" | "enum_declaration_list" | "compound_statement" | "if_statement", _) => self.all(n, parent),
            _ => {}
        }
    }

    fn java(&mut self, n: Node, parent: &str) {
        let name = field(n, "name");
        match (n.kind(), name) {
            ("package_declaration", _) => self.package(n, "package"),
            ("import_declaration", _) => self.dotted_import(n),
            ("class_declaration" | "interface_declaration" | "enum_declaration" | "record_declaration" | "annotation_type_declaration", Some(x)) => {
                let own = self.t(x).to_string();
                self.add(x, n, match n.kind() { "interface_declaration" => Kind::Interface, "enum_declaration" => Kind::Enum, _ => Kind::Class }, "", "");
                for k in kids(n) {
                    if matches!(k.kind(), "superclass" | "super_interfaces" | "extends_interfaces") {
                        let t = self.t(k).trim_start_matches("extends").trim_start_matches("implements").to_string();
                        for b in split_top(&t, ',') { self.base(&own, b) }
                    }
                }
                if n.kind() == "record_declaration" {
                    for p in field(n, "parameters").map(kids).unwrap_or_default() { if let Some(x) = field(p, "name") { let ty = self.tf(p, "type"); self.add(x, p, Kind::Method, &own, &ty) } }
                }
                self.body(n, &own);
            }
            ("method_declaration", Some(x)) => { let ty = self.tf(n, "type"); self.add(x, n, Kind::Method, parent, &ty) }
            ("field_declaration" | "constant_declaration", _) => {
                let ty = self.tf(n, "type");
                let mut c = n.walk();
                for d in n.children_by_field_name("declarator", &mut c).collect::<Vec<_>>() { if let Some(x) = field(d, "name") { self.add(x, n, Kind::Field, parent, &ty) } }
            }
            ("enum_constant", Some(x)) => self.add(x, n, Kind::Variant, parent, parent),
            ("program" | "class_body" | "interface_body" | "enum_body" | "enum_body_declarations", _) => self.all(n, parent),
            _ => {}
        }
    }

    fn package(&mut self, n: Node, word: &str) {
        let t = self.t(n).trim_start_matches(word).trim().trim_end_matches(';').trim().to_string();
        self.out.package = self.key(&t);
    }

    fn dotted_import(&mut self, n: Node) {
        let t = self.t(n).trim_start_matches("import").trim().trim_start_matches("static ").trim_end_matches(';').trim().to_string();
        let (path, alias) = t.split_once(" as ").map_or((&*t, None), |(a, b)| (a, Some(b.trim())));
        if let Some((m, i)) = path.rsplit_once('.') { self.import(alias.unwrap_or(i), m, i) }
    }

    fn kotlin(&mut self, n: Node, parent: &str) {
        let ks = kids(n);
        let one = |k: &str| ks.iter().copied().find(|c| c.kind() == k);
        match n.kind() {
            "package_header" => self.package(n, "package"),
            "import_header" => self.dotted_import(n),
            "class_declaration" | "object_declaration" => {
                let Some(x) = one("type_identifier") else { return };
                let own = self.t(x).to_string();
                let kind = if one("interface").is_some() { Kind::Interface } else if one("enum").is_some() || one("enum_class_body").is_some() { Kind::Enum } else { Kind::Class };
                self.add(x, n, kind, "", "");
                for k in &ks {
                    match k.kind() {
                        "delegation_specifier" => { let t = self.t(*k); self.base(&own, t) }
                        "primary_constructor" => for p in kids(*k) {
                            let ps = kids(p);
                            if ps.iter().any(|c| c.kind() == "binding_pattern_kind") && let Some(x) = ps.iter().find(|c| c.kind() == "simple_identifier") { let ty = self.after(p, ':'); self.add(*x, p, Kind::Field, &own, &ty) }
                        },
                        "class_body" | "enum_class_body" => self.all(*k, &own),
                        _ => {}
                    }
                }
            }
            "companion_object" | "statements" => self.all(n, parent),
            // Bộ phân tích đọc nhầm `object O { … }` viết trên một dòng.
            "infix_expression" if ks.len() == 3 && self.t(ks[0]) == "object" => {
                let own = self.t(ks[1]).to_string();
                self.add(ks[1], n, Kind::Class, "", "");
                self.all(ks[2], &own);
            }
            "function_declaration" => {
                let Some(x) = one("simple_identifier") else { return };
                // Hàm mở rộng: `fun String.f()`.
                let recv = field(n, "receiver").map(|u| bare(self.t(u)).to_string());
                let ty = one("function_value_parameters").and_then(|p| self.text.get(p.end_byte()..n.end_byte())).map(|s| s.trim_start()).filter(|s| s.starts_with(':'))
                    .map(|s| tidy(&s[..s.find(['{', '=', '\n']).unwrap_or(s.len())])).unwrap_or_default();
                let p = recv.as_deref().unwrap_or(parent);
                self.add(x, n, self.member(p), p, &ty);
            }
            "property_declaration" => if let Some(v) = one("variable_declaration") && let Some(x) = v.named_child(0) {
                let typed = self.after(v, ':');
                let ty = if typed.is_empty() { self.value(ks.iter().position(|k| k.kind() == "=").and_then(|i| ks.get(i + 1)).copied()) } else { typed };
                self.add(x, n, if parent.is_empty() { Kind::Var } else { Kind::Field }, parent, &ty);
            },
            "enum_entry" => if let Some(x) = one("simple_identifier") { self.add(x, n, Kind::Variant, parent, parent) },
            "type_alias" => if let Some(x) = one("type_identifier") { let ty = self.after(n, '='); self.add(x, n, Kind::Type, "", &ty) },
            "source_file" | "import_list" | "class_body" => self.all(n, parent),
            _ => {}
        }
    }

    /// Phần sau dấu `c` đầu tiên của nút, thường là kiểu.
    fn after(&self, n: Node, c: char) -> String {
        let t = self.t(n);
        let Some((_, r)) = t.split_once(c) else { return String::new() };
        tidy(&r[..r.find(['=', '{']).unwrap_or(r.len())])
    }

    fn swift(&mut self, n: Node, parent: &str) {
        let name = field(n, "name");
        match (n.kind(), name) {
            ("import_declaration", _) => { let t = self.t(n).trim_start_matches("import").trim().to_string(); self.import(&t, &t, "") }
            ("class_declaration" | "protocol_declaration", Some(x)) => {
                let own = bare(self.t(x)).to_string();
                let kind = match kids(n).iter().map(|k| k.kind()).find(|k| matches!(*k, "class" | "struct" | "enum" | "extension" | "actor" | "protocol")) {
                    Some("extension") => None,
                    Some("enum") => Some(Kind::Enum),
                    Some("protocol") => Some(Kind::Interface),
                    _ => Some(Kind::Class),
                };
                if let Some(k) = kind { self.add(x, n, k, "", "") }
                for k in kids(n) { if k.kind() == "inheritance_specifier" { let t = self.t(k); self.base(&own, t) } }
                self.body(n, &own);
            }
            ("function_declaration" | "protocol_function_declaration", Some(x)) => {
                let head = self.t(n);
                let head = &head[..head.find('{').unwrap_or(head.len())];
                let ty = head.rsplit_once(") ").and_then(|(_, r)| r.split_once("->")).map(|(_, r)| tidy(r.split(" where ").next().unwrap_or(r))).unwrap_or_default();
                self.add(x, n, self.member(parent), parent, &ty);
            }
            ("property_declaration" | "protocol_property_declaration", Some(x)) => {
                let typed = kids(n).into_iter().find(|k| k.kind() == "type_annotation").map(|t| tidy(self.t(t)));
                let ty = typed.unwrap_or_else(|| self.value(field(n, "value")));
                let x = field(x, "bound_identifier").unwrap_or(x);
                self.add(x, n, if parent.is_empty() { Kind::Var } else { Kind::Field }, parent, &ty);
            }
            ("enum_entry", _) => { let mut c = n.walk(); for x in n.children_by_field_name("name", &mut c).collect::<Vec<_>>() { self.add(x, n, Kind::Variant, parent, parent) } }
            ("typealias_declaration", Some(x)) => { let ty = self.after(n, '='); self.add(x, n, Kind::Type, "", &ty) }
            ("source_file" | "class_body" | "protocol_body" | "enum_class_body", _) => self.all(n, parent),
            _ => {}
        }
    }

    /// Đi qua con trỏ, tham chiếu, mảng tới chỗ có tên.
    fn declared<'n>(&self, mut d: Node<'n>) -> (Node<'n>, bool) {
        let mut call = false;
        loop {
            match d.kind() {
                "function_declarator" => call = true,
                "pointer_declarator" | "reference_declarator" | "array_declarator" | "init_declarator" | "parenthesized_declarator" | "attributed_declarator" => {}
                _ => return (d, call),
            }
            let Some(x) = field(d, "declarator").or_else(|| d.named_child(d.named_child_count().saturating_sub(1) as u32)) else { return (d, call) };
            d = x;
        }
    }

    fn c(&mut self, n: Node, parent: &str) {
        match n.kind() {
            "class_specifier" | "struct_specifier" | "union_specifier" | "enum_specifier" => {
                let Some(b) = field(n, "body") else { return };
                let own = match field(n, "name") {
                    Some(x) => { let own = bare(self.t(x)).to_string(); self.put(&own, x, n, if n.kind() == "enum_specifier" { Kind::Enum } else { Kind::Class }, "", ""); own }
                    // `typedef struct {…} Tên;`
                    None => n.parent().filter(|p| p.kind() == "type_definition").and_then(|p| field(p, "declarator")).map(|d| self.t(d).to_string()).unwrap_or_default(),
                };
                for k in kids(n) { if k.kind() == "base_class_clause" { for b in kids(k).into_iter().filter(|b| b.is_named() && b.kind() != "access_specifier") { let t = self.t(b); self.base(&own, t) } } }
                self.all(b, &own);
            }
            "enumerator" => if let Some(x) = field(n, "name") { self.add(x, n, Kind::Variant, parent, parent) },
            "function_definition" | "declaration" | "field_declaration" => {
                if let Some(t) = field(n, "type") { self.c(t, parent) }
                let ty = self.tf(n, "type");
                let ty = if ty.contains('{') { String::new() } else { ty };
                let mut c = n.walk();
                for d in n.children_by_field_name("declarator", &mut c).collect::<Vec<_>>() {
                    let (x, call) = self.declared(d);
                    let full = self.t(x);
                    // `int A::g()`: hàm của A.
                    let (scope, short) = full.rsplit_once("::").map_or(("", full), |(a, b)| (bare(a), b));
                    let p = if scope.is_empty() { parent } else { scope };
                    let kind = if call { self.member(p) } else if p.is_empty() { Kind::Var } else { Kind::Field };
                    let (short, p) = (short.to_string(), p.to_string());
                    self.put(&short, x, n, kind, &p, &ty);
                }
            }
            "type_definition" => {
                if let Some(t) = field(n, "type") { self.c(t, "") }
                let ty = self.tf(n, "type");
                if let Some(d) = field(n, "declarator") { let (x, _) = self.declared(d); self.add(x, n, Kind::Type, "", if ty.contains('{') { "" } else { &ty }) }
            }
            "alias_declaration" => if let Some(x) = field(n, "name") { let ty = self.tf(n, "type"); self.add(x, n, Kind::Type, "", &ty) },
            "preproc_def" => if let Some(x) = field(n, "name") { self.add(x, n, Kind::Const, "", "") },
            "preproc_function_def" => if let Some(x) = field(n, "name") { self.add(x, n, Kind::Macro, "", "") },
            "preproc_include" => { let t = self.tf(n, "path"); let t = t.trim_matches(['"', '<', '>']).to_string(); self.import(&t, &t, "") }
            "namespace_definition" => { if let Some(x) = field(n, "name") { self.add(x, n, Kind::Module, "", "") } self.body(n, "") }
            "translation_unit" | "declaration_list" | "field_declaration_list" | "enumerator_list" | "linkage_specification" | "template_declaration" | "preproc_ifdef" | "preproc_if" | "preproc_else" | "access_specifier" => self.all(n, parent),
            _ => {}
        }
    }

    fn csharp(&mut self, n: Node, parent: &str) {
        let name = field(n, "name");
        match (n.kind(), name) {
            ("using_directive", _) => { let t = self.t(n).trim_start_matches("using").trim().trim_end_matches(';').to_string(); self.import(&t, &t, "") }
            ("namespace_declaration" | "file_scoped_namespace_declaration", Some(x)) => { let t = self.t(x); self.out.package = self.key(t); if field(n, "body").is_some() { self.body(n, "") } }
            ("class_declaration" | "struct_declaration" | "interface_declaration" | "record_declaration" | "enum_declaration", Some(x)) => {
                let own = self.t(x).to_string();
                self.add(x, n, match n.kind() { "interface_declaration" => Kind::Interface, "enum_declaration" => Kind::Enum, _ => Kind::Class }, "", "");
                for k in kids(n) {
                    if k.kind() == "base_list" { for b in kids(k).into_iter().filter(|b| b.is_named()) { let t = self.t(b); self.base(&own, t) } }
                    if k.kind() == "parameter_list" && n.kind() == "record_declaration" { for p in kids(k) { if let Some(x) = field(p, "name") { let ty = self.tf(p, "type"); self.add(x, p, Kind::Field, &own, &ty) } } }
                }
                self.body(n, &own);
            }
            ("method_declaration", Some(x)) => { let ty = self.tf(n, "returns"); self.add(x, n, Kind::Method, parent, &ty) }
            ("property_declaration", Some(x)) => { let ty = self.tf(n, "type"); self.add(x, n, Kind::Field, parent, &ty) }
            ("field_declaration" | "event_field_declaration", _) => for v in kids(n).into_iter().filter(|k| k.kind() == "variable_declaration") {
                let ty = self.tf(v, "type");
                for d in kids(v) { if let Some(x) = field(d, "name").filter(|_| d.kind() == "variable_declarator") { self.add(x, n, Kind::Field, parent, &ty) } }
            },
            ("enum_member_declaration", Some(x)) => self.add(x, n, Kind::Variant, parent, parent),
            ("compilation_unit" | "declaration_list" | "enum_member_declaration_list", _) => self.all(n, parent),
            _ => {}
        }
    }

    fn ruby(&mut self, n: Node, parent: &str) {
        match n.kind() {
            "class" | "module" => if let Some(x) = field(n, "name") {
                let own = bare(self.t(x)).to_string();
                self.put(&own, x, n, if n.kind() == "class" { Kind::Class } else { Kind::Module }, "", "");
                if let Some(s) = field(n, "superclass") { let t = self.t(s).trim_start_matches('<').to_string(); self.base(&own, &t) }
                self.body(n, &own);
            },
            "method" | "singleton_method" => {
                if let Some(x) = field(n, "name") { self.add(x, n, self.member(parent), parent, "") }
                if let Some(b) = field(n, "body") { self.ruby_vars(b, parent) }
            }
            "assignment" => if let Some(x) = field(n, "left").filter(|x| x.kind() == "constant") { let ty = self.value(field(n, "right")); self.add(x, n, Kind::Const, parent, &ty) },
            "call" => {
                let (m, a) = (self.tf(n, "method"), field(n, "arguments").map(kids).unwrap_or_default());
                for x in a {
                    let t = self.t(x).trim_start_matches(':').to_string();
                    match &*m {
                        "attr_accessor" | "attr_reader" | "attr_writer" | "has_many" | "has_one" | "belongs_to" | "scope" if x.kind() == "simple_symbol" => self.put(&t, x, n, Kind::Field, parent, ""),
                        "include" | "extend" | "prepend" => self.base(parent, &t),
                        "require" | "require_relative" => { let t = t.trim_matches(['"', '\'']); self.import(t, t, "") }
                        _ => {}
                    }
                }
            }
            "program" | "body_statement" => self.all(n, parent),
            _ => {}
        }
    }

    fn ruby_vars(&mut self, n: Node, parent: &str) {
        if n.kind() == "assignment" && let Some(x) = field(n, "left").filter(|x| x.kind() == "instance_variable") {
            let name = self.t(x);
            if !self.out.symbols.iter().rev().take(200).any(|s| &*s.name == name && &*s.parent == parent) { let ty = self.value(field(n, "right")); self.add(x, n, Kind::Field, parent, &ty) }
        }
        for k in kids(n) { self.ruby_vars(k, parent) }
    }

    fn lua(&mut self, n: Node, parent: &str) {
        match n.kind() {
            "function_declaration" => if let Some(x) = field(n, "name") {
                let t = self.t(x).to_string();
                let (p, _) = t.rsplit_once(['.', ':']).unwrap_or(("", &t));
                let at = field(x, "field").or(field(x, "method")).unwrap_or(x);
                self.add(at, n, self.member(p), p, "");
            },
            "assignment_statement" => {
                let v = kids(n).into_iter().find(|k| k.kind() == "expression_list").and_then(|v| v.named_child(0));
                for x in kids(n).into_iter().filter(|k| k.kind() == "variable_list").flat_map(kids).filter(|x| x.is_named()) {
                    let t = self.t(x).to_string();
                    if let Some(m) = v.map(|v| self.t(v)).filter(|m| m.starts_with("require")) {
                        let m = m.trim_start_matches("require").trim_matches(['(', ')', ' ', '"', '\'']).to_string();
                        self.import(&t, &m, "");
                    }
                    match t.rsplit_once('.') {
                        Some((p, _)) => { let at = field(x, "field").unwrap_or(x); let ty = self.value(v); self.add(at, n, Kind::Field, p, &ty) }
                        None => {
                            let table = v.is_some_and(|v| v.kind() == "table_constructor");
                            let ty = if table { t.clone() } else { self.value(v) };
                            self.add(x, n, Kind::Var, "", &ty);
                            if table { for f in kids(v.unwrap()) { if let Some(k) = field(f, "name").filter(|k| k.kind() == "identifier") { let ty = self.value(field(f, "value")); self.add(k, f, Kind::Field, &t, &ty) } } }
                        }
                    }
                }
            }
            "chunk" | "variable_declaration" => self.all(n, parent),
            _ => {}
        }
    }

    /// Những ngôn ngữ khai báo phẳng: shell, CSS, SQL, protobuf, Makefile.
    fn other(&mut self, n: Node, parent: &str) {
        let name = field(n, "name");
        let first = || n.named_child(0);
        match n.kind() {
            "function_definition" => if let Some(x) = name { self.add(x, n, Kind::Function, "", "") },
            "variable_assignment" => if let Some(x) = name { if !self.out.symbols.iter().any(|s| *s.name == *self.t(x)) { self.add(x, n, Kind::Var, "", "") } },
            "class_selector" => { for k in kids(n) { if k.kind() == "class_name" { self.add(k, n, Kind::CssClass, "", "") } else { self.other(k, parent) } } }
            "id_name" => self.add(n, n, Kind::CssId, "", ""),
            "keyframes_name" => self.add(n, n, Kind::Const, "", ""),
            "property_name" if self.t(n).starts_with("--") => { let v = n.parent().and_then(|p| p.named_child(1)).map(|v| tidy(self.t(v))).unwrap_or_default(); self.add(n, n, Kind::Var, "", &v) }
            "create_table" | "create_view" | "create_function" | "create_materialized_view" => {
                let Some(x) = kids(n).into_iter().find(|k| k.kind() == "object_reference").and_then(|o| field(o, "name")) else { return };
                let own = self.t(x).trim_matches(['"', '`']).to_string();
                self.add(x, n, if n.kind() == "create_function" { Kind::Function } else { Kind::Class }, "", "");
                self.all(n, &own);
            }
            "column_definition" => if let Some(x) = name { let ty = self.tf(n, "type"); self.add(x, n, Kind::Field, parent, &ty) },
            "message" | "enum" | "service" => {
                let Some(x) = first() else { return };
                let own = self.t(x).to_string();
                self.add(x, n, match n.kind() { "enum" => Kind::Enum, "service" => Kind::Interface, _ => Kind::Class }, "", "");
                self.all(n, &own);
            }
            "rpc" => if let Some(x) = first() { self.add(x, n, Kind::Method, parent, "") },
            "enum_field" => if let Some(x) = first() { self.add(x, n, Kind::Variant, parent, parent) },
            "field" => if let Some(x) = kids(n).into_iter().find(|k| k.kind() == "identifier") { let ty = first().map(|t| tidy(self.t(t))).unwrap_or_default(); self.add(x, n, Kind::Field, parent, &ty) },
            "targets" => for x in kids(n) { if x.kind() == "word" && !self.t(x).starts_with('.') { self.add(x, n, Kind::Function, "", "") } },
            _ => self.all(n, parent),
        }
    }
}

/// Tên gói Go theo đường dẫn: bỏ phần phiên bản ở cuối.
pub fn go_name(path: &str) -> &str {
    let mut parts = path.rsplit('/');
    let last = parts.next().unwrap_or(path);
    let v = last.strip_prefix('v').is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()));
    let last = if v { parts.next().unwrap_or(last) } else { last };
    let last = last.split_once(".v").map_or(last, |x| x.0);
    let last = last.strip_suffix(".go").unwrap_or(last);
    last.strip_prefix("go-").unwrap_or(last)
}

/// Cắt theo dấu `sep` ở ngoài mọi ngoặc.
pub fn split_top(s: &str, sep: char) -> Vec<&str> {
    let (mut out, mut depth, mut from, mut prev) = (vec![], 0i32, 0, ' ');
    for (i, c) in s.char_indices() {
        match c {
            // `<-chan T` của Go.
            '<' if s[i + 1..].starts_with('-') => {}
            '(' | '[' | '{' | '<' => depth += 1,
            '>' if prev == '=' || prev == '-' => {}
            ')' | ']' | '}' | '>' => depth -= 1,
            c if c == sep && depth <= 0 => { out.push(s[from..i].trim()); from = i + c.len_utf8() }
            _ => {}
        }
        prev = c;
    }
    out.push(s[from..].trim());
    out.retain(|s| !s.is_empty());
    out
}

/// Ngôn ngữ chưa có bộ phân tích (Dart, Scala, Elixir…): đọc theo từng dòng khai báo.
fn plain(language: &'static str, text: &str) -> File {
    static TYPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:(?:export|public|private|internal|abstract|sealed|final|base|open|case|data|pub|partial|static|mixin)\s+)*(class|interface|trait|object|enum|struct|mixin|extension(?:\s+type)?|module|defmodule|contract|protocol|record|type|typedef|namespace)\s+([A-Za-z_][\w.]*)([^{]*)").unwrap());
    static FUNC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:(?:export|public|private|protected|internal|override|static|async|inline|pub|local|final|abstract|suspend)\s+)*(?:def|defp|fn|fun|func|function|sub|proc|macro|defmacro|let\s+rec)\s+([A-Za-z_][\w.!?]*)\s*(?:.*?\)\s*(?:->|:)\s*([\w<>\[\], .?]+))?").unwrap());
    static TYPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:@\w+\s+)*(?:(?:static|external|abstract|final|override|public|private|protected|late|const|covariant|required|async)\s+)*([A-Za-z_][\w.]*(?:<[^=;(){}]*>)?\??(?:\[\])?)\s+(?:(get)\s+)?([A-Za-z_]\w*)\s*(\(|=>|=|;|\{)").unwrap());
    static VAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:(?:static|late|private|public|export|pub|implicit|lazy)\s+)*(?:var|val|let|const|final|my|our|dim)\s+([A-Za-z_$]\w*)\s*(?::\s*([\w<>\[\], .?]+?))?\s*(?:=\s*(.{0,120}?))?;?\s*$").unwrap());
    let mut r = Reader::new(language, text);
    let mut stack: Vec<(i32, Arc<str>)> = vec![];
    let (mut depth, mut waiting, mut comment) = (0i32, None::<Arc<str>>, false);
    let ends = matches!(language, "elixir" | "julia" | "crystal" | "nim");
    for (row, line) in text.lines().enumerate() {
        let t = line.trim_start();
        if comment { comment = !t.contains("*/"); continue }
        if t.starts_with("/*") { comment = !t.contains("*/"); continue }
        if t.starts_with("//") || t.starts_with('*') || (t.starts_with('#') && !t.starts_with("#[")) || t.starts_with("--") { continue }
        let parent = stack.last().map(|s| s.1.clone()).unwrap_or_default();
        // Chỉ đọc ở cấp ngoài cùng và ngay trong thân lớp, không vào thân hàm.
        let here = stack.last().map_or(0, |s| s.0);
        let put = |name: &str, kind: Kind, parent: &str, ty: &str, r: &mut Reader| {
            let Some(at) = line.find(name) else { return };
            let exported = !name.starts_with('_') && !t.starts_with("private");
            let s = Symbol { name: r.key(name), kind, parent: r.key(parent), ty: r.key(ty), line: row as u32, col: line[..at].encode_utf16().count() as u32, end: row as u32, exported, default: false };
            r.out.symbols.push(s);
        };
        if depth == here || ends {
            if let Some(m) = t.strip_prefix("import ").or_else(|| t.strip_prefix("export ")).filter(|_| language == "dart") {
                let m = m.split(['\'', '"']).nth(1).unwrap_or("");
                let alias = t.split_once(" as ").and_then(|(_, a)| a.split([';', ' ']).next()).unwrap_or(m);
                r.import(alias, m, "");
            } else if let Some(c) = TYPE.captures(line) {
                let (word, own) = (&c[1], c[2].to_string());
                let extension = word.starts_with("extension");
                let target = c[3].split_once(" on ").map(|x| bare(x.1).to_string());
                let name = if extension { target.clone().unwrap_or(own.clone()) } else { own.clone() };
                let kind = match word { "interface" | "trait" | "protocol" => Kind::Interface, "enum" => Kind::Enum, "module" | "defmodule" | "namespace" => Kind::Module, "type" | "typedef" => Kind::Type, _ => Kind::Class };
                if !extension { put(&own, kind, "", if kind == Kind::Type { c[3].trim_start_matches(['=', ' ']).trim_end_matches(';') } else { "" }, &mut r) }
                let tail = [" extends ", " implements ", " with ", " on "].iter().fold(c[3].to_string(), |s, w| s.replace(w, " , "));
                for b in split_top(&tail, ',').into_iter().filter(|b| !b.starts_with('<')) { if b.starts_with(char::is_uppercase) && !extension { r.base(&own, b) } }
                waiting = Some(r.key(&name));
            } else if let Some(c) = FUNC.captures(line) {
                put(&c[1], if parent.is_empty() { Kind::Function } else { Kind::Method }, &parent, c.get(2).map_or("", |m| m.as_str().trim()), &mut r);
            } else if let Some(c) = VAR.captures(line) {
                let ty = c.get(2).map(|m| m.as_str().to_string()).or_else(|| c.get(3).map(|m| format!("={}", m.as_str().trim_end_matches(';')))).unwrap_or_default();
                put(&c[1], if parent.is_empty() { Kind::Var } else { Kind::Field }, &parent, &ty, &mut r);
            } else if let Some(c) = TYPED.captures(line).filter(|c| !matches!(&c[1], "return" | "const" | "final" | "else" | "new" | "await" | "throw" | "case" | "import" | "package" | "in" | "is" | "yield" | "part" | "library" | "export")) {
                let call = &c[4] == "(" && c.get(2).is_none();
                let kind = match (call, parent.is_empty()) { (true, true) => Kind::Function, (true, false) => Kind::Method, (false, true) => Kind::Var, _ => Kind::Field };
                put(&c[3], kind, &parent, &c[1], &mut r);
            }
        }
        let mut quote = None;
        for c in line.chars() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), _) => {}
                (None, '"' | '\'') => quote = Some(c),
                (None, '{') => { depth += 1; if let Some(w) = waiting.take() { stack.push((depth, w)) } }
                (None, '}') => {
                    if let Some((_, own)) = stack.pop_if(|s| s.0 == depth) && let Some(s) = r.out.symbols.iter_mut().rev().find(|s| s.name == own && s.parent.is_empty()) { s.end = row as u32 }
                    depth -= 1;
                }
                (None, ';') => waiting = None,
                _ => {}
            }
        }
    }
    r.out
}

/// Ngôn ngữ có khai báo để đọc; còn lại (JSON, Markdown…) chỉ nhắc theo từ trong file.
fn indexed(language: &str) -> bool {
    grammar(language).is_some() || matches!(language, "dart" | "scala" | "groovy" | "elixir" | "zig" | "solidity" | "julia" | "perl" | "r" | "powershell" | "haskell" | "erlang" | "clojure" | "nim" | "crystal" | "vb" | "fsharp" | "ocaml")
}

/// Mọi khai báo trong một file.
pub fn read(language: &'static str, path: &Path, text: &str) -> File {
    read_with(language, parse(language, text).as_ref(), path, text)
}

/// Như `read`, khi đã có sẵn cây cú pháp.
pub fn read_with(language: &'static str, tree: Option<&Tree>, path: &Path, text: &str) -> File {
    let Some(tree) = tree else { return if indexed(language) { plain(language, text) } else { File { language, ..Default::default() } } };
    let mut r = Reader::new(language, text);
    r.all(tree.root_node(), "");
    if matches!(language, "vue" | "svelte") && let Some(n) = path.file_stem().and_then(|n| n.to_str()) {
        let s = Symbol { name: r.key(n), kind: Kind::Class, parent: r.key(""), ty: r.key(""), line: 0, col: 0, end: 0, exported: true, default: true };
        r.out.symbols.push(s);
    }
    if path.extension().is_some_and(|e| e == "scss" || e == "sass" || e == "less") {
        static RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^\s*(?:(\$[\w-]+)\s*:|@(?:mixin|function)\s+([\w-]+))").unwrap());
        for c in RE.captures_iter(text) {
            let m = c.get(1).or(c.get(2)).unwrap();
            let line = text[..m.start()].matches('\n').count() as u32;
            let s = Symbol { name: r.key(m.as_str()), kind: if c.get(1).is_some() { Kind::Var } else { Kind::Function }, parent: r.key(""), ty: r.key(""), line, col: 0, end: line, exported: true, default: false };
            r.out.symbols.push(s);
        }
    }
    r.out
}

/// Chỉ mục của một dự án. Đường dẫn tính từ thư mục dự án; thư viện ngoài dùng đường dẫn tuyệt đối.
pub struct Index {
    pub root: PathBuf,
    files: RwLock<HashMap<PathBuf, Arc<File>>>,
    /// Mọi file, để nhắc đường dẫn.
    paths: RwLock<Arc<Vec<PathBuf>>>,
    units: RwLock<Arc<Vec<Unit>>>,
    outside: Mutex<HashMap<PathBuf, Arc<Vec<(PathBuf, Arc<File>)>>>>,
    scanning: Mutex<()>,
    ready: AtomicBool,
}

const MANIFESTS: [&str; 10] = ["package.json", "go.mod", "Cargo.toml", "pyproject.toml", "requirements.txt", "composer.json", "pubspec.yaml", "pom.xml", "build.gradle", "build.gradle.kts"];

impl Index {
    pub fn new(root: &Path) -> Self {
        Self { root: root.into(), files: Default::default(), paths: Default::default(), units: Default::default(), outside: Default::default(), scanning: Mutex::new(()), ready: AtomicBool::new(false) }
    }

    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::Relaxed)
    }

    /// Đọc lại những file đã đổi. Gọi ở luồng nền; gọi chồng thì lần sau bỏ qua.
    /// Trả về các file đã đổi kể từ lượt trước, kèm kiểu đổi của LSP: 1 mới, 2 sửa, 3 mất.
    pub fn scan(&self) -> Vec<(PathBuf, u8)> {
        let Ok(_one) = self.scanning.try_lock() else { return vec![] };
        let changed = Mutex::new(vec![]);
        let paths = crate::files::walk(&self.root, 200_000);
        *self.units.write().unwrap() = Arc::new(units(&self.root, &paths));
        let mut todo: Vec<(&PathBuf, &'static str)> = paths.iter().filter(|p| !foreign(p)).filter_map(|p| {
            let l = crate::files::language(p);
            (indexed(l) && !p.to_str().is_some_and(|s| s.contains(".min."))).then_some((p, l))
        }).collect();
        // Chạm trần thì bỏ file header và file nằm sâu trước, giữ code của dự án.
        todo.sort_by_key(|(p, _)| (p.extension().is_some_and(|e| e == "h"), p.components().count()));
        todo.truncate(MAX_FILES);
        let keep: HashSet<&PathBuf> = todo.iter().map(|x| x.0).collect();
        self.files.write().unwrap().retain(|p, _| { let k = keep.contains(p); if !k { changed.lock().unwrap().push((self.root.join(p), 3)) } k });
        let (next, total) = (AtomicUsize::new(0), AtomicUsize::new(0));
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| while let Some((rel, language)) = todo.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let path = self.root.join(rel);
                    let Ok(m) = path.metadata() else { continue };
                    let modified = m.modified().ok();
                    let old = self.files.read().unwrap().get(*rel).cloned();
                    if let Some(o) = old.as_ref().filter(|o| o.modified == modified) {
                        total.fetch_add(o.symbols.len(), Ordering::Relaxed);
                        continue;
                    }
                    if m.len() > MAX_FILE || total.load(Ordering::Relaxed) > MAX_SYMBOLS { continue }
                    let Ok(text) = std::fs::read_to_string(&path) else { continue };
                    // File đã nén: một dòng dài, không ai gọi tên trong đó.
                    if text.len() > 20_000 && text.len() / text.lines().count().max(1) > 400 { continue }
                    changed.lock().unwrap().push((path, if old.is_some() { 2 } else { 1 }));
                    let mut f = read(language, rel, &text);
                    f.modified = modified;
                    f.symbols.shrink_to_fit();
                    total.fetch_add(f.symbols.len(), Ordering::Relaxed);
                    self.files.write().unwrap().insert((*rel).clone(), Arc::new(f));
                });
            }
        });
        *self.paths.write().unwrap() = Arc::new(paths);
        // Lượt đầu file nào cũng mới, không phải là thay đổi.
        if self.ready.swap(true, Ordering::Relaxed) { changed.into_inner().unwrap() } else { vec![] }
    }

    /// Nạp nội dung đang sửa của một file, kể cả khi chưa lưu.
    pub fn edit(&self, path: &Path, text: &str) {
        let (Ok(rel), language) = (path.strip_prefix(&self.root), crate::files::language(path)) else { return };
        let Some(old) = self.file(rel) else { return };
        // Giữ giờ sửa của bản trên đĩa để lượt quét sau không đọc đè bản cũ lên.
        let file = File { modified: old.modified, ..read(language, rel, text) };
        self.files.write().unwrap().insert(rel.into(), Arc::new(file));
    }

    pub fn file(&self, rel: &Path) -> Option<Arc<File>> {
        self.files.read().unwrap().get(rel).cloned()
    }

    pub fn paths(&self) -> Arc<Vec<PathBuf>> {
        self.paths.read().unwrap().clone()
    }

    pub fn units(&self) -> Arc<Vec<Unit>> {
        self.units.read().unwrap().clone()
    }

    /// Các file cùng họ ngôn ngữ.
    pub fn family(&self, fam: &str) -> Vec<(PathBuf, Arc<File>)> {
        self.files.read().unwrap().iter().filter(|(_, f)| family(f.language) == fam).map(|(p, f)| (p.clone(), f.clone())).collect()
    }

    pub fn count(&self) -> (usize, usize) {
        let f = self.files.read().unwrap();
        (f.len(), f.values().map(|f| f.symbols.len()).sum())
    }

    /// Đọc một gói ngoài dự án (thư viện đã cài) và nhớ lại.
    pub fn outside(&self, key: &Path, list: impl FnOnce() -> Vec<PathBuf>) -> Arc<Vec<(PathBuf, Arc<File>)>> {
        if let Some(v) = self.outside.lock().unwrap().get(key) { return v.clone() }
        let v: Vec<_> = list().into_iter().take(150).filter_map(|p| {
            if p.metadata().ok()?.len() > 2 * MAX_FILE { return None }
            let text = std::fs::read_to_string(&p).ok()?;
            let f = read(crate::files::language(&p), &p, &text);
            Some((p, Arc::new(f)))
        }).collect();
        let v = Arc::new(v);
        let mut all = self.outside.lock().unwrap();
        if all.len() > 60 { all.clear() }
        all.insert(key.into(), v.clone());
        v
    }

    /// Tìm ký hiệu theo tên trong cả dự án.
    pub fn find(&self, query: &str, cap: usize) -> Vec<(PathBuf, Symbol)> {
        let mut out: Vec<(i32, PathBuf, Symbol)> = vec![];
        for (p, f) in self.files.read().unwrap().iter() {
            for s in &f.symbols {
                if let Some(n) = crate::complete::score(query, &s.name) {
                    out.push((n + if s.kind.is_type() { 6 } else if s.kind == Kind::Function { 4 } else { 0 }, p.clone(), s.clone()));
                }
            }
            if out.len() > cap * 40 { trim(&mut out, cap) }
        }
        trim(&mut out, cap);
        out.into_iter().map(|(_, p, s)| (p, s)).collect()
    }
}

fn trim(v: &mut Vec<(i32, PathBuf, Symbol)>, cap: usize) {
    v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.2.name.len().cmp(&b.2.name.len())).then_with(|| (&a.1, a.2.line).cmp(&(&b.1, b.2.line))));
    v.truncate(cap);
}

/// Công cụ và thư viện tải về nằm trong dự án: không phải code của người dùng.
fn foreign(p: &Path) -> bool {
    p.parent().is_some_and(|d| d.components().any(|c| c.as_os_str().to_str().is_some_and(|n| {
        (n.starts_with('.') && n != ".github" && n != ".storybook") || matches!(n, "vendor" | "third_party" | "third-party" | "venv" | "env" | "site-packages" | "__pycache__" | "bower_components" | "DerivedData")
    })))
}

/// Bỏ `.` và `..` mà không đụng tới đĩa.
pub fn normal(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => { out.pop(); }
            c => out.push(c),
        }
    }
    out
}

fn units(root: &Path, paths: &[PathBuf]) -> Vec<Unit> {
    let mut out: Vec<Unit> = vec![];
    for p in paths.iter().filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| MANIFESTS.contains(&n))) {
        let dir = p.parent().unwrap_or(Path::new("")).to_path_buf();
        let text = std::fs::read_to_string(root.join(p)).unwrap_or_default();
        let line = |k: &str| text.lines().find_map(|l| l.trim().strip_prefix(k)).map(|v| v.trim_matches([' ', '=', ':', '"', '\'']).to_string());
        let name = match p.file_name().and_then(|n| n.to_str()) {
            Some("go.mod") => line("module "),
            Some("Cargo.toml") => line("name").map(|n| n.replace('-', "_")),
            Some("pubspec.yaml") => line("name:"),
            Some("package.json" | "composer.json") => serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| v["name"].as_str().map(Into::into)),
            _ => None,
        }.unwrap_or_default();
        let alias = if p.ends_with("package.json") { alias(&root.join(&dir)) } else { vec![] };
        match out.iter_mut().find(|u| u.dir == dir) {
            Some(u) => { if u.name.is_empty() || p.ends_with("go.mod") { u.name = name } if u.alias.is_empty() { u.alias = alias } }
            None => out.push(Unit { dir, name, alias }),
        }
    }
    // Thư mục sâu nhất đứng trước, để lấy ngay gói gần file nhất.
    out.sort_by_key(|u| std::cmp::Reverse(u.dir.components().count()));
    out
}

fn alias(dir: &Path) -> Vec<(String, String)> {
    static PAIR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""([^"\s]+)/\*"\s*:\s*\[\s*"([^"]*?)/?\*""#).unwrap());
    static BASE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""baseUrl"\s*:\s*"([^"]*)""#).unwrap());
    for f in ["tsconfig.json", "tsconfig.app.json", "tsconfig.base.json", "jsconfig.json"] {
        let Ok(t) = std::fs::read_to_string(dir.join(f)) else { continue };
        let base = BASE.captures(&t).map_or(".".into(), |c| c[1].to_string());
        let v: Vec<_> = PAIR.captures_iter(&t).map(|c| (format!("{}/", &c[1]), normal(&Path::new(&base).join(&c[2])).to_string_lossy().replace('\\', "/"))).collect();
        if !v.is_empty() { return v }
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cha.tên:kiểu` của mọi ký hiệu.
    fn all(language: &'static str, text: &str) -> Vec<String> {
        read(language, Path::new("x"), text).symbols.iter().map(|s| format!("{}{}{}{}{}", s.parent, if s.parent.is_empty() { "" } else { "." }, s.name, if s.ty.is_empty() { "" } else { ":" }, s.ty)).collect()
    }

    fn has(language: &'static str, text: &str, want: &[&str]) {
        let v = all(language, text);
        for w in want { assert!(v.iter().any(|x| x == w), "{language}: thiếu {w} trong {v:#?}") }
    }

    #[test]
    fn reads_every_language() {
        has("rust", "pub struct A<T> { pub x: Vec<T> }\nimpl<T> B for A<T> { fn f(&self) -> u8 { 1 } }\nenum E { V(u8) }\nmacro_rules! m { () => {} }", &["A", "A.x:Vec<T>", "A.f:u8", "E.V:E", "m"]);
        has("go", "package p\ntype A struct { X *B; Y, Z int\n C }\ntype I interface { F() int }\nfunc (a *A) G() (B, error) { }\nfunc New() *A { }\nvar V = New()", &["A.X:*B", "A.Y:int", "A.Z:int", "A.C:C", "I.F:int", "A.G:(B, error)", "New:*A", "V:=New()"]);
        has("typescript", "export default class B extends C<D> { private x: D = 1; constructor(private r: R) {} async f(): Promise<U> {} }\nexport const g = (a: A): B => {}\nenum E { V, W = 1 }\ntype T = { a: string }\nexport const api = { users: { list: () => 1 }, get(): X {} }\nexport function useA() { const u = 1; return { u, go: () => 1 } }", &["B.x:D", "B.r:R", "B.f:Promise<U>", "g:B", "E.V:E", "E.W:E", "T.a:string", "api:api", "api.users:api.users", "api.users.list", "api.get:X", "useA:useA()", "useA().u:=u", "useA().go"]);
        has("javascript", "class B extends C { x = 1; f() { this.y = new Q() } }", &["B.x:=1", "B.f", "B.y:=new Q()"]);
        has("python", "class A(B):\n    k: int = 1\n    @property\n    def f(self) -> X:\n        pass\n    def __init__(self, r: Repo):\n        self.r = r\n        self.q = Foo()\nZ = 1\n", &["A", "A.k:int", "A.f:X", "A.r:Repo", "A.q:=Foo()", "Z:=1"]);
        has("php", "<?php namespace A\\B; class E extends F { private ?H $h; const K = 1; public function __construct(private R $r) {} function f(): X {} } enum S: string { case A = 'a'; }", &["E.h:?H", "E.K", "E.r:R", "E.f:X", "S.A:S"]);
        has("java", "package a.b; public class A extends B { private final R r = null; X f(int a) { } enum E { V } } record Q(int x) {}", &["A.r:R", "A.f:X", "E.V:E", "Q.x:int"]);
        has("kotlin", "class A(private val r: R, y: Int) : B() { val z: Z = 1\n fun f(a: Int): X = 1 }\nobject O { val q = R() }\nfun String.up(): Int { }\nenum class E { V }", &["A.r:R", "A.z:Z", "A.f:X", "O.q:=R()", "String.up:Int", "E.V:E"]);
        has("swift", "class A: B { let r: R\n func f(a: Int) -> X { } }\nextension A { func g() {} }\nprotocol P { func h() }\nenum E { case v }", &["A.r:R", "A.f:X", "A.g", "P.h", "E.v:E"]);
        has("cpp", "#define M(x) 1\nnamespace n { class A : public B { public: int x; std::vector<C> f(int a); }; }\nint n::A::g() { }\nenum class E { V };\ntypedef struct { int q; } T;", &["M", "n", "A.x:int", "A.f:std::vector<C>", "A.g:int", "E.V:E", "T.q:int", "T"]);
        has("csharp", "namespace A.B; public class C : D { private readonly R _r; public X P { get; set; } public Task<Y> F(int a) { } } enum G { V }", &["C._r:R", "C.P:X", "C.F:Task<Y>", "G.V:G"]);
        has("ruby", "module M\n class A < B\n attr_accessor :x\n def f(a)\n @z = 1\n end\n end\nend", &["M", "A", "A.x", "A.f", "A.@z:=1"]);
        has("lua", "local M = {}\nfunction M.f(a) end\nfunction M:g() end\nlocal function h() end", &["M:M", "M.f", "M.g", "h"]);
        has("bash", "A=1\nf() { :; }", &["A", "f"]);
        has("css", ".a .b:hover, #c { --v: 1; color: red }", &["a", "b", "c", "--v:1"]);
        has("sql", "CREATE TABLE users (id INT PRIMARY KEY, name TEXT);", &["users", "users.id:INT", "users.name:TEXT"]);
        has("proto", "syntax = \"proto3\"; message A { B b = 1; } service S { rpc F(A) returns (B); }", &["A.b:B", "S.F"]);
        has("make", "X = 1\nall: a b\n\techo\n", &["X", "all"]);
        has("dart", "class A extends B {\n  final Repo repo;\n  Future<User> load(int id) async {\n    var inner = 1;\n  }\n  int get size => 1;\n}\nvoid main() {\n}\n", &["A", "A.repo:Repo", "A.load:Future<User>", "A.size:int", "main:void"]);
        assert!(!all("dart", "class A {\n  void f() {\n    var inner = 1;\n  }\n}\n").iter().any(|s| s.contains("inner")));
        has("vue", "<template><b>x</b></template>\n<script setup lang=\"ts\">\nconst count = ref(0)\nfunction go(): void {}\n</script>", &["count:=ref(0)", "go:void", "x"]);
    }

    #[test]
    fn reads_imports() {
        let v = |l, t| read(l, Path::new("x"), t).imports.iter().map(|i| format!("{}={}#{}", i.name, i.module, i.item)).collect::<Vec<_>>();
        assert_eq!(v("typescript", "import D, { a as b, c } from './m'\nimport * as N from 'n'"), ["D=./m#default", "b=./m#a", "c=./m#c", "N=n#"]);
        assert_eq!(v("rust", "use a::{b::C, d as E};\nuse std::fmt;"), ["C=a::b#C", "E=a#d", "fmt=std#fmt"]);
        assert_eq!(v("go", "package p\nimport (\n\"fmt\"\nx \"a/b\"\n\"c/v2\"\n)"), ["fmt=fmt#", "x=a/b#", "c=c/v2#"]);
        assert_eq!(v("python", "import os\nfrom .a import b as c, d"), ["os=os#", "c=.a#b", "d=.a#d"]);
        assert_eq!(v("php", "<?php use A\\B\\C; use D\\{E, F as G};"), ["C=A\\B#C", "E=D#E", "G=D#F"]);
        assert_eq!(v("java", "import a.b.C;"), ["C=a.b#C"]);
    }
}
