//! Tìm mọi chỗ dùng một ký hiệu và đổi tên nó trên cả dự án. Mỗi chỗ trùng chữ đều được
//! lần về nơi khai báo; chỉ chỗ dẫn về đúng ký hiệu mới tính là chắc chắn.
use super::*;
use crate::symbols::{field, kids};
use anyhow::{Result, bail};
use std::collections::BTreeMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
    pub len: u32,
    /// Cả dòng chứa nó, đã bỏ khoảng trắng hai đầu.
    pub text: String,
    /// Đã lần được về đúng ký hiệu; không thì chỉ là trùng tên và có thể đúng.
    pub sure: bool,
    form: Form,
}

/// Cách thay ở chỗ viết tắt `{ tên }`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Form { Plain, Key, Value }

#[derive(Debug, Default)]
pub struct Found {
    pub name: String,
    pub uses: Vec<Use>,
    /// Khai báo ở thư viện ngoài dự án.
    pub outside: bool,
    /// Tên mới đã có ở một chỗ bị ảnh hưởng.
    clash: Option<Place>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub line: u32,
    pub col: u32,
    pub len: u32,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct Rename {
    pub sure: BTreeMap<PathBuf, Vec<Edit>>,
    /// Trùng tên nhưng không biết chắc kiểu của vế trước.
    pub maybe: BTreeMap<PathBuf, Vec<Edit>>,
    pub clash: Option<Place>,
}

type Key = (PathBuf, u32, u32);

pub(super) struct Aim {
    pub hits: Vec<Hit>,
    pub sure: bool,
    local: bool,
    member: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Role { Key, Both }

fn aim(hits: Vec<Hit>, sure: bool) -> Aim {
    Aim { hits, sure, local: false, member: false }
}

fn up<'t>(n: Node<'t>, kinds: &[&str]) -> Option<Node<'t>> {
    let mut p = n.parent();
    while let Some(x) = p && !kinds.contains(&x.kind()) { p = x.parent() }
    p
}

