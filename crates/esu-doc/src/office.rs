//! Tài liệu nằm trong gói ZIP: Word, PowerPoint, OpenDocument và EPUB.
use crate::{Body, Doc, md};
use anyhow::{Context as _, Result};
use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashMap;
use std::io::{Cursor, Read as _};
use zip::ZipArchive;

/// Mỗi phần giải nén tối đa ngần này, để gói nén độc hại không làm tràn RAM.
const PART: u64 = 64 << 20;
const IMAGES: usize = 128 << 20;
/// Cây lồng sâu hơn mức này thì bỏ, để không tràn ngăn xếp.
const DEEP: usize = 200;

struct Zip(ZipArchive<Cursor<Vec<u8>>>, usize);

impl Zip {
    fn open(b: Vec<u8>) -> Result<Self> {
        Ok(Self(ZipArchive::new(Cursor::new(b)).context("Tài liệu bị hỏng")?, 0))
    }

    fn bytes(&mut self, name: &str) -> Option<Vec<u8>> {
        let f = self.0.by_name(name).ok()?;
        let mut out = vec![];
        f.take(PART + 1).read_to_end(&mut out).ok()?;
        (out.len() as u64 <= PART).then_some(out)
    }

    fn text(&mut self, name: &str) -> Option<String> {
        self.bytes(name).map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    fn image(&mut self, name: &str, doc: &mut Doc) {
        if doc.images.contains_key(name) || self.1 > IMAGES { return }
        if let Some(b) = self.bytes(name) {
            self.1 += b.len();
            doc.images.insert(name.into(), b);
        }
    }
}

fn xml(s: &str) -> Result<Document<'_>> {
    // XHTML trong EPUB có khai báo DTD.
    Document::parse_with_options(s, ParsingOptions { allow_dtd: true, ..ParsingOptions::default() }).context("Tài liệu bị hỏng")
}

fn attr<'a>(n: Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == name).map(|a| a.value())
}

fn child<'a, 'i>(n: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.tag_name().name() == name)
}

fn is(n: Node, name: &str) -> bool {
    n.tag_name().name() == name
}

/// Ghép đường dẫn trong gói với một địa chỉ tương đối.
fn join(base: &str, to: &str) -> String {
    let to = to.split(['#', '?']).next().unwrap_or("");
    let mut parts: Vec<&str> = if to.starts_with('/') { vec![] } else { base.split('/').collect() };
    if !to.starts_with('/') { parts.pop(); }
    for p in to.split('/') {
        match p { "" | "." => {} ".." => { parts.pop(); } p => parts.push(p) }
    }
    parts.join("/")
}

/// Quan hệ của một phần: mã → (đích, ở ngoài gói).
fn relations(z: &mut Zip, part: &str) -> HashMap<String, (String, bool)> {
    let (dir, name) = part.rsplit_once('/').unwrap_or(("", part));
    let Some(s) = z.text(&format!("{dir}/_rels/{name}.rels").trim_start_matches('/').to_string()) else { return HashMap::new() };
    let Ok(d) = xml(&s) else { return HashMap::new() };
    d.root_element().children().filter_map(|r| {
        let (id, to, out) = (attr(r, "Id")?, attr(r, "Target")?, attr(r, "TargetMode") == Some("External"));
        Some((id.into(), (if out { to.into() } else { join(part, to) }, out)))
    }).collect()
}

/// Một đoạn chữ cùng kiểu. Word hay cắt vụn, nên nối lại rồi mới bọc dấu.
#[derive(Clone, PartialEq, Default)]
struct Mark {
    bold: bool,
    italic: bool,
    strike: bool,
    up: i8,
    link: Option<String>,
}

#[derive(Default)]
struct Line {
    out: String,
    run: String,
    mark: Mark,
}

impl Line {
    fn put(&mut self, m: &Mark, t: &str) {
        if *m != self.mark { self.cut(); self.mark = m.clone() }
        self.run += t;
    }

    fn cut(&mut self) {
        let t = md::esc(&std::mem::take(&mut self.run)).replace('\n', "\\\n");
        if t.is_empty() { return }
        let m = &self.mark;
        let mut t = t;
        if m.up != 0 && !t.trim().is_empty() { let x = if m.up > 0 { "sup" } else { "sub" }; t = format!("<{x}>{t}</{x}>") }
        for (on, k) in [(m.strike, "~~"), (m.italic, "*"), (m.bold, "**")] { if on { t = md::wrap(k, &t) } }
        if let Some(l) = &m.link { t = format!("[{t}](<{}>)", l.replace(['<', '>', '\n'], "")) }
        self.out += &t;
    }

    fn raw(&mut self, t: &str) {
        self.cut();
        self.out += t;
    }

