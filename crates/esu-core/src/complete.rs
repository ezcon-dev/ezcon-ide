//! Nhắc lệnh, đi tới định nghĩa và chú thích dựa trên chỉ mục ký hiệu của dự án.
use crate::imports;
use crate::lexicon;
use crate::locals::{Local, Of, locals, origin};
use crate::symbols::{self, File, Index, Kind, Symbol, Unit, bare, family, split_top};
use regex::Regex;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use tree_sitter::{Node, Tree};

pub mod check;
pub mod refs;

const MAX_ITEMS: usize = 80;

pub struct Request<'a> {
    pub index: &'a Index,
    pub language: &'static str,
    /// Đường dẫn đầy đủ của file đang sửa.
    pub path: &'a Path,
    pub text: &'a str,
    pub offset: usize,
    /// Người dùng tự gọi bảng gợi ý, không phải do gõ.
    pub explicit: bool,
}

#[derive(Clone, Debug)]
pub struct Item {
    /// Chữ hiện trong bảng; có thể kèm tham số.
    pub label: String,
    pub name: String,
    pub kind: Kind,
    pub detail: String,
    pub doc: String,
    /// Thay từ đây tới con trỏ.
    pub from: usize,
    pub insert: String,
    /// Sửa đổi đi kèm, như thêm dòng import.
    pub extra: Option<(Range<usize>, String)>,
    pub score: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Place {
    pub path: PathBuf,
    pub line: u32,
    pub col: u32,
    pub len: u32,
}

/// Mức khớp giữa chữ đang gõ và một tên; `None` là không khớp.
pub fn score(q: &str, name: &str) -> Option<i32> {
    if q.is_empty() { return Some(0) }
    let long = (name.len() as i32 - q.len() as i32).clamp(0, 30) / 2;
    if name == q { return Some(120) }
    if name.starts_with(q) { return Some(100 - long) }
    let (ql, nl) = (q.to_lowercase(), name.to_lowercase());
    if nl.starts_with(&ql) { return Some(90 - long) }
    let bare = nl.trim_start_matches(['_', '@', '$', '-', '.', '#']);
    if bare.len() < nl.len() && bare.starts_with(&ql) { return Some(84 - long) }
    let n: Vec<char> = name.chars().collect();
    let q: Vec<char> = ql.chars().collect();
    let hump = |i: usize| i == 0 || !n[i - 1].is_alphanumeric() || (n[i].is_uppercase() && (!n[i - 1].is_uppercase() || n.get(i + 1).is_some_and(|c| c.is_lowercase()))) || (n[i].is_ascii_digit() && !n[i - 1].is_ascii_digit());
    // Mỗi chữ hoặc nối tiếp chữ trước, hoặc mở đầu một từ trong tên: `gubi` → getUserById.
    fn go(q: &[char], n: &[char], qi: usize, ni: usize, hump: &dyn Fn(usize) -> bool, budget: &mut u32) -> bool {
        if qi == q.len() { return true }
        if *budget == 0 { return false }
        *budget -= 1;
        let same = |i: usize| n[i].to_lowercase().next() == Some(q[qi]);
        if qi > 0 && ni < n.len() && same(ni) && go(q, n, qi + 1, ni + 1, hump, budget) { return true }
        (ni..n.len()).any(|i| hump(i) && same(i) && go(q, n, qi + 1, i + 1, hump, budget))
    }
    if go(&q, &n, 0, 0, &hump, &mut 200) {
        return Some(if n[0].to_lowercase().next() == Some(q[0]) { 72 } else { 56 } - long);
    }
    if q.len() >= 3 && nl.contains(&ql) { return Some(42 - long) }
    if q.len() >= 3 && nl.starts_with(q[0]) {
        let mut it = nl.chars();
        if q.iter().all(|c| it.any(|x| x == *c)) { return Some(16 - long) }
    }
    None
}

#[derive(Clone, Debug)]
struct Hit {
    path: PathBuf,
    sym: Symbol,
}

type At = (PathBuf, Arc<File>);

#[derive(Clone, Debug)]
enum Ty {
    /// Kiểu viết trong file nào.
    Named(String, PathBuf),
    /// Một module và các file của nó.
    Module(String, PathBuf, Vec<At>),
}

/// Nơi một biểu thức được viết.
#[derive(Clone)]
struct Ctx {
    path: PathBuf,
    file: Arc<File>,
    class: String,
    local: bool,
}

/// Các file cùng họ ngôn ngữ, dùng chung khi xét nhiều file một lượt.
#[derive(Clone)]
struct World {
    files: Arc<Vec<At>>,
    at: Arc<HashMap<PathBuf, usize>>,
    units: Arc<Vec<Unit>>,
    open: Arc<HashMap<PathBuf, Arc<str>>>,
    names: Names,
}

/// Tên → (file, ký hiệu); chỉ dựng khi cần tới.
type Names = Arc<std::sync::OnceLock<HashMap<Arc<str>, Vec<(u32, u32)>>>>;

impl World {
    fn new(mut files: Vec<At>, units: Arc<Vec<Unit>>, open: HashMap<PathBuf, Arc<str>>) -> Self {
        // Thứ tự cố định để kết quả không đổi giữa hai lần gõ.
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let at = files.iter().enumerate().map(|(i, f)| (f.0.clone(), i)).collect();
        Self { files: files.into(), at: Arc::new(at), units, open: open.into(), names: Names::default() }
    }
}

struct Eye<'a> {
    r: &'a Request<'a>,
    fam: &'a str,
    rel: PathBuf,
    here: Arc<File>,
    files: Arc<Vec<At>>,
    at: Arc<HashMap<PathBuf, usize>>,
    units: Arc<Vec<Unit>>,
    tree: Option<Tree>,
    source: String,
    offset: usize,
    /// Chỗ bắt đầu của từng dòng.
    lines: Vec<usize>,
    /// Nội dung chưa lưu của các file đang mở.
    open: Arc<HashMap<PathBuf, Arc<str>>>,
    locals: Vec<Local>,
    class: String,
    comment: bool,
    texts: RefCell<HashMap<PathBuf, Arc<str>>>,
    /// Chặn suy kiểu vòng tròn.
    budget: Cell<u32>,
    depth: Cell<u32>,
    cache: crate::locals::Cache,
    names: Names,
    known: RefCell<HashMap<(String, PathBuf), bool>>,
    named: RefCell<HashMap<(String, PathBuf), Option<Result<Hit, Ty>>>>,
    inside: RefCell<HashMap<(String, PathBuf), Arc<Vec<Hit>>>>,
    /// Chỉ tin nơi khai báo lần được qua import, không đoán theo tên.
    strict: bool,
}

fn word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Chữ đang gõ ngay trước con trỏ.
fn prefix_at(text: &str, offset: usize, language: &str) -> usize {
    let dash = matches!(family(language), "css" | "html" | "make");
    let mark = matches!(language, "php" | "ruby" | "bash" | "javascript" | "typescript" | "tsx" | "vue" | "svelte");
    let mut from = offset;
    for (i, c) in text[..offset].char_indices().rev() {
        if word(c) || (dash && c == '-') { from = i } else {
            if (mark && c == '$') || (c == '@' && matches!(language, "ruby" | "css")) || (language == "css" && c == '$') { from = i; if c == '@' && text[..i].ends_with('@') { from = i - 1 } }
            break;
        }
    }
    from
}

#[derive(Debug, PartialEq)]
enum Spot {
    Code,
    Comment,
    /// Trong chuỗi; nội dung bắt đầu từ đây.
    Text(usize),
}

/// Con trỏ nằm trong code, chú thích hay chuỗi, xét trên dòng hiện tại.
fn spot(text: &str, offset: usize, fam: &str) -> Spot {
    let start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    let line = &text[start..offset];
    let hash = matches!(fam, "python" | "ruby" | "bash" | "make" | "yaml" | "toml" | "elixir" | "r" | "perl" | "julia" | "nim" | "crystal" | "powershell");
    let slash = !hash && !matches!(fam, "sql" | "lua" | "css" | "html" | "markdown" | "text" | "haskell");
    let dash = matches!(fam, "sql" | "lua" | "haskell");
    // Ngoặc của phần chèn code trong chuỗi: `${…}`.
    let mut stack: Vec<(char, usize)> = vec![];
    let mut it = line.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let next = it.peek().map(|x| x.1);
        match stack.last().copied() {
            Some((q, _)) if q != '{' => match c {
                '\\' => { it.next(); }
                c if c == q => { stack.pop(); }
                '$' if next == Some('{') && matches!(q, '`' | '"') => { it.next(); stack.push(('{', 0)) }
                '{' if fam == "python" && line[..i].contains("f\"") | line[..i].contains("f'") => stack.push(('{', 0)),
                _ => {}
            },
            top => match c {
                '"' | '`' => stack.push((c, start + i + 1)),
                // Dấu nháy của lifetime trong Rust và ký tự trong C không mở chuỗi dài.
                '\'' if !matches!(fam, "rust") => stack.push((c, start + i + 1)),
                '}' if top.is_some() => { stack.pop(); }
                '{' if top.is_some() => stack.push(('{', 0)),
                '/' if slash && next == Some('/') && !line[..i].ends_with(':') => return Spot::Comment,
                '#' if hash || (fam == "php" && next != Some('[')) => if fam != "bash" || line[..i].is_empty() || line[..i].ends_with(' ') { return Spot::Comment },
                '-' if dash && next == Some('-') => return Spot::Comment,
                _ => {}
            },
        }
    }
    match stack.last() { Some((q, at)) if *q != '{' => Spot::Text(*at), _ => Spot::Code }
}

/// Đầu của biểu thức kết thúc tại `end`: `a.b(c)[0]`.
fn expression(text: &str, end: usize) -> usize {
    let b = text.as_bytes();
    let mut i = end;
    let back = |mut i: usize| { while i > 0 && b[i - 1].is_ascii_whitespace() { i -= 1 } i };
    loop {
        // Bỏ qua `!` và `?` hậu tố.
        while i > 0 && matches!(b[i - 1], b'?' | b'!') { i -= 1 }
        if i == 0 { return i }
        match b[i - 1] {
            c @ (b')' | b']') => {
                let open = if c == b')' { b'(' } else { b'[' };
                let (mut depth, mut j) = (0, i);
                loop {
                    if j == 0 { return i }
                    j -= 1;
                    if b[j] == c { depth += 1 } else if b[j] == open { depth -= 1; if depth == 0 { break } }
                }
                i = j;
                // `f<T>(…)`
                if c == b')' && i > 0 && b[i - 1] == b'>' {
                    let (mut depth, mut j) = (0, i);
                    while j > 0 { j -= 1; if b[j] == b'>' { depth += 1 } else if b[j] == b'<' { depth -= 1; if depth == 0 { break } } }
                    if depth == 0 { i = j }
                }
                if i > 0 && (word(text[..i].chars().next_back().unwrap_or(' ')) || matches!(b[i - 1], b')' | b']' | b'$' | b'?' | b'!')) { continue }
                // `(a.b).c`: ngoặc tự nó là một vế.
                if i > 1 && b[i - 1] == b'.' {} else { return i }
            }
            q @ (b'"' | b'\'' | b'`') => {
                let mut j = i - 1;
                while j > 0 && b[j - 1] != q { j -= 1 }
                return j.saturating_sub(1);
            }
            _ => {
                let from = text[..i].char_indices().rev().take_while(|(_, c)| word(*c) || matches!(c, '$' | '@')).last().map(|x| x.0);
                let Some(from) = from else { return i };
                i = from;
            }
        }
        // Nối tiếp với vế trước?
        let j = back(i);
        let t = &text[..j];
        if let Some(t) = t.strip_suffix("?.").or(t.strip_suffix("->")).or(t.strip_suffix("::")).or(t.strip_suffix("?->")) { i = back(t.len()); continue }
        if t.ends_with('.') && !t.ends_with("..") { i = back(j - 1); continue }
        let k = back(i);
        for w in ["new", "await"] { if k < i && text[..k].ends_with(w) && !text[..k - w.len()].ends_with(word) { return k - w.len() } }
        return i;
    }
}