impl Eye<'_> {
    fn src(&self, n: Node) -> &str {
        self.r.text.get(n.byte_range()).unwrap_or("")
    }

    fn node(&self, from: usize, end: usize) -> Option<Node<'_>> {
        self.tree.as_ref()?.root_node().descendant_for_byte_range(from, end).filter(|n| n.byte_range() == (from..end))
    }

    /// Tên này là khoá của một đối tượng, tham số gọi theo tên… chứ không phải một biến.
    fn role(&self, n: Node) -> Option<Role> {
        let p = n.parent()?;
        let first = p.child(0).is_some_and(|c| c.id() == n.id());
        let named = |f: &str| field(p, f).is_some_and(|c| c.id() == n.id());
        match (self.fam, n.kind(), p.kind()) {
            ("js", "shorthand_property_identifier" | "shorthand_property_identifier_pattern", _) => Some(Role::Both),
            ("js", "property_identifier" | "private_property_identifier", k) if k != "member_expression" => Some(Role::Key),
            ("rust", "shorthand_field_identifier", _) | ("rust", _, "shorthand_field_initializer") => Some(Role::Both),
            ("rust", "field_identifier", "field_initializer" | "field_pattern") => Some(Role::Key),
            ("rust", _, "token_tree") => {
                let t = self.r.text;
                let (next, prev) = (t[n.end_byte()..].trim_start(), t[..n.start_byte()].trim_end());
                (next.starts_with(':') && !next.starts_with("::") && prev.ends_with(['{', ','])).then_some(Role::Key)
            }
            ("go", _, "literal_element") => {
                p.parent().filter(|k| k.kind() == "keyed_element" && k.child(0).is_some_and(|c| c.id() == p.id()))?;
                (!self.elided(p).is_some_and(|t| t.starts_with("map[") || t.starts_with('['))).then_some(Role::Key)
            }
            ("go", "field_identifier", k) if k != "selector_expression" => Some(Role::Key),
            ("python", _, "keyword_argument") if named("name") => Some(Role::Key),
            ("jvm", _, "value_argument") if first && p.child(1).is_some_and(|c| c.kind() == "=") => Some(Role::Key),
            ("jvm", _, "element_value_pair") if first => Some(Role::Key),
            ("csharp", _, "argument" | "name_colon" | "name_equals") if named("name") || p.kind() != "argument" => Some(Role::Key),
            ("csharp", _, "assignment_expression") if named("left") && p.parent().is_some_and(|x| x.kind() == "initializer_expression") => Some(Role::Key),
            ("php", _, "argument") if named("name") => Some(Role::Key),
            ("swift", _, "value_argument_label") => Some(Role::Key),
            ("ruby", "hash_key_symbol", _) => Some(Role::Key),
            ("c", "field_identifier", k) if !matches!(k, "field_expression" | "function_declarator") => Some(Role::Key),
            _ => None,
        }
    }

    /// Go: kiểu của cặp ngoặc chứa phần tử này. `map[string][]T{"a": {{Trường: 1}}}` chỉ ghi kiểu ở ngoài cùng.
    fn elided(&self, n: Node) -> Option<String> {
        let (mut v, mut skip) = (up(n, &["literal_value"])?, 0);
        loop {
            let c = v.parent()?;
            if c.kind() == "composite_literal" {
                let mut t = self.src(field(c, "type")?).trim();
                for _ in 0..skip { t = t.strip_prefix("map").unwrap_or(t).strip_prefix('[').and_then(|r| r.get(r.find(']')? + 1..))?.trim().trim_start_matches('*') }
                return Some(t.into());
            }
            (v, skip) = (up(c, &["literal_value"])?, skip + 1);
        }
    }

    /// Tham số thứ `i`, hoặc mang tên `name`, trong chữ ký của một hàm.
    fn param(&self, h: &Hit, name: &str) -> Option<Hit> {
        let text = self.text(&h.path);
        let start: usize = text.split_inclusive('\n').take(h.sym.line as usize).map(str::len).sum();
        let at = start + text[start..].find(&*h.sym.name)? + h.sym.name.len();
        let at = at + text[at..].len() - after_generics(&text[at..]).len();
        let open = at + text[at..].find('(').filter(|i| *i < 80)?;
        let c = open + close(&text[open..])?;
        let i = open + words(&text[open..c], name).next()?;
        let line = text[..i].matches('\n').count() as u32;
        let col = text[text[..i].rfind('\n').map_or(0, |x| x + 1)..i].encode_utf16().count() as u32;
        Some(Hit { path: h.path.clone(), sym: Symbol { name: name.into(), kind: Kind::Var, parent: "".into(), ty: "".into(), line, col, end: line, exported: false, default: false } })
    }

    fn param_type(&self, h: &Hit, i: usize) -> Option<Ty> {
        let (params, _) = self.describe(h);
        let p = split_top(params.strip_prefix('(')?.strip_suffix(')')?, ',').get(i)?.trim().to_string();
        // `({ a, b }: Props)`: dấu hai chấm sau ngoặc.
        let from = if p.starts_with(['{', '[']) { close(&p)? + 1 } else { 0 };
        let ty = p[from..].split_once(':')?.1.split(" = ").next()?.trim();
        Some(Ty::Named(ty.into(), h.path.clone()))
    }

    /// Hàm hoặc lớp được gọi.
    fn callee(&self, call: Node) -> Option<Hit> {
        let f = field(call, "function").or(field(call, "constructor")).or(field(call, "type")).or(field(call, "name")).or_else(|| call.named_child(0))?;
        let end = f.end_byte();
        let from = self.r.text[..end].char_indices().rev().take_while(|(_, c)| word(*c)).last().map(|x| x.0)?;
        let a = self.at(from, end);
        a.hits.into_iter().next().filter(|_| a.sure)
    }

    /// Kiểu mà nơi chứa biểu thức này đang chờ.
    fn expect(&self, n: Node, depth: u32) -> Option<Ty> {
        if depth == 0 { return None }
        let p = n.parent()?;
        let named = |t: Node| Some(Ty::Named(self.src(t).trim_start_matches([':', ' ']).to_string(), self.rel.clone()));
        match p.kind() {
            "variable_declarator" | "public_field_definition" | "required_parameter" | "optional_parameter" => named(field(p, "type")?),
            "as_expression" | "satisfies_expression" => named(p.named_child(1)?),
            "return_statement" | "arrow_function" => {
                let f = if p.kind() == "arrow_function" { p } else { up(p, &["arrow_function", "function_declaration", "method_definition", "function_expression"])? };
                Some(self.awaited(named(field(f, "return_type")?)?))
            }
            "parenthesized_expression" | "ternary_expression" | "binary_expression" => self.expect(p, depth - 1),
            "array" => self.inner(self.expect(p, depth - 1)?, false),
            "pair" => { let t = self.expect(p.parent()?, depth - 1)?; self.step(&t, self.src(field(p, "key")?)) }
            "assignment_expression" => self.eval(self.src(field(p, "left")?), &self.ctx()),
            "arguments" => {
                let i = kids(p).into_iter().filter(|k| k.is_named() && k.kind() != "comment").position(|k| k.id() == n.id())?;
                self.param_type(&self.callee(p.parent()?)?, i)
            }
            _ => None,
        }
    }

    /// Kiểu có khai báo trong dự án, và mọi lớp cha của nó cũng vậy: danh sách thành viên là đủ.
    pub(super) fn known(&self, t: &Ty) -> bool {
        let Ty::Named(s, from) = t else { return false };
        let key = (s.clone(), from.clone());
        if let Some(x) = self.known.borrow().get(&key) { return *x }
        let x = self.whole(s, from);
        self.known.borrow_mut().insert(key, x);
        x
    }

    fn whole(&self, s: &str, from: &Path) -> bool {
        let (s, from) = self.alias(&peel(s), from);
        let mut todo = vec![(s, from)];
        let mut seen = HashSet::new();
        while let Some((n, p)) = todo.pop() {
            let Some(h) = self.def(&n, &p) else { return false };
            if !h.sym.kind.is_type() || h.path.is_absolute() || (h.sym.kind == Kind::Type && !h.sym.ty.is_empty()) { return false }
            if !seen.insert((h.path.clone(), h.sym.name.clone())) { continue }
            for (q, f) in self.files.iter().filter(|(q, _)| *q == h.path || !matches!(self.fam, "js" | "python" | "php")) {
                todo.extend(f.bases.iter().filter(|b| *b.0 == *h.sym.name).map(|b| (b.1.to_string(), q.clone())));
            }
            if seen.len() > 30 { return false }
        }
        true
    }

    /// Trường hoặc tham số mà một khoá nói tới.
    fn key(&self, n: Node) -> Aim {
        let name = self.src(n);
        let Some(p) = n.parent() else { return aim(vec![], false) };
        let of = |at: usize| match &self.locals.iter().rev().find(|l| l.at == at)?.of { Of::Prop(o, _) => self.of(o, &self.ctx()), _ => None };
        let here = |s: &str| Some(Ty::Named(if s == "Self" { self.class.clone() } else { s.to_string() }, self.rel.clone()));
        let ty = match (self.fam, n.kind(), p.kind()) {
            ("js", "shorthand_property_identifier_pattern", _) => of(n.start_byte()),
            ("js", _, "pair_pattern") => field(p, "value").and_then(|v| of(field(v, "left").unwrap_or(v).start_byte())),
            ("js", _, "jsx_attribute") => p.parent().and_then(|t| field(t, "name")).filter(|t| self.src(*t).starts_with(char::is_uppercase)).and_then(|t| {
                let a = self.at(t.start_byte(), t.end_byte());
                let h = a.hits.first().filter(|_| a.sure)?;
                self.param_type(h, 0).or_else(|| if h.sym.ty.contains("FC<") || h.sym.ty.contains("Component<") { self.inner(Ty::Named(h.sym.ty.to_string(), h.path.clone()), false) } else { None })
            }),
            ("js", _, "pair" | "method_definition") => p.parent().and_then(|o| self.expect(o, 5)),
            ("js", "shorthand_property_identifier", _) => self.expect(p, 5),
            ("rust", _, "field_initializer" | "shorthand_field_initializer") => up(p, &["struct_expression"]).and_then(|s| field(s, "name")).and_then(|t| here(self.src(t))),
            ("rust", _, "field_pattern") => up(p, &["struct_pattern"]).and_then(|s| field(s, "type")).and_then(|t| here(self.src(t))),
            ("go", _, "literal_element") => self.elided(p).and_then(|t| here(&t)),
            ("csharp", _, "assignment_expression") => up(p, &["object_creation_expression"]).and_then(|c| field(c, "type")).and_then(|t| here(self.src(t))),
            ("python" | "jvm" | "csharp" | "php", _, _) => {
                let call = up(p, &["call", "call_expression", "invocation_expression", "object_creation_expression", "function_call_expression", "member_call_expression", "scoped_call_expression"]);
                let Some(h) = call.and_then(|c| self.callee(c)) else { return aim(vec![], false) };
                if h.sym.kind.callable() { let v: Vec<_> = self.param(&h, name).into_iter().collect(); return aim(v, true) }
                // Gọi lớp: tham số của hàm dựng, hoặc trường của dataclass.
                let all = self.members(&Ty::Named(h.sym.name.to_string(), h.path.clone()));
                if let Some(p) = all.iter().find(|m| matches!(&*m.sym.name, "__init__" | "__construct")).and_then(|m| self.param(m, name)) { return aim(vec![p], true) }
                Some(Ty::Named(h.sym.name.to_string(), h.path.clone()))
            }
            _ => None,
        };
        let Some(ty) = ty else { return aim(vec![], false) };
        let hits: Vec<_> = self.members(&ty).into_iter().filter(|h| *h.sym.name == *name).collect();
        let sure = !hits.is_empty() || self.known(&ty);
        aim(hits, sure)
    }

    fn local(&self, l: &Local) -> Aim {
        let l = origin(&self.locals, l, self.fam);
        let (line, col) = self.spot(l.at);
        // Biến ở cấp ngoài cùng, trường của lớp: đã có trong chỉ mục.
        if let Some(s) = self.here.symbols.iter().find(|s| s.line == line && s.col == col && !l.function) { return aim(vec![Hit { path: self.rel.clone(), sym: s.clone() }], true) }
        let ty = match self.of(&l.of, &self.ctx()) { Some(Ty::Named(s, _)) => s, _ => String::new() };
        let sym = Symbol { name: l.name.trim_start_matches('$').into(), kind: if l.function { Kind::Function } else { Kind::Var }, parent: "".into(), ty: ty.as_str().into(), line, col, end: line, exported: false, default: false };
        Aim { local: true, ..aim(vec![Hit { path: self.rel.clone(), sym }], true) }
    }

    /// Tên ở `from..end` trỏ tới khai báo nào.
    pub(super) fn at(&self, from: usize, end: usize) -> Aim {
        let t = self.r.text;
        let name = &t[from..end];
        let key = name.trim_start_matches('$');
        let one = |h: Hit| aim(vec![h], true);
        let node = self.node(from, end);
        let role = node.and_then(|n| self.role(n));
        let (line, col) = self.spot(from);
        // Chính là chỗ khai báo. Hàm dựng mang tên lớp thì tính là lớp.
        if role != Some(Role::Both) && let Some(s) = self.here.symbols.iter().find(|s| s.line == line && s.col == col && *s.name == *key && (s.name != s.parent || matches!(self.fam, "go" | "rust" | "python" | "js"))) { return one(Hit { path: self.rel.clone(), sym: s.clone() }) }
        if role == Some(Role::Key) && let Some(n) = node { return self.key(n) }
        let ctx = self.ctx();
        let head = t[..from].trim_end();
        let member = head.ends_with("?.") || head.ends_with("->") || head.ends_with("::") || (head.ends_with('.') && !head.ends_with(".."));
        if member {
            let end = head.trim_end_matches(['?', '.', ':', '-', '>']).len();
            let recv = t[expression(t, end)..end].trim();
            match self.eval(recv, &ctx) {
                Some(Ty::Module(m, p, f)) => {
                    let found: Vec<_> = self.exported(&f, name, 4).into_iter().collect();
                    // `use crate::a::b`: b là module con.
                    let sep = if self.fam == "rust" { "::" } else { "." };
                    let known = !found.is_empty() || !f.is_empty() || !self.module(&format!("{m}{sep}{name}"), &p).is_empty();
                    return Aim { member: true, ..aim(found, known) };
                }
                Some(ty) => {
                    let found: Vec<_> = self.members(&ty).into_iter().filter(|h| *h.sym.name == *key).collect();
                    if !found.is_empty() { return Aim { member: true, ..aim(found, true) } }
                    if bare(recv) == name && let Some(h) = self.def(name, &self.rel) { return one(h) }
                    if self.known(&ty) || self.builtin(&match &ty { Ty::Named(s, _) => peel(s), _ => String::new() }).split(' ').any(|m| m.split(['(', ':']).next() == Some(name)) { return Aim { member: true, ..aim(vec![], true) } }
                }
                None => {}
            }
            let mut v = self.global(name, &self.rel, |s| !s.parent.is_empty());
            v.truncate(8);
            return Aim { member: true, ..aim(v, false) };
        }
        if let Some(l) = self.locals.iter().rev().find(|l| l.name == name) { return self.local(l) }
        if let Some(h) = (!self.class.is_empty()).then(|| self.members(&Ty::Named(self.class.clone(), self.rel.clone())).into_iter().find(|h| *h.sym.name == *key)).flatten().filter(|_| !matches!(self.fam, "js" | "python" | "go" | "rust" | "php" | "lua")) { return one(h) }
        match self.named(key, &ctx) {
            Some(Ok(h)) => {
                // Ngôn ngữ thấy nhau không cần import: trùng tên ở nhiều file thì không chắc là cái nào.
                let vague = !matches!(self.fam, "js" | "python" | "go" | "rust" | "php" | "jvm" | "c") && h.path != self.rel && self.global(key, &self.rel, |s| s.parent.is_empty() && s.kind != Kind::Module).len() > 1;
                return aim(vec![h], !vague);
            }
            Some(Err(Ty::Module(_, _, f))) => return aim(f.first().map(|(p, _)| Hit { path: p.clone(), sym: Symbol { name: key.into(), kind: Kind::Module, parent: "".into(), ty: "".into(), line: 0, col: 0, end: 0, exported: true, default: false } }).into_iter().collect(), true),
            _ => {}
        }
        // `import { tên as khác }`.
        if let Some(h) = self.here.imports.iter().filter(|i| *i.item == *key && i.name != i.item).find_map(|i| self.exported(&self.module(&i.module, &self.rel), key, 4)) { return one(h) }
        // Lớp CSS bấm từ HTML/JSX.
        let mut v = self.global(key, &self.rel, |_| true);
        if v.is_empty() { v = self.r.index.family("css").iter().flat_map(|(p, f)| f.symbols.iter().filter(|s| *s.name == *key).map(|s| Hit { path: p.clone(), sym: s.clone() })).collect() }
        v.truncate(8);
        aim(v, false)
    }

    /// Đầu và cuối của tên dưới con trỏ.
    pub(super) fn under(&self) -> (usize, usize) {
        let t = self.r.text;
        let ok = |c: char| word(c) || matches!(c, '$' | '@') || (c == '-' && self.fam == "css");
        let from = t[..self.offset].char_indices().rev().take_while(|x| ok(x.1)).last().map_or(self.offset, |x| x.0);
        (from, t[self.offset..].find(|c: char| !ok(c)).map_or(t.len(), |i| self.offset + i))
    }

    pub(super) fn resolve(&self) -> Aim {
        let (from, end) = self.under();
        if from == end { return aim(vec![], false) }
        // Bấm vào `{ tên }` khi tách đối tượng: người dùng muốn tới trường gốc.
        if let Some(n) = self.node(from, end).filter(|n| n.kind().ends_with("_pattern") || n.kind() == "shorthand_field_identifier") && self.role(n) == Some(Role::Both) {
            let a = self.key(n);
            if !a.hits.is_empty() { return a }
        }
        self.at(from, end)
    }

    fn mark(&self, h: &Hit) -> Key {
        // Nạp chồng và khai báo lặp tính là một.
        if self.fam != "rust" && !h.path.is_absolute() && let Some((_, f)) = self.get(&h.path) && f.symbols.iter().any(|s| s.line == h.sym.line && s.col == h.sym.col)
            && let Some(s) = f.symbols.iter().find(|s| s.name == h.sym.name && s.parent == h.sym.parent && (s.kind.is_type() == h.sym.kind.is_type() || self.fam == "js")) { return (h.path.clone(), s.line, s.col) }
        (h.path.clone(), h.sym.line, h.sym.col)
    }

    /// Lớp chứa một thành viên và những lớp cùng khai báo hoặc ghi đè nó.
    /// `true` khi có lớp cha nằm ngoài dự án.
    fn group(&self, h: &Hit) -> (Vec<Key>, bool) {
        let mut out = vec![self.mark(h)];
        if h.path.is_absolute() { return (out, true) }
        let name = &h.sym.name;
        // Go: trường nhúng `struct { Engine }` mang tên kiểu của nó, đổi kiểu là đổi cả trường.
        if self.fam == "go" && h.sym.kind == Kind::Field && self.embedded(h) && let Some(d) = self.def(h.sym.ty.trim_start_matches('*'), &h.path).filter(|d| d.sym.kind.is_type() && !d.path.is_absolute()) { return self.group(&d) }
        if self.fam == "go" && h.sym.kind.is_type() {
            for (p, f) in self.files.iter() {
                for s in f.symbols.iter().filter(|s| s.kind == Kind::Field && s.name == *name && bare(&s.ty) == &**name) {
                    let e = Hit { path: p.clone(), sym: s.clone() };
                    if self.embedded(&e) && self.def(s.ty.trim_start_matches('*'), p).is_some_and(|d| d.path == h.path && d.sym.line == h.sym.line) { out.push(self.mark(&e)) }
                }
            }
        }
        if h.sym.parent.is_empty() {
            if self.fam == "c" || (self.fam == "csharp" && h.sym.kind.is_type()) {
                let all = self.global(name, &h.path, |s| s.parent.is_empty() && s.kind.is_type() == h.sym.kind.is_type());
                out.extend(all.iter().map(|h| self.mark(h)));
            }
            return (out, false);
        }
        let own = |c: &str, p: &Path| { let mut v = vec![]; self.gather(c, p, &mut v); v.retain(|m| m.sym.name == *name); v };
        let start = self.def(&h.sym.parent, &h.path).map_or((h.sym.parent.to_string(), h.path.clone()), |d| (d.sym.name.to_string(), d.path));
        out.extend(own(&start.0, &start.1).iter().map(|m| self.mark(m)));
        let bases: Vec<(&str, &str, &PathBuf)> = self.files.iter().flat_map(|(p, f)| f.bases.iter().map(move |b| (&*b.0, &*b.1, p))).collect();
        let (mut foreign, mut tops, mut seen, mut todo) = (false, vec![start.clone()], HashSet::from([start.clone()]), vec![start]);
        while let Some((c, p)) = todo.pop() {
            for (_, b, q) in bases.iter().filter(|b| b.0 == c && (b.2 == &p || !matches!(self.fam, "js" | "python" | "php"))) {
                self.budget.set(3000);
                let Some(d) = self.def(b, q) else { foreign = true; continue };
                let d = (d.sym.name.to_string(), d.path);
                if !seen.insert(d.clone()) || seen.len() > 60 { continue }
                let v = own(&d.0, &d.1);
                if !v.is_empty() { out.extend(v.iter().map(|m| self.mark(m))); tops.push(d.clone()) }
                todo.push(d);
            }
        }
        // Đi xuống từ những lớp thật sự khai báo tên này.
        let (mut seen, mut todo) = (HashSet::new(), tops);
        while let Some((c, p)) = todo.pop() {
            if !seen.insert((c.clone(), p.clone())) || seen.len() > 400 { continue }
            for (child, _, q) in bases.iter().filter(|b| b.1 == c || self.fam == "go" && bare(b.1) == c) {
                self.budget.set(3000);
                if self.def(&c, q).is_some_and(|d| d.path != p) { continue }
                out.extend(own(child, q).iter().map(|m| self.mark(m)));
                todo.push((child.to_string(), (*q).clone()));
            }
        }
        if self.fam == "go" && h.sym.kind == Kind::Method { out.extend(self.go_interfaces(h)) }
        out.sort();
        out.dedup();
        (out, foreign)
    }

    fn embedded(&self, h: &Hit) -> bool {
        let text = self.text(&h.path);
        let after = text.lines().nth(h.sym.line as usize).and_then(|l| l.get(h.sym.col as usize + h.sym.name.len()..)).unwrap_or("x").trim_start();
        after.is_empty() || after.starts_with(['`', '/', '}', ';', '['])  && !after.starts_with("[]")
    }

    /// Go không khai báo `implements`: so tập hàm của interface với của struct.
    fn go_interfaces(&self, h: &Hit) -> Vec<Key> {
        let with: Vec<Hit> = self.files.iter().filter(|(p, _)| self.reachable(p) || self.unit(p).map(|u| &u.dir) == self.unit(&h.path).map(|u| &u.dir))
            .flat_map(|(p, f)| f.symbols.iter().filter(|s| s.name == h.sym.name && s.kind == Kind::Method && !s.parent.is_empty()).map(|s| Hit { path: p.clone(), sym: s.clone() })).collect();
        // Trùng tên chưa đủ, chữ ký cũng phải khớp: `List() []A` và `List(id string) []B` là hai chuyện.
        let form = |m: &Hit| {
            let (p, _) = self.describe(m);
            let n = split_top(p.trim_matches(['(', ')']), ',').iter().filter(|x| !x.trim().is_empty()).count();
            let r: String = m.sym.ty.split(|c: char| !word(c) && c != '.').map(|w| w.rsplit('.').next().unwrap_or(w)).collect::<Vec<_>>().join(" ");
            (n, r)
        };
        let want = form(h);
        let with: Vec<Hit> = with.into_iter().filter(|m| form(m) == want).collect();
        let methods = |m: &Hit| { let mut v = vec![]; self.gather(&m.sym.parent, &m.path, &mut v); v.into_iter().filter(|x| x.sym.kind == Kind::Method).map(|x| x.sym.name).collect::<HashSet<_>>() };
        let face = |m: &Hit| self.def(&m.sym.parent, &m.path).is_some_and(|d| d.sym.kind == Kind::Interface);
        let (faces, types): (Vec<_>, Vec<_>) = with.iter().partition(|m| face(m));
        let mine = methods(h);
        let faces: Vec<_> = faces.into_iter().filter(|i| if face(h) { self.mark(i) == self.mark(h) } else { methods(i).is_subset(&mine) }).collect();
        types.into_iter().filter(|t| { let m = methods(t); faces.iter().any(|i| methods(i).is_subset(&m)) }).chain(faces.iter().copied()).map(|m| self.mark(m)).collect()
    }
}