    fn end(mut self) -> String {
        self.cut();
        self.out
    }
}

/// Khối đã đọc; mục danh sách giữ mức lùi để ghép với mục bên cạnh.
enum Block {
    Text(String),
    Item { depth: usize, ordered: bool, text: String },
}

fn blocks(list: Vec<Block>) -> String {
    let mut out = String::new();
    let mut before = false;
    // Số thứ tự và bề rộng dấu của từng mức.
    let mut at: Vec<(usize, usize)> = vec![];
    for b in list {
        let (text, item) = match b {
            Block::Text(t) => { at.clear(); (t, false) }
            Block::Item { depth, ordered, text } => {
                let depth = depth.min(at.len()).min(8);
                at.truncate(depth + 1);
                if at.len() <= depth { at.push((0, 2)) }
                at[depth].0 += 1;
                let mark = if ordered { format!("{}. ", at[depth].0) } else { "- ".into() };
                at[depth].1 = mark.len();
                let pad: usize = at[..depth].iter().map(|x| x.1).sum();
                (md::hang(&format!("{}{mark}", " ".repeat(pad)), &text), true)
            }
        };
        if text.trim().is_empty() { continue }
        if !out.is_empty() { out += if item && before { "\n" } else { "\n\n" } }
        out += &text;
        before = item;
    }
    out
}

// ---- Word ----

struct Word<'z> {
    zip: &'z mut Zip,
    doc: Doc,
    links: HashMap<String, (String, bool)>,
    /// Kiểu đoạn → cấp tiêu đề.
    heads: HashMap<String, usize>,
    /// (danh sách, mức) → có đánh số.
    ordered: HashMap<(String, usize), bool>,
    notes: HashMap<String, String>,
    used: Vec<String>,
}

pub fn word(bytes: Vec<u8>) -> Result<Doc> {
    let mut z = Zip::open(bytes)?;
    let main = "word/document.xml";
    let s = z.text(main).context("Không phải tài liệu Word")?;
    let d = xml(&s)?;
    let mut heads = HashMap::new();
    if let Some(s) = z.text("word/styles.xml") && let Ok(d) = xml(&s) {
        for st in d.root_element().children().filter(|n| is(*n, "style")) {
            let name = child(st, "name").and_then(|n| attr(n, "val")).unwrap_or("").to_lowercase();
            let level = child(st, "pPr").and_then(|p| child(p, "outlineLvl")).and_then(|n| attr(n, "val")?.parse::<usize>().ok()).map(|l| l + 1);
            let level = if name == "title" { Some(1) } else { name.strip_prefix("heading ").and_then(|n| n.parse().ok()).or(level) };
            if let (Some(id), Some(l)) = (attr(st, "styleId"), level.filter(|l| *l < 7)) { heads.insert(id.to_string(), l); }
        }
    }
    let mut ordered = HashMap::new();
    if let Some(s) = z.text("word/numbering.xml") && let Ok(d) = xml(&s) {
        let root = d.root_element();
        for n in root.children().filter(|n| is(*n, "num")) {
            let (Some(id), Some(kind)) = (attr(n, "numId"), child(n, "abstractNumId").and_then(|a| attr(a, "val"))) else { continue };
            for l in root.children().filter(|a| is(*a, "abstractNum") && attr(*a, "abstractNumId") == Some(kind)).flat_map(|a| a.children().filter(|l| is(*l, "lvl"))) {
                let f = child(l, "numFmt").and_then(|f| attr(f, "val"));
                ordered.insert((id.to_string(), attr(l, "ilvl").and_then(|l| l.parse().ok()).unwrap_or(0)), !matches!(f, Some("bullet" | "none") | None));
            }
        }
    }
    let links = relations(&mut z, main);
    let foot = z.text("word/footnotes.xml");
    let mut w = Word { zip: &mut z, doc: Doc::default(), links, heads, ordered, notes: HashMap::new(), used: vec![] };
    if let Some(s) = &foot && let Ok(d) = xml(s) {
        for n in d.root_element().children().filter(|n| is(*n, "footnote")) {
            let t = blocks(w.body(n, 0));
            if let Some(id) = attr(n, "id") { w.notes.insert(id.into(), t.trim().replace("\n\n", " ")); }
        }
    }
    let body = child(d.root_element(), "body").context("Tài liệu bị hỏng")?;
    let mut out = blocks(w.body(body, 0));
    for (i, id) in w.used.iter().enumerate() { out += &format!("\n\n[^{}]: {}", i + 1, w.notes.get(id).map_or("", String::as_str)) }
    w.doc.body = Body::Markdown(out);
    Ok(w.doc)
}