/// Bỏ các lớp bọc không đổi thành viên: tham chiếu, null, Box, Readonly…
fn peel(ty: &str) -> String {
    let mut t = ty.trim().trim_matches(['"', '\'']).trim().to_string();
    for _ in 0..12 {
        let before = t.clone();
        let parts: Vec<_> = split_top(&t, '|').into_iter().filter(|p| !matches!(*p, "null" | "undefined" | "None" | "false" | "nil")).map(str::to_string).collect();
        if let Some(p) = parts.first() { t = p.clone() }
        for p in ["&mut ", "&", "*", "mut ", "const ", "final ", "dyn ", "impl ", "readonly ", "?", "struct ", "some ", "any ", "\\"] { if let Some(r) = t.strip_prefix(p) { t = r.trim().into() } }
        if t.starts_with('\'') && let Some((_, r)) = t.split_once(' ') { t = r.into() }
        t = t.trim_end_matches(['?', '!', '&', '*', ' ']).into();
        for w in ["Box", "Arc", "Rc", "Ref", "RefMut", "MutexGuard", "RwLockReadGuard", "RwLockWriteGuard", "Cow", "Weak", "unique_ptr", "shared_ptr", "Readonly", "Partial", "Required", "Omit", "Pick", "NonNullable", "Awaited", "DeepPartial", "Lazy", "LazyLock", "Annotated", "Final", "ClassVar"] {
            if let Some((n, a)) = generic(&t) && n.rsplit([':', '.']).next() == Some(w) && let Some(x) = a.into_iter().find(|x| !x.starts_with('\'')) { t = x; break }
        }
        if let Some((n, a)) = generic(&t) && n == "Optional" && t.contains('[') && let Some(x) = a.into_iter().next() { t = x }
        if t == before { break }
    }
    t
}

/// `Tên<A, B>` → tên và tham số kiểu; mảng và map quy về một tên chung.
fn generic(t: &str) -> Option<(String, Vec<String>)> {
    let own = |v: Vec<&str>| v.into_iter().map(str::to_string).collect::<Vec<_>>();
    if let Some(x) = t.strip_suffix("[]") { return Some(("Array".into(), vec![x.trim_matches(['(', ')']).into()])) }
    if let Some(r) = t.strip_prefix("map[") { let i = r.find(']')?; return Some(("Map".into(), vec![r[..i].into(), r[i + 1..].into()])) }
    if t.starts_with('[') {
        let i = t.find(']')?;
        // Go `[]T`, Swift `[T]` và `[K: V]`, Rust `[T; n]`.
        if i + 1 < t.len() { return Some(("Array".into(), vec![t[i + 1..].into()])) }
        let inner = &t[1..i];
        if let Some((k, v)) = inner.split_once(": ") { return Some(("Dictionary".into(), vec![k.into(), v.into()])) }
        return Some(("Array".into(), vec![inner.split(';').next()?.trim().into()]));
    }
    let i = t.find(['<', '['])?;
    if i == 0 || !t[..i].ends_with(|c: char| word(c)) { return None }
    let close = if t.as_bytes()[i] == b'<' { '>' } else { ']' };
    let e = t.rfind(close).unwrap_or(t.len());
    Some((t[..i].into(), own(split_top(t.get(i + 1..e)?, ','))))
}

/// Bỏ phần `<F: Fn() -> R, R>` sau tên hàm.
fn after_generics(s: &str) -> &str {
    let t = s.trim_start();
    if !t.starts_with('<') { return s }
    let (mut depth, mut prev) = (0, ' ');
    for (i, c) in t.char_indices() {
        match c {
            '<' | '(' | '[' | '{' => depth += 1,
            '>' if prev == '-' || prev == '=' => {}
            '>' | ')' | ']' | '}' => { depth -= 1; if depth == 0 { return &t[i + 1..] } }
            _ => {}
        }
        prev = c;
    }
    s
}

/// Dấu nháy ở `i` là lifetime của Rust (`&'a T`, `<'a, 'b>`), không phải chuỗi.
fn lifetime(s: &str, i: usize) -> bool {
    let rest = &s[i + 1..];
    let end = rest.find(|c: char| !word(c)).unwrap_or(rest.len());
    let head = &s[..i];
    end > 0 && !rest[end..].starts_with('\'') && (head.ends_with(['&', '<']) || head.ends_with(", ") && head.rfind("<'").is_some_and(|x| !head[x..].contains('>')) || head.ends_with("+ ") || head.ends_with(": ") && rest[end..].starts_with([',', '>']))
}

/// Vị trí ngoặc đóng ứng với ngoặc mở ở đầu `s`.
fn close(s: &str) -> Option<usize> {
    let mut depth = 0;
    let mut quote = None;
    for (i, c) in s.char_indices() {
        match (quote, c) {
            (Some(q), c) => if c == q { quote = None },
            (None, '\'') if lifetime(s, i) => {}
            (None, '"' | '\'' | '`') => quote = Some(c),
            (None, '(' | '[' | '{') => depth += 1,
            (None, ')' | ']' | '}') => { depth -= 1; if depth == 0 { return Some(i) } }
            _ => {}
        }
    }
    None
}

impl<'a> Eye<'a> {
    fn new(r: &'a Request<'a>, complete: bool) -> Self {
        let fam = family(r.language);
        let rel = r.path.strip_prefix(&r.index.root).unwrap_or(r.path).to_path_buf();
        // Chèn một tên giả ở con trỏ để `user.` vẫn đọc được thành biểu thức trọn vẹn.
        let mut source = r.text.to_string();
        let after = r.text[r.offset..].chars().next();
        if complete && !after.is_some_and(word) {
            let end = matches!(r.language, "rust" | "java" | "c" | "cpp" | "csharp" | "php") && r.text[r.offset..].lines().next().is_none_or(|l| l.trim().is_empty());
            source.insert_str(r.offset, if end { "esu;" } else { "esu" });
        }
        let tree = symbols::parse(r.language, &source);
        let mut here = symbols::read_with(r.language, tree.as_ref(), &rel, &source);
        here.symbols.retain(|s| &*s.name != "esu");
        let here = Arc::new(here);
        let mut files = r.index.family(fam);
        match files.iter_mut().find(|f| f.0 == rel) { Some(f) => f.1 = here.clone(), None => files.push((rel.clone(), here.clone())) }
        Self::with(r, World::new(files, r.index.units(), HashMap::new()), here, tree, source)
    }

    fn with(r: &'a Request<'a>, w: World, here: Arc<File>, tree: Option<Tree>, source: String) -> Self {
        let rel = r.path.strip_prefix(&r.index.root).unwrap_or(r.path).to_path_buf();
        let texts = RefCell::new(HashMap::from([(rel.clone(), Arc::from(r.text))]));
        let mut e = Self { r, fam: family(r.language), rel, here, files: w.files, at: w.at, units: w.units, open: w.open, tree, source, offset: 0, lines: std::iter::once(0).chain(r.text.match_indices('\n').map(|x| x.0 + 1)).collect(), locals: vec![], class: String::new(), comment: false, texts, budget: Cell::new(3000), depth: Cell::new(0), cache: Default::default(), names: w.names, known: Default::default(), named: Default::default(), inside: Default::default(), strict: false };
        e.look(r.offset);
        e
    }

    /// Dời chỗ đang xét trong cùng file.
    fn look(&mut self, offset: usize) {
        self.budget.set(3000);
        if self.offset == offset && offset > 0 { return }
        (self.offset, self.locals) = (offset, vec![]);
        let line = self.line(offset);
        let inside = |s: &&Symbol| s.line <= line && line <= s.end;
        self.class = self.here.symbols.iter().filter(|s| matches!(s.kind, Kind::Method | Kind::Field) && !s.parent.is_empty()).filter(inside).min_by_key(|s| s.end - s.line).map(|s| s.parent.to_string())
            .or_else(|| self.here.symbols.iter().filter(|s| s.kind.is_type()).filter(inside).min_by_key(|s| s.end - s.line).map(|s| s.name.to_string())).unwrap_or_default();
        if let Some(t) = &self.tree {
            self.comment = t.root_node().descendant_for_byte_range(offset.saturating_sub(1), offset).is_some_and(|n| n.kind().contains("comment") && n.start_byte() < offset);
            self.locals = locals(t.root_node(), &self.source, self.fam, offset, &self.cache);
        }
        if self.locals.is_empty() { self.locals = plain_locals(self.r.text, offset, self.r.language) }
    }

    fn line(&self, at: usize) -> u32 {
        self.lines.partition_point(|l| *l <= at) as u32 - 1
    }

    /// Dòng và cột UTF-16.
    fn spot(&self, at: usize) -> (u32, u32) {
        let l = self.line(at);
        (l, self.r.text[self.lines[l as usize]..at].encode_utf16().count() as u32)
    }

    fn ctx(&self) -> Ctx {
        Ctx { path: self.rel.clone(), file: self.here.clone(), class: self.class.clone(), local: true }
    }

    fn text(&self, p: &Path) -> Arc<str> {
        self.texts.borrow_mut().entry(p.into()).or_insert_with(|| self.open.get(p).cloned().unwrap_or_else(|| std::fs::read_to_string(self.r.index.root.join(p)).unwrap_or_default().into())).clone()
    }

    fn unit(&self, p: &Path) -> Option<&Unit> {
        self.units.iter().find(|u| p.starts_with(&u.dir))
    }

    fn get(&self, p: &Path) -> Option<At> {
        if p == self.rel { return Some((p.into(), self.here.clone())) }
        self.at.get(p).map(|i| self.files[*i].clone())
    }

    /// Càng gần file đang xét điểm càng cao.
    fn near(&self, from: &Path, p: &Path) -> i32 {
        if from == p { return 40 }
        if from.parent() == p.parent() { return 24 }
        let common = from.components().zip(p.components()).take_while(|(a, b)| a == b).count() as i32;
        let test = p.to_str().is_some_and(|s| s.contains("test") || s.contains("spec") || s.contains("mock"));
        (common * 4).min(16) - if test { 14 } else { 0 }
    }

    /// Dùng được từ file này không: các gói JS, Go, Python… riêng biệt thì không.
    fn reachable(&self, p: &Path) -> bool {
        if p == self.rel || !matches!(self.fam, "js" | "go" | "python" | "php" | "dart" | "lua") { return true }
        let d = |p: &Path| self.unit(p).map(|u| u.dir.clone());
        d(p) == d(&self.rel)
    }

    // ---- Module ----

    fn js_file(&self, base: &Path) -> Option<At> {
        let name = base.to_string_lossy();
        // `./a.js` trong TypeScript trỏ tới `a.ts`.
        let stem = name.strip_suffix(".js").or(name.strip_suffix(".jsx")).unwrap_or(&name);
        let mut tries = vec![name.to_string()];
        for e in [".ts", ".tsx", ".js", ".jsx", ".vue", ".svelte", ".d.ts", ".mjs", ".cjs", ".mts", "/index.ts", "/index.tsx", "/index.js", "/index.jsx", "/index.d.ts", "/index.vue"] { tries.push(format!("{stem}{e}")) }
        if base.is_absolute() {
            let p = tries.iter().map(PathBuf::from).find(|p| p.is_file())?;
            return self.r.index.outside(&p.clone(), || vec![p]).first().cloned();
        }
        tries.iter().find_map(|t| self.get(Path::new(t)))
    }

    fn dir(&self, dir: &Path) -> Vec<At> {
        self.files.iter().filter(|(p, _)| p.parent() == Some(dir) && !p.to_str().is_some_and(|s| s.ends_with("_test.go"))).cloned().collect()
    }