struct Aimed<'a> {
    name: &'a str,
    keys: &'a [Key],
    member: bool,
    local: bool,
    new: Option<&'a str>,
}

/// Các chỗ dùng trong một file.
fn scan(eye: &mut Eye, a: &Aimed) -> (Vec<Use>, Option<Place>) {
    let t = eye.r.text;
    let (mut out, mut clash) = (vec![], None);
    for at in words(t, a.name).collect::<Vec<_>>() {
        let end = at + a.name.len();
        // `$tên` và `@tên` là một tên trọn vẹn.
        let mut from = at;
        while from > 0 && matches!(t.as_bytes()[from - 1], b'$' | b'@') && matches!(eye.fam, "php" | "ruby" | "bash") { from -= 1 }
        if eye.fam == "css" && (t[..at].ends_with('-') || t[end..].starts_with('-')) { continue }
        if eye.fam == "js" && (t[..at].ends_with('$') || t[end..].starts_with('$')) { continue }
        let mut tries = vec![];
        let node = eye.node(at, end).or_else(|| eye.node(from, end));
        let script = |i: usize| !matches!(eye.r.language, "vue" | "svelte") || t[..i].rfind("<script").is_some_and(|s| !t[s..i].contains("</script"));
        if eye.tree.is_some() && script(at) {
            let role = match node {
                Some(n) if ["string", "comment", "char", "text", "escape", "content"].iter().any(|w| n.kind().contains(w)) => continue,
                Some(n) => eye.role(n),
                // `println!("{tên}")` trong Rust.
                None if eye.fam == "rust" && t[..at].ends_with('{') && !t[..at].ends_with("{{") && t[end..].starts_with(['}', ':']) => None,
                None => continue,
            };
            eye.look(end);
            match role {
                Some(Role::Key) => tries.push((Aim { member: true, ..eye.at(from, end) }, Form::Plain)),
                Some(Role::Both) => { tries.push((eye.at(from, end), Form::Value)); if a.member && let Some(n) = eye.node(at, end).or_else(|| eye.node(from, end)) { tries.push((Aim { member: true, ..eye.key(n) }, Form::Key)) } }
                None => tries.push((eye.at(from, end), Form::Plain)),
            }
        } else {
            if spot(t, at, eye.fam) != Spot::Code { continue }
            eye.look(end);
            tries.push((eye.at(from, end), Form::Plain));
        }
        let hit = |x: &Aim| x.hits.iter().any(|h| a.keys.contains(&eye.mark(h)));
        let found = match tries.iter().find(|x| x.0.sure && hit(&x.0)) {
            Some(x) => Some((true, x.1)),
            // Không rõ kiểu của vế trước: trùng tên thành viên thì có thể đúng.
            None => tries.iter().find(|x| !x.0.sure && !a.local && if a.member { x.0.member } else { !x.0.member && hit(&x.0) }).map(|x| (false, x.1)),
        };
        let Some((sure, form)) = found else { continue };
        let (line, col) = eye.spot(at);
        let start = eye.lines[line as usize];
        if let Some(new) = a.new && clash.is_none() && sure && !a.member && (eye.locals.iter().any(|l| l.name.trim_start_matches('$') == new) || eye.here.imports.iter().any(|i| *i.name == *new) || eye.here.symbols.iter().any(|s| *s.name == *new && s.parent.is_empty())) {
            clash = Some(Place { path: eye.r.path.into(), line, col, len: 0 });
        }
        out.push(Use { path: eye.r.path.into(), line, col, len: a.name.encode_utf16().count() as u32, text: t[start..].lines().next().unwrap_or("").trim().chars().take(200).collect(), sure, form });
    }
    (out, clash)
}