impl Word<'_> {
    fn body(&mut self, n: Node, deep: usize) -> Vec<Block> {
        let mut out = vec![];
        if deep > DEEP { return out }
        for c in n.children() {
            match c.tag_name().name() {
                "p" => out.push(self.paragraph(c, deep)),
                "tbl" => {
                    let mut rows = vec![];
                    for r in c.children().filter(|r| is(*r, "tr")) {
                        let mut row = vec![];
                        for cell in r.children().filter(|x| is(*x, "tc")) {
                            let t = blocks(self.body(cell, deep + 1));
                            let span = child(cell, "tcPr").and_then(|p| child(p, "gridSpan")).and_then(|g| attr(g, "val")?.parse::<usize>().ok()).unwrap_or(1);
                            row.push(t.replace("\n\n", " "));
                            row.extend((1..span.min(64)).map(|_| String::new()));
                        }
                        rows.push(row);
                    }
                    out.push(Block::Text(md::table(&rows, "")));
                }
                "sdt" | "sdtContent" | "ins" | "smartTag" | "customXml" => out.extend(self.body(c, deep + 1)),
                _ => {}
            }
        }
        out
    }

    fn paragraph(&mut self, p: Node, deep: usize) -> Block {
        let style = child(p, "pPr");
        let mut l = Line::default();
        self.runs(p, &Mark::default(), &mut l, deep);
        let text = l.end();
        let id = style.and_then(|s| child(s, "pStyle")).and_then(|s| attr(s, "val"));
        if let Some(h) = id.and_then(|i| self.heads.get(i)) {
            let t = text.replace("\\\n", " ").replace("**", "");
            return Block::Text(if t.trim().is_empty() { String::new() } else { format!("{} {}", "#".repeat(*h), t.trim()) });
        }
        if let Some(n) = style.and_then(|s| child(s, "numPr")) {
            let get = |k: &str| child(n, k).and_then(|x| attr(x, "val"));
            let (id, depth) = (get("numId").unwrap_or("0"), get("ilvl").and_then(|l| l.parse().ok()).unwrap_or(0));
            if id != "0" {
                let ordered = self.ordered.get(&(id.to_string(), depth)).copied().unwrap_or(false);
                return Block::Item { depth, ordered, text: md::para(&text) };
            }
        }
        Block::Text(if text.starts_with("$$") { text } else { md::para(&text) })
    }

    fn runs(&mut self, n: Node, m: &Mark, l: &mut Line, deep: usize) {
        if deep > DEEP { return }
        for c in n.children() {
            match c.tag_name().name() {
                "r" => {
                    let mut m = m.clone();
                    if let Some(p) = child(c, "rPr") {
                        let on = |k: &str| child(p, k).is_some_and(|x| !matches!(attr(x, "val"), Some("0" | "false" | "none")));
                        (m.bold, m.italic, m.strike) = (on("b"), on("i"), on("strike"));
                        m.up = match child(p, "vertAlign").and_then(|v| attr(v, "val")) { Some("superscript") => 1, Some("subscript") => -1, _ => 0 };
                    }
                    self.run(c, &m, l, deep + 1);
                }
                "hyperlink" => {
                    let to = c.attributes().find(|a| a.name() == "id").and_then(|a| self.links.get(a.value())).filter(|x| x.1).map(|x| x.0.clone());
                    self.runs(c, &Mark { link: to, ..m.clone() }, l, deep + 1);
                }
                "oMath" => { let t = formula(c, 0); if !t.trim().is_empty() { l.raw(&format!("${}$", t.trim())) } }
                "oMathPara" => for f in c.children().filter(|f| is(*f, "oMath")) { let t = formula(f, 0); l.raw(&format!("$${}$$", t.trim())) },
                "ins" | "smartTag" | "sdt" | "sdtContent" | "fldSimple" | "customXml" => self.runs(c, m, l, deep + 1),
                _ => {}
            }
        }
    }

    fn run(&mut self, r: Node, m: &Mark, l: &mut Line, deep: usize) {
        for c in r.children() {
            match c.tag_name().name() {
                "t" => l.put(m, c.text().unwrap_or("")),
                "tab" => l.put(m, " "),
                "br" | "cr" if attr(c, "type").is_none() => l.put(m, "\n"),
                "noBreakHyphen" => l.put(m, "-"),
                "footnoteReference" => if let Some(id) = attr(c, "id") {
                    self.used.push(id.into());
                    l.raw(&format!("[^{}]", self.used.len()));
                },
                "drawing" | "pict" | "object" | "AlternateContent" => {
                    // AlternateContent chứa cùng một hình hai lần.
                    let c = child(c, "Choice").unwrap_or(c);
                    let hit = c.descendants().find_map(|b| match b.tag_name().name() { "blip" => attr(b, "embed"), "imagedata" => attr(b, "id"), _ => None });
                    if let Some((to, false)) = hit.and_then(|h| self.links.get(h)).cloned() {
                        self.zip.image(&to, &mut self.doc);
                        l.raw(&format!("![](<{to}>)"));
                    } else if deep < DEEP && let Some(t) = c.descendants().find(|t| is(*t, "txbxContent")) {
                        let t = blocks(self.body(t, deep + 1)).replace("\n\n", " ");
                        l.raw(&t);
                    }
                }
                _ => {}
            }
        }
    }
}