    /// Các file của module `m` khi viết trong file `from`.
    fn module(&self, m: &str, from: &Path) -> Vec<At> {
        let dir = from.parent().unwrap_or(Path::new(""));
        let one = |x: Option<At>| x.into_iter().collect::<Vec<_>>();
        let ends = |tail: &str| {
            let mut v: Vec<_> = self.files.iter().filter(|(p, _)| p.ends_with(tail)).cloned().collect();
            v.sort_by_key(|x| -self.near(from, &x.0));
            v.truncate(1);
            v
        };
        match self.fam {
            "js" => {
                if m.starts_with('.') { return one(self.js_file(&symbols::normal(&dir.join(m)))) }
                let unit = self.unit(from);
                if let Some(u) = unit {
                    for (a, to) in &u.alias { if let Some(r) = m.strip_prefix(a.as_str()) { let v = one(self.js_file(&symbols::normal(&u.dir.join(to).join(r)))); if !v.is_empty() { return v } } }
                }
                if let Some(u) = self.units.iter().find(|u| !u.name.is_empty() && (m == u.name || m.strip_prefix(u.name.as_str()).is_some_and(|r| r.starts_with('/')))) {
                    let r = m[u.name.len()..].trim_start_matches('/');
                    for d in ["src", ""] { let v = one(self.js_file(&symbols::normal(&u.dir.join(d).join(r)))); if !v.is_empty() { return v } }
                }
                one(imports::node_module(&self.r.index.root, from, m).and_then(|p| self.r.index.outside(&p.clone(), || vec![p]).first().cloned()))
            }
            "python" => {
                let dots = m.len() - m.trim_start_matches('.').len();
                let tail = m[dots..].replace('.', "/");
                let find = |base: &Path| [base.join(format!("{tail}.py")), base.join(&tail).join("__init__.py"), base.join("__init__.py")].iter().take(if tail.is_empty() { 3 } else { 2 }).find_map(|p| self.get(p));
                if dots > 0 { let mut d = dir; for _ in 1..dots { d = d.parent().unwrap_or(Path::new("")) } return one(find(d)) }
                for d in from.ancestors().skip(1) { if let Some(x) = find(d).or_else(|| find(&d.join("src"))) { return vec![x] } }
                imports::python_module(&self.r.index.root, from, &tail).map(|p| self.r.index.outside(&p.clone(), || vec![p]).to_vec()).unwrap_or_default()
            }
            "go" => {
                for u in self.units.iter().filter(|u| !u.name.is_empty()) {
                    if let Some(r) = m.strip_prefix(u.name.as_str()) && (r.is_empty() || r.starts_with('/')) {
                        let v = self.dir(&u.dir.join(r.trim_start_matches('/')));
                        if !v.is_empty() { return v }
                    }
                }
                let key = PathBuf::from(format!("go:{}:{m}", self.unit(from).map_or(String::new(), |u| u.dir.display().to_string())));
                let unit = self.unit(from).map(|u| self.r.index.root.join(&u.dir)).unwrap_or(self.r.index.root.clone());
                self.r.index.outside(&key, || imports::go_package(&unit, m)).to_vec()
            }
            "rust" => {
                let mut parts: Vec<&str> = m.split("::").collect();
                let unit = self.unit(from);
                let mut base = match parts.first() {
                    Some(&"crate") => { parts.remove(0); unit.map(|u| u.dir.join("src")) }
                    Some(&"self" | &"super") => {
                        let index = matches!(from.file_stem().and_then(|s| s.to_str()), Some("mod" | "lib" | "main"));
                        let mut b = if index { dir.to_path_buf() } else { from.with_extension("") };
                        while let Some(&"self" | &"super") = parts.first() { if parts.remove(0) == "super" { b.pop(); } }
                        Some(b)
                    }
                    Some(p) => match self.units.iter().find(|u| u.name == *p) {
                        Some(u) => { parts.remove(0); Some(u.dir.join("src")) }
                        None => Some(if matches!(from.file_stem().and_then(|s| s.to_str()), Some("mod" | "lib" | "main")) { dir.to_path_buf() } else { from.with_extension("") }),
                    },
                    None => None,
                };
                let Some(b) = &mut base else { return vec![] };
                for p in &parts { b.push(p) }
                // `src` là gốc crate; module lồng trong file thì lùi về file chứa nó.
                loop {
                    for t in [b.with_extension("rs"), b.join("mod.rs"), b.join("lib.rs"), b.join("main.rs")] { if let Some(x) = self.get(&t) { return vec![x] } }
                    if parts.len() < 2 || !b.pop() { return vec![] }
                    parts.pop();
                }
            }
            "php" | "jvm" | "csharp" => self.files.iter().filter(|(_, f)| *f.package == *m.trim_matches('\\')).cloned().collect(),
            "dart" => match m.strip_prefix("package:").and_then(|r| r.split_once('/')) {
                Some((n, r)) => one(self.units.iter().find(|u| u.name == n).and_then(|u| self.get(&u.dir.join("lib").join(r)))),
                None => one(self.get(&symbols::normal(&dir.join(m)))),
            },
            "c" | "proto" => match self.get(&symbols::normal(&dir.join(m))) { Some(x) => vec![x], None => ends(m) },
            "lua" => ends(&format!("{}.lua", m.replace('.', "/"))),
            "ruby" => ends(&format!("{}.rb", m.trim_start_matches("./"))),
            _ => vec![],
        }
    }

    /// Ký hiệu `item` mà module xuất ra, lần qua các file trung gian.
    fn exported(&self, files: &[At], item: &str, depth: u32) -> Option<Hit> {
        for (p, f) in files {
            let s = if item == "default" { f.symbols.iter().find(|s| s.default) } else { f.symbols.iter().find(|s| *s.name == *item && s.parent.is_empty() && s.kind != Kind::Module) };
            if let Some(s) = s { return Some(Hit { path: p.clone(), sym: s.clone() }) }
        }
        if depth == 0 { return None }
        files.iter().find_map(|(p, f)| f.imports.iter().filter(|i| *i.name == *item || &*i.name == "*").find_map(|i| self.exported(&self.module(&i.module, p), if &*i.name == "*" { item } else { &i.item }, depth - 1)))
    }

    fn import(&self, name: &str, ctx: &Ctx) -> Option<Result<Hit, Ty>> {
        let i = ctx.file.imports.iter().find(|i| *i.name == *name)?;
        let sep = match self.fam { "rust" => "::", "php" => "\\", _ => "." };
        if i.item.is_empty() { return Some(Err(Ty::Module(i.module.to_string(), ctx.path.clone(), self.module(&i.module, &ctx.path)))) }
        let files = self.module(&i.module, &ctx.path);
        if let Some(h) = self.exported(&files, &i.item, 4) { return Some(Ok(h)) }
        // `from . import tên`, `use a::b` với b là module.
        let full = if i.module.ends_with('.') { format!("{}{}", i.module, i.item) } else { format!("{}{sep}{}", i.module, i.item) };
        let sub = self.module(&full, &ctx.path);
        if matches!(self.fam, "rust" | "python") && !sub.is_empty() { return Some(Err(Ty::Module(full, ctx.path.clone(), sub))) }
        None
    }

    /// Một tên ở cấp ngoài cùng, nhìn từ một file.
    fn named(&self, name: &str, ctx: &Ctx) -> Option<Result<Hit, Ty>> {
        if !self.strict { return self.lookup(name, ctx) }
        let key = (name.to_string(), ctx.path.clone());
        if let Some(x) = self.named.borrow().get(&key) { return x.clone() }
        let x = self.lookup(name, ctx);
        self.named.borrow_mut().insert(key, x.clone());
        x
    }

    fn lookup(&self, name: &str, ctx: &Ctx) -> Option<Result<Hit, Ty>> {
        let top = |p: &Path, f: &File| f.symbols.iter().find(|s| *s.name == *name && s.parent.is_empty() && s.kind != Kind::Module).map(|s| Hit { path: p.into(), sym: s.clone() });
        if let Some(h) = top(&ctx.path, &ctx.file) { return Some(Ok(h)) }
        if let Some(x) = self.import(name, ctx) { return Some(x) }
        if self.fam == "rust" && (matches!(name, "crate" | "self" | "super") || self.units.iter().any(|u| u.name == name) || ctx.file.symbols.iter().any(|s| s.kind == Kind::Module && *s.name == *name)) {
            return Some(Err(Ty::Module(name.into(), ctx.path.clone(), self.module(name, &ctx.path))));
        }
        // Python `import a.b` rồi gõ `a.`.
        if self.fam == "python" && ctx.file.imports.iter().any(|i| i.name.split('.').next() == Some(name) && i.item.is_empty()) {
            return Some(Err(Ty::Module(name.into(), ctx.path.clone(), self.module(name, &ctx.path))));
        }
        for i in ctx.file.imports.iter().filter(|i| &*i.name == "*").take(12) {
            if let Some(h) = self.exported(&self.module(&i.module, &ctx.path), name, 3) { return Some(Ok(h)) }
        }
        let same = |p: &Path, f: &File| match self.fam {
            "go" => p.parent() == ctx.path.parent(),
            "js" | "python" | "rust" => false,
            "php" | "jvm" => f.package == ctx.file.package,
            _ => true,
        };
        let mut v: Vec<_> = self.all(name).filter(|(_, s)| s.parent.is_empty() && s.kind != Kind::Module).filter(|(p, _)| self.at.get(*p).is_some_and(|i| same(p, &self.files[*i].1))).map(|(p, s)| Hit { path: p.clone(), sym: s.clone() }).collect();
        v.sort_by_key(|h| -self.near(&ctx.path, &h.path));
        v.into_iter().next().map(Ok)
    }