/// Lớp CSS: trong file CSS, và trong thuộc tính `class` của HTML, JSX, Vue…
fn css(r: &Request, name: &str, texts: &dyn Fn(&Path) -> Option<Arc<str>>) -> Vec<Use> {
    let mut out = vec![];
    for p in r.index.paths().iter() {
        let l = crate::files::language(p);
        let sheet = family(l) == "css";
        if !sheet && !matches!(l, "html" | "tsx" | "javascript" | "typescript" | "vue" | "svelte" | "php" | "ruby") { continue }
        let Some(t) = texts(p).filter(|t| t.contains(name)) else { continue };
        for at in words(&t, name) {
            let start = t[..at].rfind('\n').map_or(0, |i| i + 1);
            let (head, line) = (&t[start..at], t[start..].lines().next().unwrap_or(""));
            if head.ends_with('-') || t[at + name.len()..].starts_with('-') { continue }
            let ok = if sheet { head.ends_with(['.', '#']) } else { line.contains("class") && head.matches(['"', '\'', '`']).count() % 2 == 1 };
            if !ok { continue }
            out.push(Use { path: r.index.root.join(p), line: t[..at].matches('\n').count() as u32, col: head.encode_utf16().count() as u32, len: name.encode_utf16().count() as u32, text: line.trim().chars().take(200).collect(), sure: true, form: Form::Plain });
        }
    }
    out
}