/// Công thức của Word thành LaTeX.
fn formula(n: Node, deep: usize) -> String {
    if deep > DEEP { return String::new() }
    let all = |n: Node| n.children().map(|c| formula(c, deep + 1)).collect::<String>();
    let part = |k: &str| child(n, k).map(all).unwrap_or_default();
    let set = |p: &str, k: &str| child(n, p).and_then(|p| child(p, k)).and_then(|c| attr(c, "val"));
    match n.tag_name().name() {
        "t" => n.text().unwrap_or("").chars().map(|c| match c { '\\' => "\\backslash ".into(), '{' | '}' | '%' | '#' | '&' | '$' | '_' => format!("\\{c}"), c => c.to_string() }).collect(),
        "f" => format!("\\frac{{{}}}{{{}}}", part("num"), part("den")),
        "sSup" => format!("{{{}}}^{{{}}}", part("e"), part("sup")),
        "sSub" => format!("{{{}}}_{{{}}}", part("e"), part("sub")),
        "sSubSup" => format!("{{{}}}_{{{}}}^{{{}}}", part("e"), part("sub"), part("sup")),
        "rad" => { let d = part("deg"); if d.is_empty() { format!("\\sqrt{{{}}}", part("e")) } else { format!("\\sqrt[{d}]{{{}}}", part("e")) } }
        "nary" => {
            let op = match set("naryPr", "chr") { Some("∑") => "\\sum", Some("∏") => "\\prod", Some("∬") => "\\iint", Some("∮") => "\\oint", Some("⋃") => "\\bigcup", Some("⋂") => "\\bigcap", _ => "\\int" };
            let (a, b) = (part("sub"), part("sup"));
            format!("{op}{}{} {}", if a.is_empty() { a } else { format!("_{{{a}}}") }, if b.is_empty() { b } else { format!("^{{{b}}}") }, part("e"))
        }
        "d" => {
            let side = |v: Option<&str>, d: &str| match v { Some("{") => "\\{".into(), Some("}") => "\\}".into(), Some("") => ".".into(), v => v.unwrap_or(d).to_string() };
            let inner: Vec<_> = n.children().filter(|c| is(*c, "e")).map(all).collect();
            format!("\\left{}{}\\right{}", side(set("dPr", "begChr"), "("), inner.join(","), side(set("dPr", "endChr"), ")"))
        }
        "m" => format!("\\begin{{matrix}}{}\\end{{matrix}}", n.children().filter(|r| is(*r, "mr")).map(|r| r.children().filter(|e| is(*e, "e")).map(all).collect::<Vec<_>>().join("&")).collect::<Vec<_>>().join("\\\\")),
        "func" => { let f = part("fName"); format!("{} {}", if ["sin", "cos", "tan", "log", "ln", "lim", "max", "min", "exp"].contains(&f.trim()) { format!("\\{}", f.trim()) } else { f }, part("e")) }
        "limLow" => format!("\\underset{{{}}}{{{}}}", part("lim"), part("e")),
        "acc" => format!("\\hat{{{}}}", part("e")),
        "bar" => format!("\\overline{{{}}}", part("e")),
        k if k.ends_with("Pr") => String::new(),
        _ => all(n),
    }
}

// ---- PowerPoint ----