    /// Mọi ký hiệu mang tên này trong dự án.
    fn all<'e>(&'e self, name: &str) -> impl Iterator<Item = (&'e PathBuf, &'e Symbol)> {
        let names = self.names.get_or_init(|| {
            let mut m: HashMap<Arc<str>, Vec<(u32, u32)>> = HashMap::new();
            for (i, (_, f)) in self.files.iter().enumerate() { for (j, s) in f.symbols.iter().enumerate() { m.entry(s.name.clone()).or_default().push((i as u32, j as u32)) } }
            m
        });
        names.get(name).into_iter().flatten().map(|(i, j)| { let (p, f) = &self.files[*i as usize]; (p, &f.symbols[*j as usize]) })
    }

    fn global(&self, name: &str, from: &Path, ok: impl Fn(&Symbol) -> bool) -> Vec<Hit> {
        let mut v: Vec<_> = self.all(name).filter(|(_, s)| ok(s)).map(|(p, s)| Hit { path: p.clone(), sym: s.clone() }).collect();
        v.sort_by_key(|h| (-self.near(from, &h.path) - if self.reachable(&h.path) { 20 } else { 0 }, h.sym.ty.is_empty()));
        v
    }

    // ---- Kiểu ----

    fn context(&self, path: &Path) -> Ctx {
        let file = if path == self.rel { self.here.clone() } else {
            self.get(path).map(|x| x.1).or_else(|| path.is_absolute().then(|| self.r.index.outside(path, || vec![path.into()]).first().map(|x| x.1.clone())).flatten()).unwrap_or_default()
        };
        Ctx { path: path.into(), file, class: String::new(), local: false }
    }

    /// Nơi khai báo một kiểu.
    fn def(&self, ty: &str, from: &Path) -> Option<Hit> {
        let t = &ty[..ty.find(['<', '[', '(', ' ']).unwrap_or(ty.len())];
        let ctx = self.context(from);
        if let Some(i) = t.rfind(['.', ':', '\\']) {
            let q = t[..i].trim_end_matches(':').trim_start_matches('\\');
            let last = &t[i + 1..];
            if let Some(Err(Ty::Module(_, _, f))) = self.named(q, &ctx) && let Some(h) = self.exported(&f, last, 4) { return Some(h) }
            if let Some(h) = self.exported(&self.module(q, from), last, 4) { return Some(h) }
            if self.strict { return None }
        }
        let b = bare(t);
        if b.is_empty() { return None }
        // Kiểu trong gói ngoài: file cùng thư mục đã đọc chung một lượt.
        if from.is_absolute() && self.fam == "go" {
            let d = from.parent()?;
            let v = self.r.index.outside(d, || imports::go_files(d));
            if let Some(h) = self.exported(&v, b, 0) { return Some(h) }
        }
        match self.named(b, &ctx) {
            Some(Ok(h)) if h.sym.kind.is_type() || !h.sym.ty.is_empty() => Some(h),
            _ if from.is_absolute() || self.strict => None,
            _ => self.global(b, from, |s| s.kind.is_type()).into_iter().next(),
        }
    }

    fn spend(&self) -> bool {
        self.budget.set(self.budget.get().saturating_sub(1));
        self.budget.get() > 0
    }

    /// Kiểu của một ký hiệu; với hàm là kiểu trả về.
    fn result(&self, h: &Hit) -> Option<Ty> {
        if !self.spend() { return None }
        let t = &*h.sym.ty;
        if let Some(e) = t.strip_prefix('=') {
            let mut c = self.context(&h.path);
            c.class = h.sym.parent.to_string();
            return self.eval(e, &c);
        }
        match t {
            "" if h.sym.kind.is_type() => Some(Ty::Named(h.sym.name.to_string(), h.path.clone())),
            "" => None,
            "Self" | "self" | "this" | "static" | "$this" | "&Self" | "&mut Self" | "\"Self\"" => Some(Ty::Named(h.sym.parent.to_string(), h.path.clone())),
            _ if h.sym.kind == Kind::Type => Some(Ty::Named(h.sym.name.to_string(), h.path.clone())),
            _ => Some(Ty::Named(t.replace("Self", &h.sym.parent), h.path.clone())),
        }
    }

    fn inner(&self, t: Ty, last: bool) -> Option<Ty> {
        let Ty::Named(t, p) = t else { return None };
        let t = self.alias(&peel(&t), &p);
        let (n, a) = generic(&t.0)?;
        let map = matches!(&*n, "Map" | "HashMap" | "BTreeMap" | "Record" | "dict" | "Dict" | "Dictionary" | "MutableMap");
        let x = if last || map { a.last() } else { a.iter().find(|x| !x.starts_with('\'')) }?;
        Some(Ty::Named(x.clone(), t.1))
    }

    fn awaited(&self, t: Ty) -> Ty {
        if let Ty::Named(s, _) = &t && let Some((n, _)) = generic(&peel(s)) && matches!(n.rsplit('.').next(), Some("Promise" | "Future" | "Task" | "ValueTask" | "Coroutine" | "Awaitable" | "PromiseLike" | "Observable")) {
            return self.inner(t.clone(), true).unwrap_or(t);
        }
        t
    }

    fn of(&self, of: &Of, ctx: &Ctx) -> Option<Ty> {
        if !self.spend() { return None }
        match of {
            Of::Unknown => None,
            Of::Type(t) if t.is_empty() => None,
            Of::Type(t) => Some(Ty::Named(t.clone(), ctx.path.clone())),
            Of::Expr(e) => self.eval(e, ctx),
            Of::Prop(o, n) => { let t = self.of(o, ctx)?; self.step(&t, n) }
            Of::Elem(o) => { let t = self.of(o, ctx)?; self.inner(t, false) }
            Of::Nth(o, i) => {
                let Ty::Named(t, p) = self.of(o, ctx)? else { return None };
                let s = t.trim().trim_start_matches("tuple");
                let tuple = s.starts_with('(') || (s.starts_with('[') && s.ends_with(']') && matches!(self.fam, "js" | "python"));
                if tuple { return split_top(&s[1..s.len() - 1], ',').get(*i).map(|x| Ty::Named(x.rsplit(' ').next().filter(|_| self.fam == "go").unwrap_or(x).to_string(), p)) }
                (*i == 0).then_some(Ty::Named(t, p))
            }
        }
    }

    /// Kiểu của một biểu thức.
    fn eval(&self, e: &str, ctx: &Ctx) -> Option<Ty> {
        if !self.spend() || self.depth.get() > 40 { return None }
        self.depth.set(self.depth.get() + 1);
        let t = self.chain(e, ctx);
        self.depth.set(self.depth.get() - 1);
        t
    }

    fn chain(&self, e: &str, ctx: &Ctx) -> Option<Ty> {
        let mut e = e.trim().trim_end_matches(';').trim();
        let mut wait = false;
        loop {
            let b = e;
            for p in ["&mut ", "&", "*", "!", "try! ", "try? ", "try ", "yield ", "...", "co_await "] { if let Some(r) = e.strip_prefix(p) { e = r.trim_start() } }
            if let Some(r) = e.strip_prefix("await ") { (e, wait) = (r.trim_start(), true) }
            if e == b { break }
        }
        let named = |t: &str| Some(Ty::Named(t.to_string(), ctx.path.clone()));
        let done = |t: Option<Ty>| if wait { t.map(|t| self.awaited(t)) } else { t };
        // `x as T`
        if let Some((_, t)) = e.rsplit_once(" as ") && !t.contains([')', '(', '}']) && self.fam != "python" { return named(t.trim()) }
        let first = e.chars().next()?;
        let string = match self.fam { "js" | "csharp" | "php" | "go" => "string", "python" => "str", "rust" => "str", _ => "String" };
        let (mut cur, mut rest): (Ty, &str);
        if matches!(first, '"' | '\'' | '`') {
            let end = e[1..].find(first)? + 2;
            (cur, rest) = (named(string)?, &e[end..]);
        } else if first.is_ascii_digit() {
            return named(match self.fam { "js" => "number", _ => "int" });
        } else if first == '(' {
            let c = close(e)?;
            (cur, rest) = (self.eval(&e[1..c], ctx)?, &e[c + 1..]);
        } else if first == '[' {
            let c = close(e)?;
            let inner = split_top(&e[1..c], ',').first().and_then(|x| self.eval(x, ctx));
            let t = match inner { Some(Ty::Named(t, _)) => t, _ => "any".into() };
            // Go: `[]T{…}`.
            if self.fam == "go" { return named(e.split('{').next()?) }
            (cur, rest) = (named(&if self.fam == "python" { format!("list[{t}]") } else { format!("{t}[]") })?, &e[c + 1..]);
        } else if let Some(r) = e.strip_prefix("new ") {
            let end = r.find(['(', '{', ';']).unwrap_or(r.len());
            let after = r[end..].starts_with('(').then(|| close(&r[end..]).map(|c| end + c + 1)).flatten().unwrap_or(r.len().min(end));
            (cur, rest) = (named(r[..end].trim())?, &r[after..]);
        } else {
            let end = e.find(|c: char| !(word(c) || matches!(c, '$' | '@'))).unwrap_or(e.len());
            if end == 0 { return None }
            let (name, tail) = e.split_at(end);
            (cur, rest) = self.head(name, tail, ctx)?;
        }
        // Các vế nối tiếp.
        for _ in 0..24 {
            let r = rest.trim_start();
            if let Some(x) = r.strip_prefix('?').filter(|_| self.fam == "rust" || r.starts_with("?.") || r.starts_with("?->")) {
                if self.fam == "rust" { cur = self.inner(cur, false)?; }
                rest = x;
                continue;
            }
            if let Some(x) = r.strip_prefix('!').filter(|x| x.is_empty() || x.starts_with(['.', ')', '!', '['])) { rest = x; continue }
            if r.starts_with('[') && let Some(c) = close(r) { cur = self.inner(cur, true)?; rest = &r[c + 1..]; continue }
            if r.starts_with('(') && let Some(c) = close(r) { cur = self.called(cur); rest = &r[c + 1..]; continue }
            let Some(x) = r.strip_prefix("::").or(r.strip_prefix("->")).or(r.strip_prefix('.')).or(r.strip_prefix(':').filter(|_| self.fam == "lua")) else {
                // Toán tử: chỉ giữ vế trái của `??` và `||`.
                return if r.is_empty() || r.starts_with("??") || r.starts_with("||") || r.starts_with("?:") || r.starts_with(['{', ',', ';', ')']) || r.starts_with("or ") { done(Some(cur)) } else { None };
            };
            let x = x.trim_start();
            if let Some(t) = x.strip_prefix('(') { let c = t.find(')')?; cur = named(&t[..c])?; rest = &t[c + 1..]; continue }
            let end = x.find(|c: char| !(word(c) || c == '$')).unwrap_or(x.len());
            let (name, mut tail) = x.split_at(end);
            if name.is_empty() { return None }
            if name == "await" && self.fam == "rust" { cur = self.awaited(cur); rest = tail; continue }
            // `f<T>(…)` và `f::<T>(…)`: kết quả thường mang chính kiểu T.
            let turbo = tail.strip_prefix("::").unwrap_or(tail);
            let mut arg = None;
            if turbo.starts_with('<') && let Some(i) = turbo.find(">(") { arg = Some(&turbo[1..i]); tail = &turbo[i + 1..] }
            let call = tail.trim_start().starts_with('(');
            let next = self.step(&cur, name);
            cur = match (next, arg) {
                (Some(Ty::Named(t, _)), Some(a)) if t.len() == 1 || t.contains("<T>") => named(&t.replace("<T>", &format!("<{a}>")).replace('T', a))?,
                (Some(t), _) => t,
                (None, Some(a)) => named(a)?,
                // `Kiểu::new(…)` không ghi kiểu trả về thì coi như ra chính kiểu đó.
                (None, None) if call && matches!(name, "new" | "default" | "create" | "from" | "getInstance" | "builder" | "make" | "of" | "shared" | "instance") => cur,
                _ => return None,
            };
            rest = tail;
            if call && let Some(c) = close(tail.trim_start()) { rest = &tail.trim_start()[c + 1..] }
        }
        done(Some(cur))
    }

    /// Gọi một giá trị: `(a) => R` ra R.
    fn called(&self, t: Ty) -> Ty {
        match &t {
            Ty::Named(s, p) if s.contains("=>") => Ty::Named(s.rsplit("=>").next().unwrap_or("").trim().into(), p.clone()),
            Ty::Named(s, p) if s.starts_with("func(") => Ty::Named(s.rsplit(')').next().unwrap_or("").trim().into(), p.clone()),
            _ => t,
        }
    }

    /// Vế đầu của chuỗi: biến, `this`, hàm, kiểu, module.
    fn head<'s>(&self, name: &str, tail: &'s str, ctx: &Ctx) -> Option<(Ty, &'s str)> {
        let here = |t: &str| Some(Ty::Named(t.to_string(), ctx.path.clone()));
        let turbo = tail.strip_prefix("::").unwrap_or(tail);
        let mut arg = None;
        let mut tail = tail;
        if turbo.starts_with('<') && let Some(i) = turbo.find(">(") { arg = Some(turbo[1..i].to_string()); tail = &turbo[i + 1..] }
        let called = tail.starts_with('(').then(|| close(tail)).flatten();
        let next = called.map_or(tail, |c| &tail[c + 1..]);
        if matches!(name, "this" | "self" | "$this" | "Self" | "static" | "cls") && !ctx.class.is_empty() && !(self.fam == "rust" && name == "self" && tail.starts_with("::")) { return Some((here(&ctx.class)?, next)) }
        if matches!(name, "super" | "parent" | "base") && !ctx.class.is_empty() && !tail.starts_with("::super") {
            let f = self.context(&ctx.path).file;
            if let Some(b) = f.bases.iter().find(|b| *b.0 == *ctx.class) { return Some((here(&b.1)?, next)) }
        }
        if ctx.local && let Some(l) = self.locals.iter().rev().find(|l| l.name == name) && !l.function {
            let t = self.of(&l.of, ctx);
            // Biến chưa rõ kiểu: đừng nhầm sang ký hiệu trùng tên ở nơi khác.
            return Some((if called.is_some() { self.called(t?) } else { t? }, next));
        }
        // Go: `Kiểu{…}`, `make(T)`, `new(T)`.
        if self.fam == "go" && let Some(c) = called && matches!(name, "make" | "new") { return Some((here(split_top(&tail[1..c], ',').first()?)?, next)) }
        if self.fam == "go" && let Some(c) = called && name == "append" { return Some((self.eval(split_top(&tail[1..c], ',').first()?, ctx)?, next)) }
        if self.fam == "js" && called.is_some() && name == "fetch" { return Some((here("Promise<Response>")?, next)) }
        if self.fam == "rust" && called.is_some_and(|_| matches!(name, "Some" | "Ok")) { let c = called?; let Ty::Named(t, p) = self.eval(&tail[1..c], ctx)? else { return None }; return Some((Ty::Named(format!("Option<{t}>"), p), next)) }
        // Thành viên gọi không cần `this`.
        if matches!(self.fam, "jvm" | "csharp" | "swift" | "c" | "dart" | "ruby") || name.starts_with('@') {
            let own = (!ctx.class.is_empty()).then(|| self.members(&Ty::Named(ctx.class.clone(), ctx.path.clone())).into_iter().find(|h| *h.sym.name == *name)).flatten();
            if let Some(h) = own { return Some((self.result(&h)?, next)) }
        }
        match self.named(name, ctx) {
            Some(Err(m)) => Some((m, tail)),
            Some(Ok(h)) => {
                let t = self.result(&h);
                let t = match (t, arg) { (Some(Ty::Named(t, _)), Some(a)) if t.len() == 1 => here(&a), (None, Some(a)) => here(&a), (t, _) => t };
                Some((if called.is_some() && !h.sym.kind.callable() { self.called(t?) } else { t? }, next))
            }
            None if name.starts_with(char::is_uppercase) || !lexicon::members(self.fam, name).is_empty() => Some((here(name)?, next)),
            None => None,
        }
    }

    fn step(&self, t: &Ty, name: &str) -> Option<Ty> {
        if !self.spend() { return None }
        if let Ty::Module(m, from, files) = t {
            if let Some(h) = self.exported(files, name, 4) { return self.result(&h) }
            let sep = if self.fam == "rust" { "::" } else { "." };
            let full = format!("{m}{sep}{name}");
            let sub = self.module(&full, from);
            return (!sub.is_empty()).then_some(Ty::Module(full, from.clone(), sub));
        }
        if let Some(h) = self.members(t).into_iter().find(|h| *h.sym.name == *name) { return self.result(&h) }
        let Ty::Named(s, p) = t else { return None };
        let (s, p) = self.alias(&peel(s), p);
        let ret = self.builtin(&s).split(' ').find_map(|m| { let (n, r) = m.split_once(':')?; (n.trim_end_matches("()") == name).then(|| r.to_string()) })?;
        match &*ret {
            "=" => Some(Ty::Named(s, p)),
            "T" | "V" => self.inner(Ty::Named(s, p), &*ret == "V"),
            r if r.contains("<T>") => { let Ty::Named(x, p) = self.inner(Ty::Named(s, p), false)? else { return None }; Some(Ty::Named(r.replace("<T>", &format!("<{x}>")).replace("<V>", &format!("<{x}>")), p)) }
            r => Some(Ty::Named(r.into(), p)),
        }
    }

    fn builtin(&self, ty: &str) -> &'static str {
        let g = generic(ty).map(|g| g.0);
        let n = g.as_deref().unwrap_or(ty);
        let n = bare(n);
        let n = match (self.fam, n) { ("rust", "Array") => "Vec", ("rust", "IntoIter") => "Iter", ("python", "Array") => "list", (_, n) => n };
        lexicon::members(self.fam, n)
    }

    /// Lần qua bí danh kiểu: `type A = B<C>`.
    fn alias(&self, t: &str, from: &Path) -> (String, PathBuf) {
        let (mut t, mut from) = (t.to_string(), from.to_path_buf());
        for _ in 0..6 {
            if !self.spend() { break }
            let next = if let Some(x) = t.strip_prefix("typeof ") { self.eval(x, &self.context(&from)) } else if let Some(x) = t.strip_prefix("ReturnType<typeof ") { self.eval(&format!("{}()", x.trim_end_matches('>')), &self.context(&from)) } else if t.contains(['<', '[', '{', '(', '.']) { None } else {
                self.def(&t, &from).filter(|h| h.sym.kind == Kind::Type && !h.sym.ty.is_empty()).map(|h| Ty::Named(h.sym.ty.to_string(), h.path))
            };
            match next { Some(Ty::Named(n, p)) => { let n = peel(&n); if n == t { break } (t, from) = (n, p) } _ => break }
        }
        (t, from)
    }

    fn members(&self, t: &Ty) -> Vec<Hit> {
        let Ty::Named(s, p) = t else { return self.collect(t) };
        if !self.strict { return self.collect(t) }
        let key = (s.clone(), p.clone());
        if let Some(v) = self.inside.borrow().get(&key) { return v.to_vec() }
        let v = Arc::new(self.collect(t));
        self.inside.borrow_mut().insert(key, v.clone());
        v.to_vec()
    }

    fn collect(&self, t: &Ty) -> Vec<Hit> {
        let mut out = vec![];
        match t {
            Ty::Module(_, _, files) => {
                let all = self.fam == "python" || self.fam == "rust" || files.iter().any(|f| f.0.is_absolute() && self.fam == "js");
                for (p, f) in files { for s in f.symbols.iter().filter(|s| s.parent.is_empty() && (s.exported || all)) { out.push(Hit { path: p.clone(), sym: s.clone() }) } }
                for (p, f) in files { for i in f.imports.iter().filter(|i| &*i.name == "*").take(40) { if self.spend() { out.extend(self.members(&Ty::Module(String::new(), p.clone(), self.module(&i.module, p)))) } } }
            }
            Ty::Named(s, from) => {
                let mut seen = HashSet::new();
                // Đối tượng khai báo tại chỗ mang tên riêng: `api.users`, `useAuth()`.
                if s.contains(['.', '(']) && !s.contains(['<', '{', ' ']) {
                    self.gather(s, from, &mut out);
                    if !out.is_empty() { return out }
                }
                let (s, from) = self.alias(&peel(s), from);
                if s.starts_with('{') {
                    let f = symbols::read("typescript", Path::new("x"), &format!("type X = {s}"));
                    return f.symbols.into_iter().filter(|x| &*x.parent == "X").map(|mut sym| { sym.line = u32::MAX; Hit { path: from.clone(), sym } }).collect();
                }
                self.class(&s, &from, &mut seen, &mut out);
            }
        }
        out
    }

    fn gather(&self, name: &str, path: &Path, out: &mut Vec<Hit>) {
        let mut push = |p: &PathBuf, f: &File| out.extend(f.symbols.iter().filter(|s| *s.parent == *name).map(|s| Hit { path: p.clone(), sym: s.clone() }));
        if path.is_absolute() {
            let v = if self.fam == "go" { path.parent().map(|d| self.r.index.outside(d, || imports::go_files(d))) } else { Some(self.r.index.outside(path, || vec![path.into()])) };
            for (p, f) in v.iter().flat_map(|v| v.iter()) { push(p, f) }
            return;
        }
        let unit = self.unit(path).map(|u| &u.dir);
        for (p, f) in self.files.iter() {
            let ok = match self.fam {
                "js" | "python" | "php" => p == path,
                "go" => p.parent() == path.parent(),
                _ if self.r.language == "java" => p == path,
                _ => self.unit(p).map(|u| &u.dir) == unit,
            };
            if ok { push(p, f) }
        }
    }

    fn class(&self, name: &str, from: &Path, seen: &mut HashSet<(String, PathBuf)>, out: &mut Vec<Hit>) {
        if !self.spend() || seen.len() > 24 { return }
        let def = self.def(name, from);
        let (name, path) = match &def { Some(h) => (h.sym.name.to_string(), h.path.clone()), None => (bare(name).to_string(), from.to_path_buf()) };
        if name.is_empty() || !seen.insert((name.clone(), path.clone())) { return }
        // Phần mở rộng cho kiểu có sẵn cũng tính.
        let n = out.len();
        self.gather(&name, &path, out);
        if out.len() == n && def.is_none() && !path.is_absolute() && !matches!(self.fam, "js" | "python" | "go") {
            for (p, f) in self.files.iter() { out.extend(f.symbols.iter().filter(|s| *s.parent == *name).map(|s| Hit { path: p.clone(), sym: s.clone() })) }
        }
        let file = self.context(&path).file;
        let mut bases: Vec<_> = file.bases.iter().filter(|b| *b.0 == *name).map(|b| b.1.to_string()).collect();
        if !matches!(self.fam, "js" | "python" | "php") { for (p, f) in self.files.iter() { if *p != path && (self.fam != "go" || p.parent() == path.parent()) { bases.extend(f.bases.iter().filter(|b| *b.0 == *name).map(|b| b.1.to_string())) } } }
        for b in bases { self.class(&b, &path, seen, out) }
    }

    // ---- Chữ ký ----

    /// Tham số và chú thích của một ký hiệu, đọc từ chính file của nó.
    fn describe(&self, h: &Hit) -> (String, String) {
        if h.sym.line == u32::MAX { return Default::default() }
        let text = self.text(&h.path);
        let lines: Vec<&str> = text.lines().skip(h.sym.line.saturating_sub(30) as usize).take(60).collect();
        let at = h.sym.line.min(30) as usize;
        let Some(line) = lines.get(at) else { return Default::default() };
        let mut params = String::new();
        if h.sym.kind.callable() && let Some(i) = line.find(&*h.sym.name) {
            let tail = lines[at..].iter().take(24).copied().collect::<Vec<_>>().join("\n");
            let mut r = after_generics(&tail[i + h.sym.name.len()..]);
            if let Some(x) = r.find('(') { let gap = &r[..x]; if gap.len() < 80 && !gap.contains(';') { r = &r[x..]; if let Some(c) = close(r) { params = r[..=c].split_whitespace().collect::<Vec<_>>().join(" ").replace("( ", "(").replace("(&mut self, ", "(").replace("(&self, ", "(").replace("(self, ", "(").replace(",)", ")").replace(" )", ")") } } }
        }
        let mut doc = vec![];
        for l in lines[..at].iter().rev() {
            let l = l.trim();
            if l.starts_with("#[") || l.starts_with('@') { continue }
            let c = l.starts_with("//") || l.starts_with("/*") || l.starts_with('*') || (l.starts_with('#') && !l.starts_with("#!") && !matches!(self.fam, "c")) || (l.starts_with("--") && matches!(self.fam, "sql" | "lua"));
            if !c { break }
            let l = l.trim_start_matches(['/', '*', '!', '#', '-']).trim_end_matches("*/").trim();
            if !l.is_empty() { doc.push(l) }
            if doc.len() > 11 { break }
        }
        doc.reverse();
        if self.fam == "python" && doc.is_empty() {
            let mut it = lines[at..].iter().skip_while(|l| !l.trim_end().ends_with(':')).skip(1);
            if let Some(l) = it.next().map(|l| l.trim()) && let Some(q) = l.get(..3).filter(|q| matches!(*q, "\"\"\"" | "'''")) {
                let first = l[3..].trim_end_matches(q);
                doc.push(first);
                if !l[3..].contains(q) { doc.extend(it.map(|l| l.trim()).take_while(|l| !l.contains(q)).take(10)) }
            }
        }
        (params, doc.join("\n"))
    }

    fn item(&self, h: &Hit, from: usize, score: i32) -> Item {
        Item { label: h.sym.name.to_string(), name: h.sym.name.to_string(), kind: h.sym.kind, detail: h.path.to_string_lossy().into(), doc: h.sym.line.to_string(), from, insert: h.sym.name.to_string(), extra: None, score }
    }

    /// Bổ sung chữ ký và chú thích; chỉ làm cho những mục sẽ hiện.
    fn finish(&self, i: &mut Item, h: &Hit) {
        let (params, doc) = self.describe(h);
        let cut = |s: &str, n: usize| if s.chars().count() > n { s.chars().take(n).chain(['…']).collect() } else { s.to_string() };
        if !params.is_empty() { i.label = format!("{}{}", i.label, cut(&params, 36)) }
        let ty = if h.sym.ty.starts_with('=') || &*h.sym.ty == &*h.sym.name || &*h.sym.ty == format!("{}()", h.sym.name) { "" } else { &*h.sym.ty };
        let file = h.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        i.detail = if ty.is_empty() { file.clone() } else if h.path == self.rel { cut(ty, 30) } else { format!("{} · {file}", cut(ty, 24)) };
        let path = if h.path.is_absolute() { file } else { h.path.to_string_lossy().into_owned() };
        i.doc = self.card(h, &params, &doc, &path);
    }

    fn card(&self, h: &Hit, params: &str, doc: &str, path: &str) -> String {
        let own = if h.sym.parent.is_empty() { String::new() } else { format!("{}.", h.sym.parent) };
        let ty = if h.sym.ty.is_empty() || h.sym.ty.starts_with('=') { String::new() } else { format!(": {}", h.sym.ty) };
        let line = if h.sym.line == u32::MAX { String::new() } else { format!(":{}", h.sym.line + 1) };
        let doc = if doc.is_empty() { String::new() } else { format!("\n\n{doc}") };
        format!("```{}\n{own}{}{params}{ty}\n```{doc}\n\n{path}{line}", self.r.language, h.sym.name)
    }
}