/// Mọi chỗ dùng tên dưới con trỏ. `open` là nội dung các file đang mở, theo đường dẫn đầy đủ.
pub fn uses(r: &Request, open: &HashMap<PathBuf, String>, new: Option<&str>) -> Option<Found> {
    let fam = family(r.language);
    let rel = |p: &Path| p.strip_prefix(&r.index.root).map(Path::to_path_buf).ok();
    let texts: HashMap<PathBuf, Arc<str>> = open.iter().filter_map(|(p, t)| Some((rel(p)?, Arc::from(t.as_str())))).collect();
    let read = |p: &Path| texts.get(p).cloned().or_else(|| std::fs::read_to_string(r.index.root.join(p)).ok().map(Into::into));
    let mut eye = Eye::new(r, false);
    let (from, end) = eye.under();
    eye.look(end);
    let name = r.text[from..end].trim_start_matches(['$', '@']).to_string();
    if name.is_empty() || spot(r.text, r.offset, fam) == Spot::Comment { return None }
    let a = eye.at(from, end);
    if a.hits.first().is_some_and(|h| matches!(h.sym.kind, Kind::CssClass | Kind::CssId)) { return Some(Found { uses: css(r, &name, &read), name, ..Default::default() }) }
    if a.hits.is_empty() { return None }
    // Bí danh chỉ có nghĩa trong file này.
    let alias = a.hits.iter().all(|h| *h.sym.name != *name);
    let member = a.hits.iter().any(|h| !h.sym.parent.is_empty());
    let (mut keys, mut outside) = (vec![], false);
    for h in &a.hits { let (k, o) = eye.group(h); keys.extend(k); outside |= o }
    // Tham số gọi được theo tên từ file khác.
    let param = a.local && matches!(fam, "python" | "php" | "csharp") && eye.node(from, end).is_some() && a.hits.first().is_some_and(|h| {
        let line = eye.lines[h.sym.line as usize];
        eye.tree.as_ref().and_then(|t| t.root_node().descendant_for_byte_range(line + h.sym.col as usize, line + h.sym.col as usize)).is_some_and(|n| up(n, &["parameters", "formal_parameters", "parameter_list"]).is_some())
    });
    let one = alias || (a.local && !param);
    let world = World { open: Arc::new(texts.iter().map(|(p, t)| (p.clone(), t.clone())).chain([(eye.rel.clone(), Arc::from(r.text))]).collect()), files: eye.files.clone(), at: eye.at.clone(), units: eye.units.clone(), names: eye.names.clone() };
    let list: Vec<PathBuf> = if one { vec![eye.rel.clone()] } else { eye.files.iter().map(|f| f.0.clone()).collect() };
    let aimed = Aimed { name: &name, keys: &keys, member, local: a.local, new };
    let (next, all, clash, main) = (AtomicUsize::new(0), Mutex::new(vec![]), Mutex::new(None), eye.rel.clone());
    let clash_member = new.filter(|_| member).and_then(|n| a.hits.iter().find_map(|h| eye.members(&Ty::Named(h.sym.parent.to_string(), h.path.clone())).into_iter().find(|m| *m.sym.name == *n)));
    drop(eye);
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()).min(8).min(list.len()) {
            s.spawn(|| while let Some(p) = list.get(next.fetch_add(1, Ordering::Relaxed)) {
                let Some(text) = (if *p == main { Some(Arc::from(r.text)) } else { read(p) }) else { continue };
                if words(&text, &name).next().is_none() { continue }
                let path = r.index.root.join(p);
                let language = crate::files::language(&path);
                let q = Request { index: r.index, language, path: &path, text: &text, offset: 0, explicit: false };
                let tree = symbols::parse(language, &text);
                let here = Arc::new(symbols::read_with(language, tree.as_ref(), p, &text));
                let (v, c) = scan(&mut Eye::with(&q, world.clone(), here, tree, text.to_string()), &aimed);
                all.lock().unwrap().extend(v);
                if let Some(c) = c { clash.lock().unwrap().get_or_insert(c); }
            });
        }
    });
    let mut uses = all.into_inner().unwrap();
    if !a.sure { for u in &mut uses { u.sure = false } }
    uses.sort_by(|a, b| (!a.sure, &a.path, a.line, a.col).cmp(&(!b.sure, &b.path, b.line, b.col)));
    let clash = clash.into_inner().unwrap().or_else(|| clash_member.map(|m| Place { path: r.index.root.join(&m.path), line: m.sym.line, col: m.sym.col, len: 0 }));
    Some(Found { name, uses, outside, clash })
}