pub fn slides(bytes: Vec<u8>) -> Result<Doc> {
    let mut z = Zip::open(bytes)?;
    let main = "ppt/presentation.xml";
    let s = z.text(main).context("Không phải tài liệu PowerPoint")?;
    let d = xml(&s)?;
    let rel = relations(&mut z, main);
    let ids: Vec<_> = d.descendants().filter(|n| is(*n, "sldId")).filter_map(|n| n.attributes().find(|a| a.name() == "id" && a.namespace().is_some())).filter_map(|a| rel.get(a.value())).map(|r| r.0.clone()).collect();
    let (mut doc, mut out) = (Doc::default(), vec![]);
    for (i, part) in ids.iter().enumerate() {
        let Some(s) = z.text(part) else { continue };
        let Ok(d) = xml(&s) else { continue };
        let links = relations(&mut z, part);
        let (mut title, mut list) = (String::new(), vec![]);
        for n in d.descendants() {
            match n.tag_name().name() {
                "sp" => {
                    let kind = n.descendants().find(|x| is(*x, "ph")).map(|x| attr(x, "type").unwrap_or("body"));
                    if matches!(kind, Some("sldNum" | "dt" | "ftr")) { continue }
                    let Some(t) = child(n, "txBody") else { continue };
                    if matches!(kind, Some("title" | "ctrTitle")) && title.is_empty() {
                        title = drawn(t, &links).into_iter().map(|x| x.1).collect::<Vec<_>>().join(" ");
                        continue;
                    }
                    for (depth, text) in drawn(t, &links) {
                        list.push(if kind == Some("body") { Block::Item { depth, ordered: false, text } } else { Block::Text(md::para(&text)) });
                    }
                    // Ngăn hai khung chữ để chúng không dính thành một danh sách.
                    list.push(Block::Text(String::new()));
                }
                "tbl" => {
                    let rows: Vec<Vec<_>> = n.children().filter(|r| is(*r, "tr")).map(|r| r.children().filter(|c| is(*c, "tc")).map(|c| child(c, "txBody").map(|t| drawn(t, &links).into_iter().map(|x| x.1).collect::<Vec<_>>().join(" ")).unwrap_or_default()).collect()).collect();
                    list.push(Block::Text(md::table(&rows, "")));
                }
                "pic" => if let Some((to, false)) = n.descendants().find(|b| is(*b, "blip")).and_then(|b| attr(b, "embed")).and_then(|h| links.get(h)) {
                    z.image(to, &mut doc);
                    list.push(Block::Text(format!("![](<{to}>)")));
                },
                _ => {}
            }
        }
        if i > 0 { out.push("---".into()) }
        out.push(format!("## {}{}{}", i + 1, if title.is_empty() { "" } else { ". " }, title.replace("\\\n", " ")));
        out.push(blocks(list));
        // Ghi chú của người nói.
        if let Some((n, _)) = links.values().find(|x| x.0.contains("notesSlide")) && let Some(s) = z.text(n) && let Ok(d) = xml(&s) {
            let t: Vec<_> = d.descendants().filter(|n| is(*n, "sp") && n.descendants().any(|x| is(x, "ph") && attr(x, "type") == Some("body"))).filter_map(|n| child(n, "txBody")).flat_map(|t| drawn(t, &links)).map(|x| x.1).collect();
            if !t.is_empty() { out.push(md::quote(&t.join("\n\n"))) }
        }
    }
    doc.body = Body::Markdown(out.join("\n\n"));
    Ok(doc)
}

/// Các đoạn trong một khung chữ, kèm mức lùi.
fn drawn(t: Node, links: &HashMap<String, (String, bool)>) -> Vec<(usize, String)> {
    t.children().filter(|p| is(*p, "p")).filter_map(|p| {
        let depth = child(p, "pPr").and_then(|x| attr(x, "lvl")?.parse().ok()).unwrap_or(0);
        let mut l = Line::default();
        for r in p.children() {
            match r.tag_name().name() {
                "r" | "fld" => {
                    let x = child(r, "rPr");
                    let on = |k: &str| x.and_then(|x| attr(x, k)) == Some("1");
                    let link = x.and_then(|x| child(x, "hlinkClick")).and_then(|h| links.get(attr(h, "id")?)).filter(|x| x.1).map(|x| x.0.clone());
                    l.put(&Mark { bold: on("b"), italic: on("i"), link, ..Mark::default() }, child(r, "t").and_then(|t| t.text()).unwrap_or(""));
                }
                "br" => l.put(&Mark::default(), "\n"),
                _ => {}
            }
        }
        let s = l.end();
        (!s.trim().is_empty()).then_some((depth, s))
    }).collect()
}

// ---- OpenDocument ----

struct Open<'z> {
    zip: &'z mut Zip,
    doc: Doc,
    styles: HashMap<String, Mark>,
    ordered: HashMap<String, bool>,
    feet: Vec<String>,
}