/// Biến trong ngôn ngữ chưa có bộ phân tích: đọc các dòng phía trên.
fn plain_locals(text: &str, offset: usize, language: &str) -> Vec<Local> {
    static VAR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(?:(?:late|final|const|var|let|val|my|local)\s+)+(?:([A-Z][\w.<>?, ]*?)\s+)?([a-z_$]\w*)\s*(?::\s*([\w<>\[\].?]+)\s*)?(?:=\s*([^;\n]*)|;|in\s+([\w.]+))").unwrap());
    static TYPED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[(,{\n]\s*(?:(?:required|final|const|covariant)\s+)*([A-Z]\w*(?:<[\w<>?, ]*>)?\??|int|double|bool|num|dynamic)\s+([a-z_]\w*)\s*(?:[,)=;}])").unwrap());
    if !matches!(language, "dart" | "scala" | "groovy" | "zig" | "solidity" | "julia" | "perl" | "powershell" | "elixir" | "haskell" | "nim" | "crystal" | "vb" | "fsharp") { return vec![] }
    let from = text[..offset].floor_char_boundary(offset.saturating_sub(12_000));
    let t = &text[from..offset];
    let mut out: Vec<Local> = vec![];
    for c in VAR.captures_iter(t) {
        let of = c.get(1).or(c.get(3)).map(|m| Of::Type(m.as_str().into())).or_else(|| c.get(4).map(|m| Of::Expr(m.as_str().into()))).or_else(|| c.get(5).map(|m| Of::Elem(Box::new(Of::Expr(m.as_str().into()))))).unwrap_or(Of::Unknown);
        let m = c.get(2).unwrap();
        out.push(Local { name: m.as_str().into(), at: from + m.start(), of, function: false, scope: 0 });
    }
    for c in TYPED.captures_iter(t) { let m = c.get(2).unwrap(); out.push(Local { name: m.as_str().into(), at: from + m.start(), of: Of::Type(c[1].into()), function: false, scope: 0 }) }
    out.sort_by_key(|l| l.at);
    out
}