/// Tính các sửa đổi để đổi tên; chưa ghi gì.
pub fn rename(r: &Request, open: &HashMap<PathBuf, String>, new: &str) -> Result<Rename> {
    let new = new.trim().trim_start_matches(['$', '@', '.', '#']);
    let fam = family(r.language);
    if new.is_empty() || new.starts_with(|c: char| c.is_ascii_digit()) || !new.chars().all(|c| word(c) || (c == '-' && fam == "css") || (c == '$' && fam == "js")) { bail!("{new} không phải tên hợp lệ") }
    // Bảng nhắc lệnh gồm cả từ chỉ đặc biệt theo chỗ (`from`, `type`, `get`): những từ đó vẫn làm tên được.
    let reserved = match fam {
        "js" => "await break case catch class const continue debugger default delete do else enum export extends false finally for function if import in instanceof let new null return static super switch this throw true try typeof var void while with yield",
        "python" => "False None True and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield",
        "sql" | "css" => "",
        _ => lexicon::keywords(r.language),
    };
    if reserved.split(' ').any(|k| k == new) { bail!("{new} là từ khoá của ngôn ngữ") }
    let Some(f) = uses(r, open, Some(new)).filter(|f| !f.uses.is_empty()) else { bail!("Đặt con trỏ vào một tên trước") };
    let called = match fam {
        "go" => "Error String GoString Read Write Close Len Less Swap Push Pop ServeHTTP MarshalJSON UnmarshalJSON MarshalText UnmarshalText Unwrap Is As Scan Value Format init main",
        "js" => "constructor toString toJSON valueOf",
        "jvm" => "toString equals hashCode compareTo main run call close iterator",
        "csharp" => "ToString Equals GetHashCode Dispose Main",
        "rust" => "main",
        _ => "",
    };
    if f.name.starts_with("__") && f.name.ends_with("__") || called.split(' ').any(|k| k == f.name) { bail!("{} được ngôn ngữ gọi theo đúng tên này, đổi là hỏng", f.name) }
    if f.outside { bail!("{} khai báo ở thư viện ngoài dự án, không đổi tên được", f.name) }
    if f.name == new { bail!("Tên mới trùng tên cũ") }
    let mut out = Rename { clash: f.clash, ..Default::default() };
    for u in f.uses {
        let text = match u.form { Form::Plain => new.to_string(), Form::Key => format!("{new}: {}", f.name), Form::Value => format!("{}: {new}", f.name) };
        let to = if u.sure { &mut out.sure } else { &mut out.maybe };
        to.entry(u.path).or_default().push(Edit { line: u.line, col: u.col, len: u.len, text });
    }
    Ok(out)
}

/// Áp các sửa đổi lên một đoạn văn bản.
pub fn apply(text: &str, edits: &[Edit]) -> String {
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|x| x.0 + 1)).collect();
    let at = |line: u32, col: u32| {
        let s = *starts.get(line as usize)?;
        let mut left = col as usize;
        let mut i = s;
        for c in text[s..].chars() { if left == 0 { break } left = left.saturating_sub(c.len_utf16()); i += c.len_utf8() }
        Some(i)
    };
    let mut v: Vec<_> = edits.iter().filter_map(|e| Some((at(e.line, e.col)?, at(e.line, e.col + e.len)?, &e.text))).collect();
    v.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut out = text.to_string();
    for (a, b, t) in v { out.replace_range(a..b, t) }
    out
}

#[cfg(test)]
#[path = "refs_tests.rs"]
mod tests;