pub fn open_document(bytes: Vec<u8>) -> Result<Doc> {
    let mut z = Zip::open(bytes)?;
    let s = z.text("content.xml").context("Không phải tài liệu OpenDocument")?;
    let d = xml(&s)?;
    let (mut styles, mut ordered) = (HashMap::new(), HashMap::new());
    for st in d.descendants() {
        let Some(name) = attr(st, "name") else { continue };
        if is(st, "list-style") { ordered.insert(name.to_string(), child(st, "list-level-style-number").is_some()); }
        if is(st, "style") && let Some(p) = child(st, "text-properties") {
            let up = attr(p, "text-position").map_or(0, |v| if v.starts_with("super") { 1 } else if v.starts_with("sub") { -1 } else { 0 });
            styles.insert(name.to_string(), Mark { bold: attr(p, "font-weight") == Some("bold"), italic: attr(p, "font-style") == Some("italic"), strike: attr(p, "text-line-through-style").is_some_and(|v| v != "none"), up, link: None });
        }
    }
    let mut o = Open { zip: &mut z, doc: Doc::default(), styles, ordered, feet: vec![] };
    let body = d.descendants().find(|n| is(*n, "body")).context("Tài liệu bị hỏng")?;
    let mut list = vec![];
    for part in body.children() { o.body(part, &mut list, 0) }
    let mut out = blocks(list);
    for (i, f) in o.feet.iter().enumerate() { out += &format!("\n\n[^{}]: {f}", i + 1) }
    o.doc.body = Body::Markdown(out);
    Ok(o.doc)
}

impl Open<'_> {
    fn body(&mut self, n: Node, out: &mut Vec<Block>, deep: usize) {
        if deep > DEEP { return }
        for c in n.children() {
            match c.tag_name().name() {
                "h" => { let t = self.line(c).replace("\\\n", " "); if !t.trim().is_empty() { out.push(Block::Text(format!("{} {t}", "#".repeat(attr(c, "outline-level").and_then(|l| l.parse().ok()).unwrap_or(1usize).clamp(1, 6))))) } }
                "p" => { let t = self.line(c); out.push(Block::Text(md::para(&t))) }
                "list" => { let o = attr(c, "style-name").and_then(|s| self.ordered.get(s)).copied().unwrap_or(false); self.list(c, o, 0, out, deep + 1) }
                "table" => {
                    let mut rows = vec![];
                    for r in c.descendants().filter(|r| is(*r, "table-row")) {
                        let mut row = vec![];
                        for x in r.children().filter(|x| is(*x, "table-cell") || is(*x, "covered-table-cell")) {
                            let mut inner = vec![];
                            self.body(x, &mut inner, deep + 1);
                            row.push(blocks(inner).replace("\n\n", " "));
                        }
                        rows.push(row);
                    }
                    out.push(Block::Text(md::table(&rows, "")));
                }
                "page" => { if !out.is_empty() { out.push(Block::Text("---".into())) } self.body(c, out, deep + 1) }
                "frame" => { let t = self.picture(c); if t.is_empty() { self.body(c, out, deep + 1) } else { out.push(Block::Text(t)) } }
                "tracked-changes" | "forms" | "sequence-decls" | "notes" => {}
                _ => self.body(c, out, deep + 1),
            }
        }
    }

    fn list(&mut self, n: Node, ordered: bool, depth: usize, out: &mut Vec<Block>, deep: usize) {
        if deep > DEEP { return }
        for item in n.children().filter(|i| is(*i, "list-item") || is(*i, "list-header")) {
            for c in item.children() {
                match c.tag_name().name() {
                    "p" | "h" => { let text = self.line(c); out.push(Block::Item { depth, ordered, text: md::para(&text) }) }
                    "list" => { let o = attr(c, "style-name").and_then(|s| self.ordered.get(s)).copied().unwrap_or(ordered); self.list(c, o, depth + 1, out, deep + 1) }
                    _ => {}
                }
            }
        }
    }

    fn picture(&mut self, frame: Node) -> String {
        let Some(to) = child(frame, "image").and_then(|i| attr(i, "href")).map(|h| h.trim_start_matches("./").to_string()) else { return String::new() };
        self.zip.image(&to, &mut self.doc);
        format!("![](<{to}>)")
    }

    fn line(&mut self, n: Node) -> String {
        let mut l = Line::default();
        self.runs(n, &Mark::default(), &mut l, 0);
        l.end()
    }

    fn runs(&mut self, n: Node, m: &Mark, l: &mut Line, deep: usize) {
        if deep > DEEP { return }
        for c in n.children() {
            if c.is_text() { l.put(m, &c.text().unwrap_or("").replace(['\n', '\r', '\t'], " ")); continue }
            match c.tag_name().name() {
                "s" => l.put(m, " "),
                "tab" => l.put(m, " "),
                "line-break" => l.put(m, "\n"),
                "span" => {
                    let s = attr(c, "style-name").and_then(|s| self.styles.get(s)).cloned().unwrap_or_default();
                    let m = Mark { bold: m.bold || s.bold, italic: m.italic || s.italic, strike: m.strike || s.strike, up: if s.up != 0 { s.up } else { m.up }, link: m.link.clone() };
                    self.runs(c, &m, l, deep + 1);
                }
                "a" => { let link = attr(c, "href").filter(|h| h.contains(':')).map(Into::into); self.runs(c, &Mark { link, ..m.clone() }, l, deep + 1) }
                "frame" => { let t = self.picture(c); l.raw(&t) }
                "note" => {
                    let t = c.descendants().filter(|x| is(*x, "note-body")).flat_map(|b| b.children()).filter(|p| is(*p, "p")).map(|p| self.line(p)).collect::<Vec<_>>().join(" ");
                    self.feet.push(t);
                    l.raw(&format!("[^{}]", self.feet.len()));
                }
                "annotation" | "annotation-end" | "bookmark" => {}
                _ => self.runs(c, m, l, deep + 1),
            }
        }
    }
}