fn top(mut v: Vec<Item>) -> Vec<Item> {
    v.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.len().cmp(&b.name.len())).then_with(|| a.name.cmp(&b.name)).then_with(|| a.detail.cmp(&b.detail)));
    v.truncate(MAX_ITEMS);
    v
}

fn simple(name: &str, kind: Kind, detail: &str, from: usize, score: i32) -> Item {
    Item { label: name.into(), name: name.into(), kind, detail: detail.into(), doc: String::new(), from, insert: name.into(), extra: None, score }
}

const JSX: &str = "className style id key ref onClick onChange onSubmit onBlur onFocus onKeyDown onMouseEnter onMouseLeave disabled value defaultValue placeholder type name href src alt title children role tabIndex htmlFor checked autoFocus required readOnly target rel width height";

pub fn complete(r: &Request) -> Vec<Item> {
    let fam = family(r.language);
    let from = prefix_at(r.text, r.offset, r.language);
    let prefix = &r.text[from..r.offset];
    let line_start = r.text[..r.offset].rfind('\n').map_or(0, |i| i + 1);
    let line = &r.text[line_start..from];
    // Số không phải tên.
    if prefix.starts_with(|c: char| c.is_ascii_digit()) { return vec![] }
    let tag = in_tag(r.text, from);
    let place = spot(r.text, r.offset, fam);
    match place {
        Spot::Comment => return vec![],
        Spot::Text(at) => return in_text(r, at, line, tag.is_some()),
        Spot::Code => {}
    }
    let eye = Eye::new(r, true);
    if eye.comment { return vec![] }
    let head = r.text[..from].trim_end();
    let same_line = head.len() >= line_start;
    // Đường dẫn đầy đủ trong câu import của Java, Kotlin, PHP, C#.
    static USING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:import|use|using)\s+(?:static\s+|function\s+|const\s+)?([\w.\\]*)$").unwrap());
    if matches!(fam, "jvm" | "php" | "csharp") && let Some(c) = USING.captures(line) { return eye.full_names(&format!("{}{prefix}", &c[1]), from - c[1].len()) }
    if fam == "python" && let Some(v) = eye.python_import(line, prefix, from) { return v }
    let member = head.ends_with("?.") || head.ends_with("->") || head.ends_with("::") || (head.ends_with('.') && !head.ends_with("..") && !(fam == "css" || fam == "html")) || (fam == "lua" && head.ends_with(':') && head.len() == from);
    if member && !matches!(fam, "text" | "markdown" | "json" | "yaml" | "toml" | "make") {
        let cut = head.trim_end_matches(['?', '.', ':', '-', '>']).len();
        return eye.member(cut, prefix, from, head.ends_with("::"));
    }
    if same_line && let Some(w) = head.split(|c: char| !word(c)).next_back() && head.len() < from {
        let naming = match fam {
            "rust" => matches!(w, "fn" | "struct" | "enum" | "trait" | "mod" | "type" | "let" | "macro_rules" | "static"),
            "go" => matches!(w, "func" | "type" | "var" | "package"),
            "js" => matches!(w, "function" | "class" | "interface" | "enum" | "type" | "let" | "const" | "var" | "namespace"),
            "python" => matches!(w, "def" | "class"),
            "css" | "sql" | "html" | "make" | "bash" | "text" | "markdown" | "json" | "yaml" | "toml" => false,
            _ => matches!(w, "fun" | "func" | "function" | "def" | "class" | "struct" | "enum" | "interface" | "trait" | "protocol" | "let" | "val" | "var" | "namespace" | "module" | "record" | "message" | "service"),
        };
        if naming && !r.explicit { return vec![] }
    }
    if let Some(tag) = &tag && matches!(r.language, "tsx" | "javascript" | "typescript") && !tag.is_empty() && !head.ends_with(['=', '{']) && head.len() < from { return eye.attributes(tag, prefix, from) }
    eye.anything(prefix, from, line, head)
}

/// Tên thẻ JSX/HTML đang mở mà con trỏ nằm trong đó.
fn in_tag(text: &str, offset: usize) -> Option<String> {
    let from = text.floor_char_boundary(offset.saturating_sub(3000));
    let (mut depth, mut quote) = (0, None);
    for (i, c) in text[from..offset].char_indices().rev() {
        match (quote, c) {
            (Some(q), c) => if c == q { quote = None },
            (None, '"' | '\'') => quote = Some(c),
            (None, '}') => depth += 1,
            (None, '{') => { depth -= 1; if depth < 0 { return None } }
            (None, '>') if depth == 0 && !text[..from + i].ends_with('=') => return None,
            (None, ';') if depth == 0 => return None,
            (None, '<') if depth == 0 => {
                let r = &text[from + i + 1..offset];
                let n: String = r.chars().take_while(|c| word(*c) || matches!(c, '.' | '-')).collect();
                return (n.len() < r.len() && !n.is_empty()).then_some(n);
            }
            _ => {}
        }
    }
    None
}