// ---- EPUB ----

pub fn book(bytes: Vec<u8>) -> Result<Doc> {
    let mut z = Zip::open(bytes)?;
    let s = z.text("META-INF/container.xml").context("Không phải sách EPUB")?;
    let main = xml(&s)?.descendants().find(|n| is(*n, "rootfile")).and_then(|n| attr(n, "full-path")).context("Sách EPUB bị hỏng")?.to_string();
    let s = z.text(&main).context("Sách EPUB bị hỏng")?;
    let d = xml(&s)?;
    let items: HashMap<_, _> = d.descendants().filter(|n| is(*n, "item")).filter_map(|n| Some((attr(n, "id")?, join(&main, &unescape(attr(n, "href")?))))).collect();
    let (mut doc, mut out) = (Doc::default(), String::new());
    if z.0.by_name("META-INF/encryption.xml").is_ok() { doc.notes.push("Sách này có phần được mã hoá, có thể không đọc được hết.".into()) }
    for part in d.descendants().filter(|n| is(*n, "itemref")).filter_map(|n| items.get(attr(n, "idref")?)) {
        let Some(s) = z.text(part) else { continue };
        let from = s.find("<body").and_then(|i| s[i..].find('>').map(|k| i + k + 1)).unwrap_or(0);
        let body = &s[from..s.rfind("</body>").filter(|e| *e > from).unwrap_or(s.len())];
        // Đổi địa chỉ ảnh sang tên trong gói.
        let mut rest = body;
        if !out.is_empty() { out += "<hr>" }
        while let Some(i) = [" src=", " xlink:href=", " href="].iter().filter_map(|k| rest.find(k).map(|i| i + k.len())).min() {
            out += &rest[..i];
            rest = &rest[i..];
            let Some(q) = rest.chars().next().filter(|q| "\"'".contains(*q)) else { continue };
            let Some(e) = rest[1..].find(q) else { continue };
            let to = &rest[1..1 + e];
            let name = join(part, &unescape(to));
            if ["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp"].iter().any(|x| name.to_lowercase().ends_with(&format!(".{x}"))) {
                z.image(&name, &mut doc);
                out += &format!("{q}{name}{q}");
            } else {
                out += &rest[..e + 2];
            }
            rest = &rest[e + 2..];
        }
        out += rest;
    }
    doc.body = Body::Html(out);
    Ok(doc)
}