fn in_text(r: &Request, at: usize, line: &str, tag: bool) -> Vec<Item> {
    let inside = &r.text[at..r.offset];
    let fam = family(r.language);
    static CLASS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?:class(?:Name)?\s*=|classList\.\w+\(|\b(?:clsx|cn|cva|classNames|twMerge|querySelector\w*)\()[^;]*$"#).unwrap());
    static IMPORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*(?:import|export|from|require|include|use|part|@import|#\s*include|\}\s*from|.*\bfrom\s|.*\brequire\s*\(|.*\bimport\s*\(|[\w.]*\s*["`])"#).unwrap());
    if CLASS.is_match(line) && !inside.contains(['/', '<']) || (tag && CLASS.is_match(line)) {
        let from = r.offset - inside.chars().rev().take_while(|c| word(*c) || *c == '-').map(char::len_utf8).sum::<usize>();
        let q = &r.text[from..r.offset];
        let mut seen = HashSet::new();
        return top(r.index.family("css").iter().flat_map(|(p, f)| f.symbols.iter().filter(|s| s.kind == Kind::CssClass).map(move |s| (p, s)))
            .filter_map(|(p, s)| Some((score(q, &s.name)?, p, s))).filter(|x| seen.insert(x.2.name.clone()))
            .map(|(n, p, s)| simple(&s.name, Kind::CssClass, &p.file_name().unwrap_or_default().to_string_lossy(), from, n)).collect());
    }
    let importing = IMPORT.is_match(line) && matches!(fam, "js" | "go" | "dart" | "c" | "ruby" | "css" | "lua" | "php" | "bash");
    let from = at + inside.rfind('/').map_or(0, |i| i + 1);
    let q = &r.text[from..r.offset];
    let rel = r.path.strip_prefix(&r.index.root).unwrap_or(r.path);
    let units = r.index.units();
    let unit = units.iter().find(|u| rel.starts_with(&u.dir)).cloned().unwrap_or_default();
    let dir = &inside[..from - at];
    let alias = unit.alias.iter().find(|a| dir.starts_with(&a.0));
    let base = if let Some((a, to)) = alias { Some(symbols::normal(&unit.dir.join(to).join(&dir[a.len()..]))) }
        else if dir.starts_with('.') || (matches!(fam, "c" | "css" | "html") && !dir.starts_with('/')) || (fam == "dart" && importing && !dir.starts_with("package:")) { Some(symbols::normal(&rel.parent().unwrap_or(Path::new("")).join(dir))) }
        else if dir.starts_with('/') { ["public", "static", ""].iter().map(|d| unit.dir.join(d).join(dir.trim_start_matches('/'))).find(|d| r.index.root.join(d).is_dir()) }
        else { None };
    if let Some(base) = base && (importing || !dir.is_empty()) {
        let mut seen = HashSet::new();
        let mut out = vec![];
        for p in r.index.paths().iter() {
            let Ok(x) = p.strip_prefix(&base) else { continue };
            let mut parts = x.components();
            let Some(first) = parts.next() else { continue };
            let folder = parts.next().is_some();
            let mut name = first.as_os_str().to_string_lossy().into_owned();
            if *p == rel { continue }
            if importing && fam == "js" && !folder { for e in [".d.ts", ".ts", ".tsx", ".js", ".jsx", ".mjs"] { if let Some(s) = name.strip_suffix(e) { name = s.into(); break } } if name == "index" { continue } }
            if !seen.insert(name.clone()) { continue }
            let Some(n) = score(q, &name) else { continue };
            out.push(simple(&name, Kind::File, if folder { "…/" } else { "" }, from, n + if folder { 2 } else { 0 }));
        }
        return top(out);
    }
    if !importing { return vec![] }
    // Tên thư viện: những gì dự án đã dùng, hay dùng nhất đứng đầu.
    let mut count: HashMap<Arc<str>, i32> = HashMap::new();
    for (_, f) in r.index.family(fam) { for i in &f.imports { if !i.module.starts_with('.') { *count.entry(i.module.clone()).or_default() += 1 } } }
    for u in units.iter().filter(|_| fam == "go") {
        for p in r.index.paths().iter().filter(|p| p.extension().is_some_and(|e| e == "go") && p.starts_with(&u.dir)) {
            let d = p.parent().and_then(|d| d.strip_prefix(&u.dir).ok()).map(|d| d.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            count.entry(format!("{}/{d}", u.name).trim_end_matches('/').into()).or_default();
        }
    }
    for (a, _) in unit.alias.iter().filter(|_| fam == "js") { count.entry(a.as_str().into()).or_insert(3); }
    top(count.into_iter().filter_map(|(m, n)| Some(simple(&m, Kind::Module, "", at, score(inside, &m).or_else(|| score(inside, symbols::go_name(&m)))? + n.min(20)))).collect())
}

impl Eye<'_> {
    fn full_names(&self, typed: &str, from: usize) -> Vec<Item> {
        let sep = if self.fam == "php" { '\\' } else { '.' };
        let mut all: HashMap<String, (Kind, i32)> = HashMap::new();
        for (p, f) in self.files.iter() {
            if *p == self.rel { continue }
            if self.fam == "csharp" { if !f.package.is_empty() { all.entry(f.package.to_string()).or_insert((Kind::Module, 0)); } }
            else if !f.package.is_empty() { for s in f.symbols.iter().filter(|s| s.parent.is_empty() && s.exported) { all.insert(format!("{}{sep}{}", f.package, s.name), (s.kind, 0)); } }
            for i in &f.imports { let k = if i.item.is_empty() { i.module.to_string() } else { format!("{}{sep}{}", i.module, i.item) }; all.entry(k).or_insert((Kind::Class, 0)).1 += 1 }
        }
        let last = typed.rsplit(sep).next().unwrap_or("");
        top(all.into_iter().filter_map(|(n, (k, c))| {
            let s = if n.starts_with(typed) { 100 } else { score(last, n.rsplit(sep).next()?).filter(|_| !typed.contains(sep) && !typed.is_empty())? };
            Some(simple(&n, k, "", from, s + c.min(15)))
        }).collect())
    }

    fn python_import(&self, line: &str, prefix: &str, from: usize) -> Option<Vec<Item>> {
        static FROM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*from\s+([\w.]+)\s+import\s+(?:\(|[\w, ]*)$").unwrap());
        static MODULE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(?:from|import)\s+([\w.]*)$").unwrap());
        if let Some(c) = FROM.captures(line) {
            let files = self.module(&c[1], &self.rel);
            let mut out: Vec<_> = self.members(&Ty::Module(c[1].into(), self.rel.clone(), files.clone())).into_iter().filter_map(|h| { let n = score(prefix, &h.sym.name)?; let mut i = self.item(&h, from, n); self.finish(&mut i, &h); Some(i) }).collect();
            let dir = files.first().and_then(|f| f.0.file_name().is_some_and(|n| n == "__init__.py").then(|| f.0.parent().map(Path::to_path_buf)).flatten());
            if let Some(d) = dir { for (p, _) in self.files.iter().filter(|(p, _)| p.parent() == Some(&d)) { let n = p.file_stem().unwrap_or_default().to_string_lossy().into_owned(); if n != "__init__" && let Some(s) = score(prefix, &n) { out.push(simple(&n, Kind::Module, "", from, s)) } } }
            return Some(top(out));
        }
        let c = MODULE.captures(line)?;
        let typed = format!("{}{prefix}", &c[1]);
        let mut all: HashMap<String, i32> = HashMap::new();
        for (_, f) in self.files.iter() { for i in &f.imports { if !i.module.starts_with('.') { *all.entry(i.module.to_string()).or_default() += 1 } } }
        for (p, _) in self.files.iter() {
            let unit = self.unit(&self.rel).map(|u| u.dir.clone()).unwrap_or_default();
            let Ok(x) = p.strip_prefix(&unit) else { continue };
            let m = x.with_extension("").to_string_lossy().replace(['/', '\\'], ".");
            all.entry(m.trim_start_matches("src.").trim_end_matches(".__init__").into()).or_default();
        }
        let last = typed.rsplit('.').next().unwrap_or("").to_string();
        Some(top(all.into_iter().filter_map(|(m, n)| {
            let s = if m.starts_with(&typed) { 100 } else { score(&last, m.rsplit('.').next()?).filter(|_| !typed.contains('.'))? };
            Some(simple(&m, Kind::Module, "", from - c[1].len(), s + n.min(20)))
        }).collect()))
    }

    fn member(&self, end: usize, prefix: &str, from: usize, colons: bool) -> Vec<Item> {
        let start = expression(self.r.text, end);
        let recv = self.r.text[start..end].trim();
        if recv.is_empty() { return vec![] }
        let ctx = self.ctx();
        if self.fam == "sql" { return self.columns(recv, prefix, from) }
        let ty = self.eval(recv, &ctx);
        let mut hits = ty.as_ref().map(|t| self.members(t)).unwrap_or_default();
        let private_ok = ty.as_ref().is_some_and(|t| matches!(t, Ty::Named(n, _) if bare(n) == self.class)) || matches!(recv, "this" | "self" | "$this" | "cls");
        let same_unit = |h: &Hit| self.fam != "go" && self.fam != "rust" || h.sym.exported || h.path.parent() == self.rel.parent() || (self.fam == "rust" && !h.path.is_absolute());
        hits.retain(|h| same_unit(h) && (private_ok || h.sym.exported || matches!(self.fam, "js" | "rust" | "go" | "c" | "ruby" | "lua" | "python" | "dart")));
        let mut seen = HashSet::new();
        let mut found: Vec<(Item, Option<Hit>)> = vec![];
        for (rank, h) in hits.into_iter().enumerate() {
            let Some(n) = score(prefix, &h.sym.name) else { continue };
            if !seen.insert(h.sym.name.clone()) { continue }
            let hidden = if h.sym.name.starts_with("__") { 40 } else if h.sym.name.starts_with('_') { 10 } else { 0 };
            // Trường và hàm của chính lớp đứng trước thứ thừa kế.
            let n = n * 2 + self.used(&h.sym.name) - hidden - (rank as i32 / 12).min(12) + if colons == matches!(h.sym.kind, Kind::Field) { 0 } else { 6 };
            found.push((self.item(&h, from, n), Some(h)));
        }
        if let Some(Ty::Named(t, p)) = &ty {
            let (t, _) = self.alias(&peel(t), p);
            for m in self.builtin(&t).split(' ').filter(|m| !m.is_empty()) {
                let (n, r) = m.split_once(':').unwrap_or((m, ""));
                let (name, call) = n.strip_suffix("()").map_or((n, false), |n| (n, true));
                let Some(s) = score(prefix, name).filter(|_| seen.insert(name.into())) else { continue };
                let mut i = simple(name, if call { Kind::Method } else { Kind::Field }, match r { "=" => &t, "T" | "V" => "", r => r }, from, s * 2 + self.used(name) - 2);
                if call { i.label.push_str("()") }
                found.push((i, None));
            }
        }
        if self.fam == "rust" && let Some(Ty::Module(m, p, _)) = &ty { for u in self.submodules(m, p) { if let Some(n) = score(prefix, &u).filter(|_| seen.insert(u.as_str().into())) { found.push((simple(&u, Kind::Module, "", from, n * 2), None)) } } }
        if found.is_empty() || ty.is_none() {
            // Chưa suy được kiểu: những gì từng gọi trên chính biến này, rồi thành viên trùng tên trong dự án.
            for (n, c) in self.after_name(recv) {
                if n == prefix { continue }
                if let Some(s) = score(prefix, &n).filter(|_| seen.insert(n.as_str().into())) { found.push((simple(&n, Kind::Field, "", from, s * 2 + c.min(10)), None)) }
            }
            if !matches!(ty, Some(Ty::Module(..))) && (prefix.len() >= 2 || (self.r.explicit && !prefix.is_empty())) {
                for (p, f) in self.files.iter().filter(|(p, _)| self.reachable(p)) {
                    for s in f.symbols.iter().filter(|s| !s.parent.is_empty() && !s.kind.is_type() && s.kind != Kind::Variant) {
                        let Some(n) = score(prefix, &s.name) else { continue };
                        if n < 50 || !seen.insert(s.name.clone()) { continue }
                        let h = Hit { path: p.clone(), sym: s.clone() };
                        found.push((self.item(&h, from, n * 2 - 40 + self.near(&self.rel, p) / 2), Some(h)));
                    }
                }
            }
        }
        self.close_up(found)
    }

    fn submodules(&self, m: &str, from: &Path) -> Vec<String> {
        let dirs: Vec<PathBuf> = self.module(m, from).iter().map(|(p, _)| if matches!(p.file_stem().and_then(|s| s.to_str()), Some("mod" | "lib" | "main")) { p.parent().unwrap_or(Path::new("")).into() } else { p.with_extension("") }).collect();
        self.files.iter().filter_map(|(p, _)| { let s = p.file_stem()?.to_str()?; let d = p.parent()?; if s == "mod" { dirs.contains(&d.parent()?.to_path_buf()).then(|| d.file_name().map(|n| n.to_string_lossy().into_owned())).flatten() } else { (dirs.iter().any(|x| x == d) && !matches!(s, "lib" | "main")).then(|| s.to_string()) } }).collect()
    }

    /// Đọc chữ ký cho các mục còn lại sau khi xếp hạng.
    fn close_up(&self, mut v: Vec<(Item, Option<Hit>)>) -> Vec<Item> {
        v.sort_by(|a, b| b.0.score.cmp(&a.0.score).then_with(|| a.0.name.len().cmp(&b.0.name.len())).then_with(|| a.0.name.cmp(&b.0.name)).then_with(|| a.0.detail.cmp(&b.0.detail)));
        v.truncate(MAX_ITEMS);
        v.into_iter().map(|(mut i, h)| { if let Some(h) = h { self.finish(&mut i, &h) } i }).collect()
    }

    /// Tên này đã dùng mấy lần trong file.
    fn used(&self, name: &str) -> i32 {
        (self.r.text.matches(name).take(5).count() as i32) * 2
    }

    fn after_name(&self, recv: &str) -> HashMap<String, i32> {
        let mut out = HashMap::new();
        let last = recv.rsplit(['.', '>', ':']).next().unwrap_or(recv);
        if last.is_empty() || !last.chars().all(|c| word(c) || c == '$') { return out }
        let Ok(re) = Regex::new(&format!(r"{}\??(?:\.|->|::)([A-Za-z_]\w*)", regex::escape(last))) else { return out };
        // File hiện tại, rồi vài file gần nhất có dùng cùng tên biến.
        let mut near: Vec<_> = self.files.iter().map(|f| &f.0).filter(|p| p.parent() == self.rel.parent()).take(30).collect();
        near.insert(0, &self.rel);
        for p in near { for c in re.captures_iter(&self.text(p)) { *out.entry(c[1].to_string()).or_default() += 1 } }
        out
    }

    fn columns(&self, recv: &str, prefix: &str, from: usize) -> Vec<Item> {
        let re = Regex::new(&format!(r"(?i)\b(?:from|join|update|into)\s+([\w.]+)\s+(?:as\s+)?{}\b", regex::escape(recv))).ok();
        let table = re.and_then(|r| r.captures(self.r.text).map(|c| c[1].to_string())).unwrap_or(recv.into());
        let v = self.files.iter().flat_map(|(p, f)| f.symbols.iter().filter(|s| s.parent.eq_ignore_ascii_case(bare(&table))).map(|s| Hit { path: p.clone(), sym: s.clone() }));
        let mut seen = HashSet::new();
        self.close_up(v.filter_map(|h| Some((self.item(&h, from, score(prefix, &h.sym.name)?), Some(h)))).filter(|x| seen.insert(x.0.name.clone())).collect())
    }

    fn attributes(&self, tag: &str, prefix: &str, from: usize) -> Vec<Item> {
        let mut out = vec![];
        let mut seen = HashSet::new();
        if tag.starts_with(char::is_uppercase) && let Some(Ok(h)) = self.named(tag, &self.ctx()) {
            let (params, _) = self.describe(&h);
            let inner = params.trim_start_matches('(').trim_end_matches(')');
            // `({ a, b }: Props)`: kiểu nằm sau dấu hai chấm ngoài mọi ngoặc.
            let ty = split_top(split_top(inner, ',').first().copied().unwrap_or(""), ':').get(1).map(|s| s.to_string())
                .or_else(|| h.sym.ty.contains("FC<").then(|| generic(&h.sym.ty).and_then(|g| g.1.into_iter().next())).flatten()).unwrap_or(format!("{tag}Props"));
            for m in self.members(&Ty::Named(ty, h.path.clone())) { if let Some(n) = score(prefix, &m.sym.name).filter(|_| seen.insert(m.sym.name.to_string())) { out.push((self.item(&m, from, n + 30), Some(m))) } }
        }
        for a in JSX.split(' ') { if let Some(n) = score(prefix, a).filter(|_| seen.insert(a.into())) { out.push((simple(a, Kind::Field, "", from, n), None)) } }
        self.close_up(out)
    }

    fn anything(&self, prefix: &str, from: usize, line: &str, head: &str) -> Vec<Item> {
        if prefix.is_empty() && !self.r.explicit && !(head.ends_with('<') && head.len() == from) { return vec![] }
        let lower = |s: &str| s.starts_with(char::is_lowercase);
        let last = head.rsplit(|c: char| !word(c)).next().unwrap_or("");
        let types = matches!(last, "new" | "extends" | "implements" | "throws" | "instanceof" | "impl") || (head.ends_with(':') && !matches!(self.fam, "python" | "css" | "js")) || head.ends_with("->");
        let jsx = head.ends_with('<') && self.fam == "js";
        // Trong `import { … }` chỉ cần tên, không thêm import nữa.
        let importing = Regex::new(r"^\s*(?:import|from|use|#include|using)\b").unwrap().is_match(line);
        let mut found: Vec<(Item, Option<Hit>)> = vec![];
        let mut seen: HashSet<String> = HashSet::new();
        if importing && self.fam == "js" {
            static SRC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"from\s*['"]([^'"]+)['"]"#).unwrap());
            let rest = self.r.text[self.r.offset..].lines().next().unwrap_or("");
            if let Some(c) = SRC.captures(rest) {
                let files = self.module(&c[1], &self.rel);
                for h in self.members(&Ty::Module(c[1].into(), self.rel.clone(), files)) { if let Some(n) = score(prefix, &h.sym.name).filter(|_| seen.insert(h.sym.name.to_string())) { found.push((self.item(&h, from, n), Some(h))) } }
                return self.close_up(found);
            }
        }
        // Biến gần nhất đứng trước.
        for (i, l) in self.locals.iter().rev().enumerate() {
            let Some(n) = score(prefix, &l.name) else { continue };
            if l.at >= from || l.name == "esu" || !seen.insert(l.name.clone()) { continue }
            let ty = match &l.of { Of::Type(t) => t.clone(), of => match self.of(of, &self.ctx()) { Some(Ty::Named(t, _)) => t, _ => String::new() } };
            let ty = if ty.chars().count() > 34 { ty.chars().take(33).chain(['…']).collect() } else { ty };
            let n = n + 44 - (i as i32).min(14) - if types || jsx { 40 } else { 0 };
            found.push((simple(&l.name, if l.function { Kind::Function } else { Kind::Var }, &ty, from, n), None));
        }
        // Thành viên của lớp đang viết, gọi được không cần `this`.
        if !self.class.is_empty() && !jsx {
            let bare_call = matches!(self.fam, "jvm" | "csharp" | "swift" | "c" | "dart" | "ruby");
            let word_this = match self.fam { "js" => "this.", "python" | "rust" => "self.", "php" => "$this->", _ => "" };
            if bare_call || (!word_this.is_empty() && !prefix.is_empty()) {
                for h in self.members(&Ty::Named(self.class.clone(), self.rel.clone())) {
                    let Some(n) = score(prefix.trim_start_matches('$'), &h.sym.name) else { continue };
                    if h.sym.name.starts_with("__") || !seen.insert(format!("{}{}", if bare_call { "" } else { word_this }, h.sym.name)) { continue }
                    let mut i = self.item(&h, from, n + if bare_call { 32 } else { 2 });
                    if !bare_call { (i.insert, i.label) = (format!("{word_this}{}", h.sym.name), format!("{word_this}{}", h.sym.name)) }
                    found.push((i, Some(h)));
                }
            }
        }
        for i in self.here.imports.iter().filter(|i| &*i.name != "*" && !importing) {
            if self.fam == "c" || (self.fam == "csharp") || i.name.contains(['/', '.', ':']) { continue }
            let Some(n) = score(prefix, &i.name) else { continue };
            if !seen.insert(i.name.to_string()) { continue }
            let boost = 24 + self.used(&i.name) + if (types || jsx) && lower(&i.name) { -30 } else { 0 };
            match self.import(&i.name, &self.ctx()) {
                Some(Ok(h)) => { let mut x = self.item(&h, from, n + boost); (x.name, x.label, x.insert) = (i.name.to_string(), i.name.to_string(), i.name.to_string()); found.push((x, Some(h))) }
                _ => found.push((simple(&i.name, if i.item.is_empty() { Kind::Module } else { Kind::Text }, &i.module, from, n + boost), None)),
            }
        }
        // Mọi thứ trong dự án, kèm import nếu nằm ở file khác.
        let mut far: Vec<(i32, Hit)> = vec![];
        for (p, f) in self.files.iter() {
            let own = *p == self.rel;
            if !own && !self.reachable(p) { continue }
            let near = if own { 26 } else { self.near(&self.rel, p) / 2 };
            let package = self.fam == "go" && p.parent() == self.rel.parent();
            for s in &f.symbols {
                let nested = !s.parent.is_empty();
                if nested && !(matches!(self.fam, "sql") || (self.fam == "c" && s.kind == Kind::Variant)) { continue }
                if !own && !s.exported && !package { continue }
                if self.fam == "js" && jsx && lower(&s.name) { continue }
                if s.kind == Kind::Module && !own { continue }
                let Some(n) = score(prefix, &s.name) else { continue };
                // Ngoài file hiện tại mà chỉ khớp lác đác thì bỏ.
                if !own && !package && n < 30 && !prefix.is_empty() { continue }
                let fit = if types || jsx { if s.kind.is_type() || (jsx && !s.kind.is_type()) { 14 } else { -20 } } else { 0 };
                far.push((n + near + fit, Hit { path: p.clone(), sym: s.clone() }));
            }
        }
        far.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.path.cmp(&b.1.path)));
        far.truncate(MAX_ITEMS * 2);
        let mut same: HashMap<String, u32> = HashMap::new();
        for (n, h) in far {
            if seen.contains(&*h.sym.name) { continue }
            let c = same.entry(h.sym.name.to_string()).or_default();
            *c += 1;
            // Trùng tên ở nhiều file: giữ vài nơi gần nhất để chọn đúng import.
            if *c > if matches!(self.fam, "js" | "python" | "php" | "jvm" | "rust" | "go" | "dart") { 3 } else { 1 } { continue }
            let mut i = self.item(&h, from, n + self.used(&h.sym.name));
            if h.path != self.rel && !importing {
                let (extra, qualifier) = self.bring(&h);
                i.extra = extra;
                if let Some(q) = qualifier { i.insert = format!("{q}.{}", h.sym.name); i.label = i.insert.clone() }
            }
            found.push((i, Some(h)));
        }
        let local: HashSet<String> = found.iter().map(|x| x.0.name.clone()).collect();
        // Thư viện: tên mà những file khác trong dự án đang import.
        if !importing && !prefix.is_empty() {
            let mut lib: HashMap<(Arc<str>, Arc<str>, Arc<str>), i32> = HashMap::new();
            for (p, f) in self.files.iter().filter(|(p, _)| self.reachable(p)) {
                if *p == self.rel { continue }
                for i in f.imports.iter().filter(|i| !i.module.starts_with('.') && &*i.name != "*" && !i.name.contains(['/', '.', ':'])) { *lib.entry((i.name.clone(), i.module.clone(), i.item.clone())).or_default() += 1 }
            }
            for ((name, module, item), c) in lib {
                let Some(n) = score(prefix, &name).filter(|n| *n >= 40) else { continue };
                if local.contains(&*name) || seen.contains(&*name) { continue }
                let Some(extra) = imports::library(self.r.language, self.r.text, &name, &module, &item) else { continue };
                let mut i = simple(&name, if item.is_empty() { Kind::Module } else if lower(&name) { Kind::Function } else { Kind::Class }, &module, from, n + 6 + (c.ilog2() as i32 * 2).min(14) + if (types || jsx) && lower(&name) { -20 } else { 0 });
                i.extra = Some(extra);
                found.push((i, None));
            }
        }
        for k in lexicon::keywords(self.r.language).split(' ').filter(|k| !k.is_empty()) {
            let sql = self.fam == "sql" && lower(prefix);
            let k = if sql { k.to_lowercase() } else { k.to_string() };
            let Some(n) = score(prefix, &k).filter(|n| *n >= 50 || prefix.is_empty()) else { continue };
            if !local.contains(&k) && seen.insert(k.clone()) { found.push((simple(&k, Kind::Keyword, "", from, n + 12 - if types || jsx { 20 } else { 0 }), None)) }
        }
        // Từ đã có trong file: chỗ dựa cho mọi định dạng khác.
        if !prefix.is_empty() {
            let dash = matches!(self.fam, "css" | "html" | "yaml" | "toml");
            let mut words: HashMap<&str, i32> = HashMap::new();
            for (i, w) in self.r.text.split(|c: char| !(word(c) || (dash && c == '-'))).map(|w| (w.as_ptr() as usize - self.r.text.as_ptr() as usize, w)) {
                if w.len() >= 3 && w.len() < 60 && i != from && !w.starts_with(|c: char| c.is_ascii_digit()) { *words.entry(w).or_default() += 1 }
            }
            for (w, c) in words {
                if w == prefix || local.contains(w) || seen.contains(w) { continue }
                if let Some(n) = score(prefix, w).filter(|n| *n >= 50) { found.push((simple(w, Kind::Text, "", from, n - 14 + c.min(8)), None)) }
            }
        }
        self.close_up(found)
    }

    /// Cách dùng một ký hiệu ở file khác: dòng import cần thêm, và tên gói phải ghi trước.
    fn bring(&self, h: &Hit) -> (Option<(Range<usize>, String)>, Option<String>) {
        let file = self.context(&h.path).file;
        if self.fam == "go" {
            if h.path.parent() == self.rel.parent() { return (None, None) }
            let Some(u) = self.unit(&h.path) else { return (None, None) };
            let d = h.path.parent().and_then(|d| d.strip_prefix(&u.dir).ok()).map(|d| d.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            let module = format!("{}/{d}", u.name).trim_end_matches('/').to_string();
            if let Some(i) = self.here.imports.iter().find(|i| *i.module == *module) { return (None, Some(i.name.to_string())) }
            return (imports::library(self.r.language, self.r.text, &file.package, &module, ""), Some(file.package.to_string()));
        }
        // Cách những file khác đang gọi tới ký hiệu này, vd. `@/lib/api`.
        let known = || {
            let mut n: HashMap<&str, u32> = HashMap::new();
            for (p, f) in self.files.iter().filter(|(p, _)| self.reachable(p)) {
                for i in f.imports.iter().filter(|i| *i.item == *h.sym.name && !i.module.starts_with('.')) { if self.exported(&self.module(&i.module, p), &i.item, 3).is_some_and(|x| x.path == h.path) { *n.entry(&i.module).or_default() += 1 } }
            }
            n.into_iter().max_by_key(|x| (x.1, std::cmp::Reverse(x.0))).map(|x| x.0.to_string())
        };
        let module = imports::module_for(self.r.language, &self.rel, &h.path, &file, self.unit(&self.rel), self.unit(&h.path), &self.here, known);
        let Some(module) = module else { return (None, None) };
        // `use a::*`, `from a import *`, `import a.*`: đã có sẵn.
        if self.here.imports.iter().any(|i| *i.module == *module && &*i.item == "*") { return (None, None) }
        let item = if h.sym.default && self.fam == "js" { "default" } else { &h.sym.name };
        (imports::library(self.r.language, self.r.text, &h.sym.name, &module, item), None)
    }

    // ---- Định nghĩa ----

    fn target(&self) -> Vec<Hit> {
        self.resolve().hits
    }
}

/// Vị trí của `name` khi nó đứng thành một từ riêng.
fn words<'t>(text: &'t str, name: &'t str) -> impl Iterator<Item = usize> + 't {
    text.match_indices(name).map(|x| x.0).filter(move |i| !text[..*i].ends_with(word) && !text[i + name.len()..].starts_with(word))
}

/// Chỗ bắt đầu của chữ đang gõ.
pub fn prefix(text: &str, offset: usize, language: &str) -> usize {
    prefix_at(text, offset, language)
}

/// Đang viết chú thích thì không nhắc gì.
pub fn in_comment(text: &str, offset: usize, language: &str) -> bool {
    spot(text, offset, family(language)) == Spot::Comment
}

/// Con trỏ đứng sau `a.`, `a->`, `A::`.
pub fn after_dot(text: &str, offset: usize, language: &str) -> bool {
    let head = &text[..prefix_at(text, offset, language)];
    head.ends_with('.') || head.ends_with("->") || head.ends_with("::")
}

/// Tên dưới con trỏ.
pub fn word_at(text: &str, offset: usize) -> &str {
    let ok = |c: char| word(c) || c == '$';
    let from = text[..offset].char_indices().rev().take_while(|x| ok(x.1)).last().map_or(offset, |x| x.0);
    let end = text[offset..].find(|c: char| !ok(c)).map_or(text.len(), |i| offset + i);
    &text[from..end]
}

/// Nơi khai báo của tên dưới con trỏ; nhiều nơi khi không chắc.
pub fn define(r: &Request) -> Vec<Place> {
    let fam = family(r.language);
    if spot(r.text, r.offset, fam) == Spot::Comment { return vec![] }
    let mut eye = Eye::new(r, false);
    eye.look(eye.under().1);
    // Bấm vào đường dẫn trong câu import.
    if let Spot::Text(at) = spot(r.text, r.offset, fam) {
        let end = r.text[at..].find(['"', '\'', '`', '\n']).map_or(r.text.len(), |i| at + i);
        let s = &r.text[at..end];
        let abs = |p: &Path| r.index.root.join(p);
        if let Some((p, _)) = eye.module(s, &eye.rel).first() { return vec![Place { path: abs(p), line: 0, col: 0, len: 0 }] }
        let near = abs(&symbols::normal(&eye.rel.parent().unwrap_or(Path::new("")).join(s)));
        if !s.is_empty() && near.is_file() { return vec![Place { path: near, line: 0, col: 0, len: 0 }] }
    }
    eye.target().into_iter().filter(|h| h.sym.line != u32::MAX).map(|h| Place { path: r.index.root.join(&h.path), line: h.sym.line, col: h.sym.col, len: h.sym.name.encode_utf16().count() as u32 }).collect()
}

/// Chú thích khi rê chuột.
pub fn hover(r: &Request) -> Option<String> {
    if spot(r.text, r.offset, family(r.language)) != Spot::Code { return None }
    let mut eye = Eye::new(r, false);
    eye.look(eye.under().1);
    let h = eye.target().into_iter().next()?;
    let (params, doc) = eye.describe(&h);
    Some(eye.card(&h, &params, &doc, &h.path.to_string_lossy()))
}

#[cfg(test)]
mod tests;