/// `%20` trong địa chỉ thành ký tự thật.
pub fn unescape(s: &str) -> String {
    let (b, mut out, mut i) = (s.as_bytes(), vec![], 0);
    while i < b.len() {
        match b.get(i + 1..i + 3).filter(|_| b[i] == b'%').and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()) {
            Some(v) => { out.push(v); i += 3 }
            None => { out.push(b[i]); i += 1 }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn pack(files: &[(&str, &str)]) -> Vec<u8> {
        let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
        for (n, s) in files {
            z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
            z.write_all(s.as_bytes()).unwrap();
        }
        z.finish().unwrap().into_inner()
    }

    fn markdown(d: &Doc) -> &str {
        match &d.body { Body::Markdown(m) | Body::Html(m) => m, _ => panic!() }
    }

    const REL: &str = r#"<Relationships xmlns="r"><Relationship Id="r1" Target="media/a.png"/><Relationship Id="r2" Target="https://a.b/c" TargetMode="External"/><Relationship Id="s1" Target="slides/slide1.xml"/></Relationships>"#;

    #[test]
    fn reads_word() {
        let d = word(pack(&[
            ("word/document.xml", r#"<w:document xmlns:w="w" xmlns:r="r" xmlns:m="m" xmlns:a="a"><w:body>
<w:p><w:pPr><w:pStyle w:val="H1"/></w:pPr><w:r><w:t>Mở đầu</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">Chữ </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>đậ</w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>m</w:t></w:r><w:del><w:r><w:t>bỏ</w:t></w:r></w:del><w:r><w:t xml:space="preserve"> </w:t></w:r><w:hyperlink r:id="r2"><w:r><w:t>link</w:t></w:r></w:hyperlink><w:r><w:footnoteReference w:id="2"/></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>một</w:t></w:r></w:p>
<w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="1"/></w:numPr></w:pPr><w:r><w:t>con</w:t></w:r></w:p>
<w:tbl><w:tr><w:tc><w:p><w:r><w:t>a|b</w:t></w:r></w:p></w:tc><w:tc><w:p/></w:tc></w:tr></w:tbl>
<w:p><m:oMath><m:f><m:num><m:r><m:t>1</m:t></m:r></m:num><m:den><m:r><m:t>x</m:t></m:r></m:den></m:f></m:oMath><w:r><w:drawing><a:blip r:embed="r1"/></w:drawing></w:r></w:p>
</w:body></w:document>"#),
            ("word/styles.xml", r#"<w:styles xmlns:w="w"><w:style w:styleId="H1"><w:name w:val="heading 1"/></w:style></w:styles>"#),
            ("word/numbering.xml", r#"<w:numbering xmlns:w="w"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl><w:lvl w:ilvl="1"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num></w:numbering>"#),
            ("word/footnotes.xml", r#"<w:footnotes xmlns:w="w"><w:footnote w:id="2"><w:p><w:r><w:t>chú</w:t></w:r></w:p></w:footnote></w:footnotes>"#),
            ("word/_rels/document.xml.rels", REL), ("word/media/a.png", "ảnh"),
        ])).unwrap();
        assert_eq!(markdown(&d), "# Mở đầu\n\nChữ **đậm** [link](<https://a.b/c>)[^1]\n\n1. một\n   - con\n\n| a\\|b |  |\n| --- | --- |\n\n$\\frac{1}{x}$![](<word/media/a.png>)\n\n[^1]: chú");
        assert!(d.images.contains_key("word/media/a.png"));
    }

    #[test]
    fn reads_slides() {
        let d = slides(pack(&[
            ("ppt/presentation.xml", r#"<p:p xmlns:p="p" xmlns:r="r"><p:sldId id="256" r:id="s1"/></p:p>"#), ("ppt/_rels/presentation.xml.rels", REL),
            ("ppt/slides/slide1.xml", r#"<p:sld xmlns:p="p" xmlns:a="a"><p:sp><p:nvPr><p:ph type="title"/></p:nvPr><p:txBody><a:p><a:r><a:t>Tựa</a:t></a:r></a:p></p:txBody></p:sp><p:sp><p:nvPr><p:ph idx="1"/></p:nvPr><p:txBody><a:p><a:r><a:rPr b="1"/><a:t>ý</a:t></a:r></a:p><a:p><a:pPr lvl="1"/><a:r><a:t>con</a:t></a:r></a:p></p:txBody></p:sp></p:sld>"#),
        ])).unwrap();
        assert_eq!(markdown(&d), "## 1. Tựa\n\n- **ý**\n  - con");
    }

    #[test]
    fn reads_open_document_and_epub() {
        let d = open_document(pack(&[("content.xml", r#"<o:c xmlns:o="o" xmlns:t="t" xmlns:s="s" xmlns:f="f" xmlns:b="b"><s:style s:name="B"><s:text-properties f:font-weight="bold"/></s:style><o:body><o:text><t:h t:outline-level="2">Đề</t:h><t:p>a <t:span t:style-name="B">b</t:span></t:p><t:list><t:list-item><t:p>x</t:p></t:list-item></t:list><b:table><b:table-row><b:table-cell><t:p>1</t:p></b:table-cell></b:table-row></b:table></o:text></o:body></o:c>"#)])).unwrap();
        assert_eq!(markdown(&d), "## Đề\n\na **b**\n\n- x\n\n| 1 |\n| --- |");
        let d = book(pack(&[
            ("META-INF/container.xml", r#"<c><rootfile full-path="O/b.opf"/></c>"#), ("O/b.opf", r#"<p><item id="a" href="t/1.xhtml"/><itemref idref="a"/></p>"#),
            ("O/t/1.xhtml", r#"<!DOCTYPE html><html><body class="x"><p>Chương</p><img alt="" src="../i/%61.png"/><a href="2.xhtml">x</a></body></html>"#), ("O/i/a.png", "ảnh"),
        ])).unwrap();
        assert_eq!(markdown(&d), r#"<p>Chương</p><img alt="" src="O/i/a.png"/><a href="2.xhtml">x</a>"#);
        assert!(d.images.contains_key("O/i/a.png"));
    }

    #[test]
    fn refuses_broken_files() {
        for f in [word, slides, open_document, book] {
            assert!(f(vec![1, 2]).is_err() && f(pack(&[("x", "y")])).is_err());
        }
        assert_eq!([join("a/b/c.x", "../d.png"), join("a", "/b"), join("a", "../../b")], ["a/d.png", "b", "b"]);
    }
}
