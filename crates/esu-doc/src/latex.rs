//! LaTeX thành Markdown để đọc ngay trong editor. Đây là bản đọc nhanh, không phải bản dàn trang:
//! lệnh lạ thì bỏ tên lệnh và giữ phần chữ bên trong.
use crate::{Doc, md};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use unicode_normalization::UnicodeNormalization as _;

/// Chỗ chờ số của `\ref`, `\cite` và danh mục tài liệu; điền sau khi đọc hết file.
const OPEN: char = '\u{e000}';
const CLOSE: char = '\u{e001}';

const VERBATIM: [&str; 6] = ["verbatim", "Verbatim", "lstlisting", "minted", "alltt", "comment"];
const MATH: [&str; 11] = ["equation", "align", "gather", "multline", "eqnarray", "alignat", "flalign", "displaymath", "math", "dmath", "IEEEeqnarray"];

#[derive(Clone)]
struct Macro {
    args: usize,
    first: Option<String>,
    body: String,
}

struct Tex<'a> {
    dir: &'a Path,
    doc: Doc,
    macros: HashMap<String, Macro>,
    counts: HashMap<String, u32>,
    /// Tên môi trường định lý: (tên hiện ra, bộ đếm).
    theorems: HashMap<String, (String, String)>,
    /// Mục vừa đánh số, là thứ `\label` kế tiếp trỏ tới.
    here: (&'static str, String),
    labels: HashMap<String, (&'static str, String)>,
    feet: Vec<String>,
    cites: Vec<String>,
    bib: HashMap<String, String>,
    title: [String; 3],
    folders: Vec<String>,
    titled: bool,
    book: bool,
    appendix: bool,
    vi: bool,
    in_table: bool,
    in_sub: bool,
    depth: usize,
    /// Chặn macro tự gọi chính nó.
    fuel: usize,
    missing: BTreeSet<String>,
    drawings: usize,
}

/// Bỏ chú thích `%`, trừ trong môi trường in nguyên văn.
fn strip(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut raw: Option<String> = None;
    for l in s.lines() {
        if let Some(end) = &raw {
            if l.contains(end.as_str()) { raw = None }
            out += l;
            out.push('\n');
            continue;
        }
        let (b, mut cut) = (l.as_bytes(), None);
        let mut i = 0;
        while i < b.len() {
            match b[i] { b'\\' => i += 1, b'%' => { cut = Some(i); break } _ => {} }
            i += 1;
        }
        let kept = cut.map_or(l, |i| &l[..i]);
        if let Some(v) = VERBATIM.iter().find(|v| kept.contains(&format!("\\begin{{{v}}}")) && !kept.contains(&format!("\\end{{{v}}}"))) {
            raw = Some(format!("\\end{{{v}}}"));
        }
        // Dòng chỉ có chú thích không tạo dòng trống, vì dòng trống là hết đoạn.
        if cut.is_some() && kept.trim().is_empty() { continue }
        out += kept;
        out.push('\n');
    }
    out
}

fn space(s: &str, mut i: usize) -> usize {
    while s[i..].starts_with([' ', '\t', '\n', '\r']) { i += 1 }
    i
}

/// Vị trí của `close` khớp với dấu mở ngay trước `i`.
fn closing(s: &str, i: usize, close: u8) -> Option<usize> {
    let (b, mut i, mut depth) = (s.as_bytes(), i, 0usize);
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            x if x == close && depth == 0 => return Some(i),
            b'{' => depth += 1,
            b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        i += 1;
    }
    None
}

/// Tham số kế tiếp: `{…}`, một lệnh, hoặc một ký tự.
fn arg(s: &str, i: usize) -> (&str, usize) {
    let i = space(s, i);
    let rest = &s[i..];
    if rest.starts_with('{') {
        return match closing(s, i + 1, b'}') { Some(e) => (&s[i + 1..e], e + 1), None => (&s[i + 1..], s.len()) };
    }
    if rest.starts_with('\\') {
        let (_, e) = command(s, i);
        return (&s[i..e], e);
    }
    let n = rest.chars().next().map_or(0, char::len_utf8);
    (&s[i..i + n], i + n)
}

fn option(s: &str, i: usize) -> (Option<&str>, usize) {
    let j = i + s[i..].len() - s[i..].trim_start_matches([' ', '\t']).len();
    if s[j..].starts_with('[') && let Some(e) = closing(s, j + 1, b']') {
        return (Some(&s[j + 1..e]), e + 1);
    }
    (None, i)
}

/// Tên lệnh bắt đầu tại `\` ở `i`, và vị trí sau nó.
fn command(s: &str, i: usize) -> (&str, usize) {
    let rest = &s[i + 1..];
    let n = rest.bytes().take_while(|b| b.is_ascii_alphabetic() || *b == b'@').count();
    let n = if n > 0 { n } else { rest.chars().next().map_or(0, char::len_utf8) };
    (&rest[..n], i + 1 + n)
}

/// Phần thân và chỗ kết thúc của môi trường mở ngay trước `i`.
fn environment<'s>(s: &'s str, i: usize, name: &str) -> (&'s str, usize) {
    let (open, close) = (format!("\\begin{{{name}}}"), format!("\\end{{{name}}}"));
    let (mut at, mut depth) = (i, 0);
    while let Some(e) = s[at..].find(&close).map(|e| at + e) {
        let nested = if VERBATIM.contains(&name) { 0 } else { s[at..e].matches(&open).count() };
        depth += nested;
        at = e + close.len();
        if depth == 0 {
            return (&s[i..e], at);
        }
        depth -= 1;
    }
    (&s[i..], s.len())
}

/// Tách ở mức ngoài cùng, không tính trong `{}` và môi trường con.
fn split<'s>(s: &'s str, by: &str) -> Vec<&'s str> {
    let (b, mut out, mut from, mut i, mut depth) = (s.as_bytes(), vec![], 0, 0, 0i32);
    while i < b.len() {
        if depth <= 0 && s.is_char_boundary(i) && s[i..].starts_with(by) && (by != "\\item" || !b.get(i + 5).is_some_and(u8::is_ascii_alphabetic)) {
            out.push(&s[from..i]);
            i += by.len();
            if by == "\\\\" {
                if b.get(i) == Some(&b'*') { i += 1 }
                i = option(s, i).1;
            }
            from = i;
            continue;
        }
        match b[i] {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            b'\\' if s[i..].starts_with("\\begin{") => { depth += 1; i += 6; continue_brace(b, &mut i) }
            b'\\' if s[i..].starts_with("\\end{") => { depth -= 1; i += 4; continue_brace(b, &mut i) }
            b'\\' => i += 1,
            _ => {}
        }
        i += 1;
    }
    out.push(&s[from..]);
    out
}

fn continue_brace(b: &[u8], i: &mut usize) {
    while *i + 1 < b.len() && b[*i] != b'}' { *i += 1 }
}

/// Dấu phụ của `\'`, `\^`… dưới dạng ký tự ghép Unicode.
fn accent(c: &str) -> Option<char> {
    Some(match c {
        "'" => '\u{301}', "`" => '\u{300}', "^" => '\u{302}', "\"" => '\u{308}', "~" => '\u{303}', "=" => '\u{304}', "." => '\u{307}',
        "u" => '\u{306}', "v" => '\u{30c}', "H" => '\u{30b}', "c" => '\u{327}', "k" => '\u{328}', "r" => '\u{30a}', "b" => '\u{331}', "d" => '\u{323}', "h" => '\u{309}',
        _ => return None,
    })
}

fn symbol(c: &str) -> Option<&'static str> {
    Some(match c {
        "ldots" | "dots" | "textellipsis" => "…", "LaTeX" => "LaTeX", "LaTeXe" => "LaTeX2ε", "TeX" => "TeX", "XeLaTeX" => "XeLaTeX", "BibTeX" => "BibTeX",
        "textbackslash" => "\\\\", "textasciitilde" => "\\~", "textasciicircum" => "^", "textbar" => "\\|", "textless" => "\\<", "textgreater" => "\\>", "textunderscore" => "\\_",
        "textendash" => "–", "textemdash" => "—", "textquoteleft" => "‘", "textquoteright" => "’", "textquotedblleft" => "“", "textquotedblright" => "”",
        "textbullet" => "•", "textdegree" => "°", "texttimes" => "×", "textpm" => "±", "texttrademark" => "™", "textregistered" => "®", "copyright" | "textcopyright" => "©",
        "S" => "§", "P" => "¶", "dag" => "†", "ddag" => "‡", "pounds" => "£", "euro" | "texteuro" => "€", "dong" | "textdong" => "₫",
        "ss" => "ß", "ae" => "æ", "AE" => "Æ", "oe" => "œ", "OE" => "Œ", "aa" => "å", "AA" => "Å", "o" => "ø", "O" => "Ø", "l" => "ł", "L" => "Ł", "dj" => "đ", "DJ" => "Đ", "i" => "i", "j" => "j",
        "ohorn" => "ơ", "OHORN" => "Ơ", "uhorn" => "ư", "UHORN" => "Ư", "abreve" => "ă", "ABREVE" => "Ă", "acircumflex" => "â", "ACIRCUMFLEX" => "Â", "ecircumflex" => "ê", "ECIRCUMFLEX" => "Ê", "ocircumflex" => "ô", "OCIRCUMFLEX" => "Ô",
        "quad" | "qquad" | " " | "," | ";" | ":" | "space" | "enspace" => " ", "&" => "\\&", "%" => "%", "$" => "\\$", "#" => "\\#", "_" => "\\_", "{" => "{", "}" => "}",
        "-" | "/" | "@" | "!" | "xspace" | "noindent" | "centering" | "par@" => "", "checkmark" => "✓", "qed" => "∎", "newline" => "\\\n",
        _ => return None,
    })
}

/// Lệnh chỉ chỉnh hình thức: số tham số bỏ đi cùng lệnh.
fn dropped(c: &str) -> Option<usize> {
    Some(match c {
        "vspace" | "hspace" | "color" | "textcolor" | "colorbox" | "scalebox" | "raisebox" | "parbox" | "usepackage" | "RequirePackage" | "hypersetup" | "geometry" | "pagestyle" | "thispagestyle"
        | "pagenumbering" | "phantom" | "hphantom" | "vphantom" | "index" | "bibliographystyle" | "lstset" | "tikzset" | "usetikzlibrary" | "pgfplotsset" | "newlength" | "newcounter" | "theoremstyle"
        | "selectlanguage" | "usetheme" | "usecolortheme" | "usefonttheme" | "cline" | "captionsetup" | "stepcounter" | "refstepcounter" | "includeonly" | "markright" | "vskip" | "hskip" | "linespread"
        | "setmainfont" | "setsansfont" | "setmonofont" | "setstretch" | "hyphenation" | "rowcolor" | "cellcolor" | "columncolor" | "makecell@" | "bibitem@" | "addbibresource@" | "institute" | "thanks" | "tag" => 1,
        "setlength" | "addtolength" | "setcounter" | "addtocounter" | "fontsize" | "rule" | "resizebox" | "markboth" | "PassOptionsToPackage" | "numberwithin" | "fcolorbox" | "lstdefinestyle" | "lstdefinelanguage" => 2,
        "definecolor" | "addcontentsline" | "newenvironment" | "renewenvironment" => 3,
        "titleformat" => 5,
        "titlespacing" => 4,
        _ => return None,
    })
}

#[derive(Default)]
struct Out {
    blocks: Vec<String>,
    line: String,
}

impl Out {
    fn flush(&mut self) {
        let p = md::para(&std::mem::take(&mut self.line));
        if !p.is_empty() { self.blocks.push(p) }
    }

    fn block(&mut self, s: impl Into<String>) {
        self.flush();
        let s = s.into();
        if !s.trim().is_empty() { self.blocks.push(s) }
    }

    /// Kết quả của một nhóm: một đoạn thì nối tiếp vào dòng, nhiều đoạn thì tách ra.
    fn join(&mut self, inner: Out) {
        if inner.blocks.is_empty() {
            self.line += &inner.line;
        } else {
            self.flush();
            self.blocks.extend(inner.blocks);
            self.line = inner.line;
        }
    }
}

impl Tex<'_> {
    fn name(&self, vi: &'static str, en: &'static str) -> &'static str {
        if self.vi { vi } else { en }
    }

    fn count(&mut self, k: &str) -> u32 {
        let n = self.counts.entry(k.into()).or_default();
        *n += 1;
        *n
    }

    fn inline(&mut self, s: &str) -> String {
        let mut o = self.walk(s);
        let last = std::mem::take(&mut o.line);
        o.blocks.push(last);
        o.blocks.retain(|b| !b.is_empty());
        o.blocks.join(" ")
    }

    fn full(&mut self, s: &str) -> Vec<String> {
        let mut o = self.walk(s);
        o.flush();
        o.blocks
    }

    fn read(&mut self, name: &str, ext: &str) -> Option<String> {
        let name = name.trim().trim_matches('"');
        let tries = [self.dir.join(name), self.dir.join(format!("{name}.{ext}"))];
        let found = tries.iter().find(|p| p.metadata().is_ok_and(|m| m.is_file() && m.len() < 4 << 20)).and_then(|p| std::fs::read(p).ok());
        if found.is_none() { self.missing.insert(name.into()); }
        found.map(|b| String::from_utf8_lossy(&b).into_owned())
    }

    /// Thay macro của người viết trong công thức; bộ dựng công thức không biết chúng.
    fn expand(&mut self, s: &str, depth: usize) -> String {
        let (mut out, mut i) = (String::with_capacity(s.len()), 0);
        while let Some(k) = s[i..].find('\\').map(|k| i + k) {
            out += &s[i..k];
            let (name, e) = command(s, k);
            i = e;
            if name == "ensuremath" || name == "xspace" { continue }
            match self.macros.get(name).cloned() {
                Some(m) if depth < 20 && self.fuel > m.body.len() => {
                    let (body, e) = self.apply(&m, s, e);
                    i = e;
                    let x = self.expand(&body, depth + 1);
                    // `\a b` không được dính thành `\ab`.
                    out += &x;
                    if s[i..].starts_with(|c: char| c.is_ascii_alphabetic()) { out.push(' ') }
                }
                _ => out += &s[k..e],
            }
        }
        out + &s[i..]
    }

    fn apply(&mut self, m: &Macro, s: &str, mut i: usize) -> (String, usize) {
        let mut args = vec![];
        if let Some(d) = &m.first {
            let (o, e) = option(s, i);
            args.push(o.unwrap_or(d).to_string());
            i = e;
        }
        while args.len() < m.args {
            let (a, e) = arg(s, i);
            args.push(a.into());
            i = e;
        }
        let mut body = m.body.clone();
        for (n, a) in args.iter().enumerate() { body = body.replace(&format!("#{}", n + 1), a) }
        self.fuel = self.fuel.saturating_sub(body.len() + 1);
        (body, i)
    }

    fn math(&mut self, s: &str) -> String {
        let mut x = self.expand(s, 0);
        if self.in_table { x = x.replace("\\|", "\\Vert ").replace('|', "\\vert ") }
        let x = x.split_whitespace().collect::<Vec<_>>().join(" ");
        if x.is_empty() { return x }
        let t = if x.contains('$') { "$$$" } else { "$" };
        format!("{t}{x}{t}")
    }

    fn display(&mut self, name: &str, body: &str) -> String {
        let (base, star) = (name.trim_end_matches('*'), name.ends_with('*') || matches!(name, "displaymath" | "math" | "["));
        let body = self.expand(body, 0);
        let body = if matches!(base, "alignat" | "IEEEeqnarray") { let i = option(&body, 0).1; body[arg(&body, i).1..].to_string() } else { body };
        let many = matches!(base, "align" | "gather" | "eqnarray" | "alignat" | "flalign" | "IEEEeqnarray");
        let rows = if many { split(&body, "\\\\") } else { vec![body.as_str()] };
        let mut out = vec![];
        for r in rows {
            let (mut r, mut keys) = (r.replace("\\allowdisplaybreaks", ""), vec![]);
            while let Some(i) = r.find("\\label") {
                let (k, e) = { let (k, e) = arg(&r, i + 6); (k.trim().to_string(), e) };
                r.replace_range(i..e, "");
                keys.push(k);
            }
            let bare = r.contains("\\nonumber") || r.contains("\\notag");
            let mut r = r.replace("\\nonumber", "").replace("\\notag", "");
            if r.trim().is_empty() { continue }
            let given = r.find("\\tag").map(|i| arg(&r, i + 4 + usize::from(r[i + 4..].starts_with('*'))).0.trim().to_string());
            if let Some(n) = given.or_else(|| (!star && !bare).then(|| {
                let n = self.count("equation").to_string();
                r = format!("{} \\tag{{{n}}}", r.trim());
                n
            })) {
                self.here = ("", n);
            }
            for k in keys { self.labels.insert(k, ("", self.here.1.clone())); }
            // eqnarray căn hai bên dấu bằng, align chỉ cần một mốc.
            if base == "eqnarray" && let [a, b, c] = split(&r, "&")[..] { r = format!("{a}&{b}{c}") }
            out.push(r.lines().filter(|l| !l.trim().is_empty()).collect::<Vec<_>>().join("\n"));
        }
        if out.is_empty() { return String::new() }
        let x = match base {
            "align" | "eqnarray" | "alignat" | "flalign" | "IEEEeqnarray" => format!("\\begin{{align*}}{}\\end{{align*}}", out.join("\\\\")),
            "gather" | "multline" => format!("\\begin{{gather*}}{}\\end{{gather*}}", out.join("\\\\")),
            _ => out.join("\n"),
        };
        format!("$$\n{}\n$$", x.trim())
    }

    fn picture(&mut self, name: &str) -> String {
        let name = name.trim().trim_matches('"');
        let mut dirs = vec![String::new()];
        dirs.extend(self.folders.iter().cloned());
        let found = dirs.iter().flat_map(|d| ["", ".png", ".jpg", ".jpeg", ".svg", ".pdf", ".webp", ".gif"].map(|e| format!("{d}{name}{e}"))).find(|p| self.dir.join(p).is_file());
        if found.is_none() { self.missing.insert(name.into()); }
        let name = found.unwrap_or_else(|| name.into());
        // Hình PDF được dựng thành ảnh, vì khung đọc chỉ nhận ảnh.
        if name.to_lowercase().ends_with(".pdf") && !self.doc.images.contains_key(&name) && let Ok(b) = crate::load(&self.dir.join(&name)).and_then(crate::pdf::first_page) {
            self.doc.images.insert(name.clone(), b);
        }
        name
    }

    fn tabular(&mut self, spec: &str, body: &str) -> String {
        let (mut align, mut depth) = (String::new(), 0);
        for c in spec.chars() {
            match c { '{' => depth += 1, '}' => depth -= 1, 'l' | 'c' | 'r' if depth == 0 => align.push(c), 'p' | 'm' | 'b' | 'X' if depth == 0 => align.push('l'), _ => {} }
        }
        let before = std::mem::replace(&mut self.in_table, true);
        let mut rows = vec![];
        for r in split(body, "\\\\") {
            let mut r = r.trim();
            // Đường kẻ đứng đầu dòng, không phải ô.
            while let Some(x) = r.strip_prefix('\\') {
                let (c, e) = command(r, 0);
                match c {
                    "hline" | "toprule" | "midrule" | "bottomrule" | "endhead" | "endfirsthead" | "endfoot" | "endlastfoot" => r = r[e..].trim(),
                    "cline" | "cmidrule" => {
                        let from = if r[e..].starts_with('(') { r[e..].find(')').map_or(e, |k| e + k + 1) } else { option(r, e).1 };
                        r = r[arg(r, from).1..].trim();
                    }
                    _ => { let _ = x; break }
                }
            }
            if r.is_empty() { continue }
            let mut row = vec![];
            for cell in split(r, "&") {
                let c = cell.trim();
                if let Some(i) = c.strip_prefix("\\multicolumn").map(|_| 12) {
                    let (n, i) = arg(c, i);
                    let (_, i) = arg(c, i);
                    let (x, _) = arg(c, i);
                    row.push(self.inline(x));
                    row.extend((1..n.trim().parse::<usize>().unwrap_or(1).min(64)).map(|_| String::new()));
                } else {
                    row.push(self.inline(c));
                }
            }
            if row.iter().any(|c| !c.trim().is_empty()) { rows.push(row) }
        }
        self.in_table = before;
        md::table(&rows, &align)
    }

    fn list(&mut self, name: &str, body: &str) -> String {
        let mut out = vec![];
        let mut loose = false;
        for (n, x) in split(body, "\\item").into_iter().skip(1).enumerate() {
            let (label, i) = option(x, 0);
            let label = label.map(|l| self.inline(l)).filter(|l| !l.trim().is_empty());
            let mut blocks = self.full(&x[i..]);
            if let Some(l) = label {
                let l = if name == "description" { md::wrap("**", &l) } else { l };
                match blocks.first_mut().filter(|b| !b.starts_with(['-', '`', '$', '|', '>'])) { Some(b) => *b = format!("{l} {b}"), None => blocks.insert(0, l) }
            }
            loose |= blocks.len() > 1 && blocks[1..].iter().any(|b| !b.starts_with("- ") && !b.starts_with("1. "));
            out.push(md::hang(&if name == "enumerate" { format!("{}. ", n + 1) } else { "- ".into() }, &blocks.join("\n\n")));
        }
        out.join(if loose { "\n\n" } else { "\n" })
    }

    fn begin(&mut self, name: &str, s: &str, i: usize, out: &mut Out) -> usize {
        let (body, end) = environment(s, i, name);
        let base = name.trim_end_matches('*');
        if MATH.contains(&base) {
            let m = self.display(name, body);
            if base == "math" { let m = self.math(body); out.line += &m } else { out.block(m) }
            return end;
        }
        match base {
            "comment" => {}
            "verbatim" | "Verbatim" | "alltt" | "lstlisting" | "minted" => {
                let (o, mut k) = option(body, 0);
                let mut lang = o.and_then(|o| o.split(',').find_map(|p| p.trim().strip_prefix("language=")).map(|l| l.trim_matches(['{', '}']).to_string())).unwrap_or_default();
                if base == "minted" { let (l, e) = arg(body, k); (lang, k) = (l.into(), e) }
                out.block(md::fence(&lang, &body[k..]));
            }
            "itemize" | "enumerate" | "description" | "compactitem" | "compactenum" => {
                let kind = match base { "compactitem" => "itemize", "compactenum" => "enumerate", b => b };
                let l = self.list(kind, body);
                out.block(l);
            }
            "tabular" | "tabularx" | "tabulary" | "longtable" | "array" | "tblr" => {
                let mut k = option(body, 0).1;
                if matches!(base, "tabularx" | "tabulary") || name == "tabular*" { k = arg(body, k).1 }
                let (spec, k) = arg(body, k);
                let mut rest = body[k..].to_string();
                // Chú thích của longtable nằm ngay trong bảng.
                let mut cap = None;
                if let Some(c) = rest.find("\\caption") {
                    let (t, e) = arg(&rest, option(&rest, c + 8).1);
                    cap = Some(t.to_string());
                    let e = e + rest[e..].find("\\\\").map_or(0, |k| if rest[e..e + k].trim().is_empty() || rest[e..].trim_start().starts_with("\\label") { k + 2 } else { 0 });
                    rest.replace_range(c..e, "");
                }
                if let Some(c) = cap { let c = self.caption("table", &c); out.block(c) }
                let t = self.tabular(spec, &rest);
                out.block(t);
            }
            "figure" | "table" | "wrapfigure" | "wraptable" | "subfigure" | "subtable" | "sidewaystable" | "sidewaysfigure" => {
                let mut k = option(body, 0).1;
                if base.starts_with("wrap") { k = arg(body, arg(body, k).1).1 } else if base.starts_with("sub") { k = arg(body, k).1 }
                let kind = if base.contains("table") { "table" } else { "figure" };
                let was = (self.in_sub, self.counts.get("@float").copied().unwrap_or(0));
                self.in_sub = base.starts_with("sub");
                if !self.in_sub { self.counts.insert("sub".into(), 0); }
                self.counts.insert("@float".into(), u32::from(kind == "table"));
                out.flush();
                let b = self.full(&body[k..]);
                self.in_sub = was.0;
                self.counts.insert("@float".into(), was.1);
                out.blocks.extend(b);
            }
            "quote" | "quotation" | "verse" | "displayquote" => { let b = self.full(body).join("\n\n"); out.block(md::quote(&b)) }
            "abstract" => {
                let b = self.full(body).join("\n\n");
                out.block(md::quote(&format!("**{}**\n\n{b}", self.name("Tóm tắt", "Abstract"))));
            }
            "thebibliography" => {
                let k = arg(body, 0).1;
                let mut n = 0;
                let mut list = vec![];
                for x in body[k..].split("\\bibitem").skip(1) {
                    let (key, e) = arg(x, option(x, 0).1);
                    n += 1;
                    self.cites.retain(|c| c != key);
                    self.cites.insert((n - 1).min(self.cites.len()), key.into());
                    list.push(md::hang(&format!("{n}. "), &self.full(&x[e..]).join(" ")));
                }
                out.block(format!("## {}", self.name("Tài liệu tham khảo", "References")));
                out.block(list.join("\n"));
            }
            "tikzpicture" | "pgfpicture" | "axis" | "circuitikz" | "forest" | "tikzcd" | "asy" | "pspicture" => {
                self.drawings += 1;
                out.block(format!("> *{}*", self.name("Hình vẽ bằng mã, cần biên dịch để xem", "Drawing made with code, compile to see it")));
            }
            "algorithmic" | "algorithm2e" | "tabbing" => out.block(md::fence("", body)),
            "proof" => {
                let (o, k) = option(body, 0);
                let head = match o { Some(o) => self.inline(o), None => self.name("Chứng minh", "Proof").into() };
                let mut b = self.full(&body[k..]);
                let head = md::wrap("*", &format!("{head}."));
                match b.first_mut().filter(|b| !b.starts_with(['-', '`', '$', '|', '>'])) { Some(b) => *b = format!("{head} {b}"), None => b.insert(0, head) }
                match b.last_mut().filter(|b| !b.starts_with(['`', '$', '|'])) { Some(l) => *l += " ∎", None => b.push("∎".into()) }
                out.flush();
                out.blocks.extend(b);
            }
            "frame" => {
                let mut k = option(body, 0).1;
                if body[k..].trim_start().starts_with('{') {
                    let (t, e) = arg(body, k);
                    let t = self.inline(t);
                    out.block(format!("### {t}"));
                    k = e;
                }
                out.flush();
                let b = self.full(&body[k..]);
                out.blocks.extend(b);
            }
            "document" => { out.flush(); let b = self.full(body); out.blocks.extend(b) }
            _ if self.theorems.contains_key(name) => {
                let (title, counter) = self.theorems[name].clone();
                let (o, k) = option(body, 0);
                let mut head = title;
                if !counter.is_empty() {
                    let n = self.count(&counter);
                    self.here = ("", n.to_string());
                    head += &format!(" {n}");
                }
                if let Some(o) = o { head += &format!(" ({})", self.inline(o)) }
                let b = self.full(&body[k..]).join("\n\n");
                out.block(md::quote(&format!("<strong>{head}.</strong> {b}")));
            }
            _ => {
                // Môi trường chỉ chỉnh bố cục: bỏ tham số, giữ nội dung.
                let mut k = option(body, 0).1;
                if matches!(base, "minipage" | "multicols" | "adjustbox" | "column" | "spacing" | "adjustwidth" | "tcolorbox" | "block" | "otherlanguage") && body[k..].trim_start().starts_with('{') {
                    let (a, e) = arg(body, k);
                    if base == "block" { let a = self.inline(a); out.block(md::wrap("**", &a)) }
                    k = e;
                }
                out.flush();
                let b = self.full(&body[k..]);
                out.blocks.extend(b);
            }
        }
        end
    }

    fn caption(&mut self, kind: &'static str, text: &str) -> String {
        let text = self.inline(text);
        if self.in_sub {
            let n = self.count("sub");
            self.here = ("", format!("{}{}", self.counts.get(kind).copied().unwrap_or(0) + 1, char::from(b'a' + ((n - 1) % 26) as u8)));
            return format!("({}) {text}", char::from(b'a' + ((n - 1) % 26) as u8));
        }
        let n = self.count(kind).to_string();
        let name = if kind == "table" { self.name("Bảng", "Table") } else { self.name("Hình", "Figure") };
        self.here = (name, n.clone());
        format!("<strong>{name} {n}.</strong> {text}")
    }

    fn heading(&mut self, c: &str, star: bool, text: &str) -> String {
        let text = self.inline(text).replace("\\\n", " ");
        let level = match c { "part" | "chapter" => 0, "section" => 1, "subsection" => 2, _ => 3 };
        let hashes = "#".repeat(2 + level - usize::from(!self.book && level > 0));
        if star || c == "part" { return format!("{hashes} {text}") }
        const KEYS: [&str; 4] = ["s0", "s1", "s2", "s3"];
        let n = self.count(KEYS[level]);
        for k in &KEYS[level + 1..] { self.counts.insert((*k).into(), 0); }
        let from = usize::from(!self.book);
        let mut parts: Vec<_> = (from..level).map(|l| self.counts.get(KEYS[l]).copied().unwrap_or(0).to_string()).collect();
        parts.push(n.to_string());
        if self.appendix && let Ok(n) = parts[0].parse::<u32>() && n > 0 { parts[0] = char::from(b'A' + ((n - 1) % 26) as u8).to_string() }
        self.here = (if level == 0 { self.name("Chương", "Chapter") } else { self.name("Mục", "Section") }, parts.join("."));
        format!("{hashes} {} {text}", self.here.1)
    }

    fn walk(&mut self, s: &str) -> Out {
        let mut o = Out::default();
        if self.depth > 60 { return o }
        self.depth += 1;
        let mut i = 0;
        while let Some(c) = s[i..].chars().next() {
            let rest = &s[i..];
            match c {
                '\\' => i = self.call(s, i, &mut o),
                '$' => {
                    let two = rest.starts_with("$$");
                    let from = i + 1 + usize::from(two);
                    let end = closing(s, from, b'$').unwrap_or(s.len());
                    if two { let m = self.display("[", &s[from..end]); o.block(m) } else { let m = self.math(&s[from..end]); o.line += &m }
                    i = (end + 1 + usize::from(two)).min(s.len());
                    while !s.is_char_boundary(i) { i += 1 }
                }
                '{' => {
                    let (body, e) = arg(s, i);
                    let x = self.group(body);
                    o.join(x);
                    i = e;
                }
                '}' | '&' => i += 1,
                '~' => { o.line.push('\u{a0}'); i += 1 }
                '\n' | ' ' | '\t' | '\r' => {
                    let e = space(s, i);
                    if s[i..e].matches('\n').count() > 1 { o.flush() } else if !o.line.is_empty() && !o.line.ends_with([' ', '\n']) { o.line.push(' ') }
                    i = e;
                }
                '`' | '\'' => {
                    let two = rest[1..].starts_with(c);
                    o.line += match (c, two) { ('`', true) => "“", ('`', false) => "‘", (_, true) => "”", _ => "’" };
                    i += 1 + usize::from(two);
                }
                '-' => {
                    let n = rest.bytes().take_while(|b| *b == b'-').count().min(3);
                    o.line += ["-", "–", "—"][n - 1];
                    i += n;
                }
                c => {
                    let mut b = [0; 4];
                    o.line += &md::esc(c.encode_utf8(&mut b));
                    i += c.len_utf8();
                }
            }
        }
        self.depth -= 1;
        o
    }

    /// Nhóm `{\bf …}`: kiểu chữ ở đầu nhóm áp cho cả nhóm.
    fn group(&mut self, body: &str) -> Out {
        let b = body.trim_start();
        if b.starts_with('\\') {
            let (c, e) = command(b, 0);
            let mark = match c { "bf" | "bfseries" => "**", "it" | "itshape" | "em" | "sl" | "slshape" => "*", "tt" | "ttfamily" => "`", _ => "" };
            if !mark.is_empty() {
                let x = self.inline(&b[e..]);
                return Out { blocks: vec![], line: if mark == "`" { x } else { md::wrap(mark, &x) } };
            }
        }
        self.walk(body)
    }

    fn call(&mut self, s: &str, i: usize, o: &mut Out) -> usize {
        let (c, mut e) = command(s, i);
        // Lệnh bằng chữ nuốt khoảng trắng ngay sau nó, nhưng không nuốt chỗ ngắt đoạn.
        let word = c.as_bytes().first().is_some_and(u8::is_ascii_alphabetic);
        let star = word && s[e..].starts_with('*');
        if star { e += 1 }
        let after = |e: usize| { let j = space(s, e); if s[e..j].matches('\n').count() > 1 { e } else { j } };
        if let Some(m) = self.macros.get(c).cloned() {
            if self.fuel == 0 { return e }
            let (body, e) = self.apply(&m, s, e);
            let x = self.walk(&body);
            o.join(x);
            return if m.args == 0 { after(e) } else { e };
        }
        if let Some(mark) = accent(c).filter(|_| !word || s[e..].trim_start().starts_with('{') || s[e..].starts_with(' ')) {
            let (a, e) = arg(s, e);
            let x = self.inline(a);
            let mut it = x.chars();
            if let Some(first) = it.next() { o.line.push(first) }
            let tail = it.as_str();
            let marks = tail.len() - tail.trim_start_matches(|c| ('\u{300}'..'\u{370}').contains(&c)).len();
            o.line += &tail[..marks];
            o.line.push(mark);
            o.line += &tail[marks..];
            return e;
        }
        if let Some(x) = symbol(c) {
            o.line += x;
            return if word { after(e) } else { e };
        }
        if let Some(n) = dropped(c) {
            e = option(s, e).1;
            for _ in 0..n { e = arg(s, e).1 }
            return e;
        }
        match c {
            "\\" => { if !o.line.trim().is_empty() { o.line += "\\\n" } return option(s, e).1 }
            "(" | "[" => {
                let close = if c == "(" { "\\)" } else { "\\]" };
                let end = s[e..].find(close).map_or(s.len(), |k| e + k);
                if c == "(" { let m = self.math(&s[e..end]); o.line += &m } else { let m = self.display("[", &s[e..end]); o.block(m) }
                return (end + 2).min(s.len());
            }
            "begin" => { let (n, e) = arg(s, e); return self.begin(n.trim(), s, e, o) }
            "end" => return arg(s, e).1,
            "par" => { o.flush(); return after(e) }
            "part" | "chapter" | "section" | "subsection" | "subsubsection" => {
                let (t, e) = arg(s, option(s, e).1);
                let h = self.heading(c, star, t);
                o.block(h);
                return e;
            }
            "paragraph" | "subparagraph" => { o.flush(); let (t, e) = arg(s, option(s, e).1); let t = self.inline(t); o.line = format!("{} ", md::wrap("**", &t)); return e }
            "frametitle" | "framesubtitle" => { let (t, e) = arg(s, option(s, e).1); let t = self.inline(t); o.block(format!("{} {t}", if c == "frametitle" { "###" } else { "####" })); return e }
            "textbf" | "textit" | "emph" | "textsl" | "sout" | "st" => {
                let (t, e) = arg(s, e);
                let t = self.inline(t);
                o.line += &md::wrap(match c { "textbf" => "**", "sout" | "st" => "~~", _ => "*" }, &t);
                return e;
            }
            "textsuperscript" | "textsubscript" => { let (t, e) = arg(s, e); let (t, tag) = (self.inline(t), if c == "textsuperscript" { "sup" } else { "sub" }); o.line += &format!("<{tag}>{t}</{tag}>"); return e }
            "texttt" | "path" | "lstinline" | "mintinline" | "verb" => {
                if c == "verb" || c == "lstinline" && !s[option(s, e).1..].starts_with('{') {
                    let e = option(s, e).1;
                    let d = s[e..].chars().next().unwrap_or(' ');
                    let from = e + d.len_utf8().min(s.len() - e);
                    let end = s[from..].find(d).map_or(s.len(), |k| from + k);
                    o.line += &md::code(&s[from..end]);
                    return (end + d.len_utf8()).min(s.len());
                }
                let mut e = option(s, e).1;
                if c == "mintinline" { e = arg(s, e).1 }
                let (t, e) = arg(s, e);
                // Có lệnh bên trong thì đọc như chữ thường, vì trong mã mọi dấu đều hiện nguyên.
                let plain = ["\\_", "\\%", "\\#", "\\&", "\\$", "\\{", "\\}"].iter().fold(t.to_string(), |t, x| t.replace(x, &x[1..])).replace("\\textbackslash", "\\");
                let x = if c == "texttt" && plain.contains('\\') { self.inline(t) } else { md::code(&plain) };
                o.line += &x;
                return e;
            }
            "url" | "href" => {
                let (u, e) = arg(s, e);
                let u = u.trim().replace("\\%", "%").replace("\\#", "#").replace("\\_", "_").replace("\\&", "&");
                let (t, e) = if c == "href" { let (t, e) = arg(s, e); (self.inline(t), e) } else { (md::esc(&u), e) };
                o.line += &format!("[{t}](<{}>)", u.replace(['<', '>', '\n'], ""));
                return e;
            }
            "footnote" | "footnotetext" => {
                let (t, e) = arg(s, option(s, e).1);
                let t = self.inline(t);
                self.feet.push(t);
                o.line += &format!("[^{}]", self.feet.len());
                return e;
            }
            "label" => { let (k, e) = arg(s, e); self.labels.insert(k.trim().into(), self.here.clone()); return e }
            "ref" | "eqref" | "autoref" | "cref" | "Cref" | "pageref" | "nameref" | "vref" => {
                let (k, e) = arg(s, e);
                for (n, k) in k.split(',').enumerate() {
                    if n > 0 { o.line += ", " }
                    o.line += &format!("{OPEN}{}{}{CLOSE}", match c { "eqref" => 'E', "ref" | "pageref" => 'R', _ => 'A' }, k.trim());
                }
                return e;
            }
            _ if c.to_ascii_lowercase().contains("cite") => {
                let (mut e, mut extra) = (e, vec![]);
                while let (Some(x), k) = option(s, e) { extra.push(x); e = k }
                let (keys, e) = arg(s, e);
                let mut marks = vec![];
                for k in keys.split(',').map(str::trim).filter(|k| !k.is_empty()) {
                    if !self.cites.iter().any(|x| x == k) { self.cites.push(k.into()) }
                    marks.push(format!("{OPEN}C{k}{CLOSE}"));
                }
                if c == "nocite" { return e }
                let extra: Vec<_> = extra.into_iter().filter(|x| !x.trim().is_empty()).map(|x| self.inline(x)).collect();
                marks.extend(extra);
                o.line += &format!("\\[{}\\]", marks.join(", "));
                return e;
            }
            "caption" | "captionof" => {
                let mut e = e;
                let mut kind = if self.counts.get("@float") == Some(&1) { "table" } else { "figure" };
                if c == "captionof" { let (k, n) = arg(s, e); (kind, e) = (if k == "table" { "table" } else { "figure" }, n) }
                let (t, e) = arg(s, option(s, e).1);
                let x = self.caption(kind, t);
                o.block(x);
                return e;
            }
            "includegraphics" | "includesvg" => {
                let (p, e) = arg(s, option(s, e).1);
                let p = self.picture(p);
                o.line += &format!("![](<{p}>)");
                return e;
            }
            "graphicspath" => { let (p, e) = arg(s, e); self.folders = p.split(['{', '}']).map(str::trim).filter(|p| !p.is_empty()).map(|p| if p.ends_with('/') { p.into() } else { format!("{p}/") }).collect(); return e }
            "input" | "include" | "subfile" | "InputIfFileExists" => {
                let (f, e) = arg(s, e);
                if self.depth < 12 && let Some(x) = self.read(f, "tex") {
                    self.fuel = self.fuel.saturating_sub(x.len());
                    let x = strip(&x);
                    let x = match x.find("\\begin{document}") { Some(k) => environment(&x, k + 16, "document").0.to_string(), None => x };
                    let x = if self.fuel > 0 { self.walk(&x) } else { Out::default() };
                    o.join(x);
                }
                return e;
            }
            "title" | "author" | "date" => {
                let (t, e) = arg(s, option(s, e).1);
                let t = self.inline(t);
                self.title[["title", "author", "date"].iter().position(|x| *x == c).unwrap()] = t;
                return e;
            }
            "and" | "And" | "AND" => { o.line.truncate(o.line.trim_end().len()); o.line += ", " }
            "today" => {}
            "maketitle" | "titlepage" => { let t = self.front(); o.flush(); o.blocks.extend(t) }
            "appendix" => { self.appendix = true; self.counts.insert(if self.book { "s0" } else { "s1" }.into(), 0); }
            "documentclass" => {
                let (k, e) = arg(s, option(s, e).1);
                self.book = ["book", "report", "memoir", "scrbook", "scrreprt", "extbook", "extreport"].contains(&k.trim());
                return e;
            }
            "newcommand" | "renewcommand" | "providecommand" | "DeclareRobustCommand" | "newcommand@" => {
                let (n, e) = arg(s, e);
                let (k, e) = option(s, e);
                let (first, e) = option(s, e);
                let (body, e) = arg(s, e);
                self.define(n, k.and_then(|k| k.trim().parse().ok()).unwrap_or(0), first, body);
                return e;
            }
            "DeclareMathOperator" => {
                let (n, e) = arg(s, e);
                let (body, e) = arg(s, e);
                let body = format!("\\operatorname{}{{{body}}}", if star { "*" } else { "" });
                self.define(n, 0, None, &body);
                return e;
            }
            "def" | "gdef" | "edef" => {
                let j = space(s, e);
                if s[j..].starts_with('\\') {
                    let (_, k) = command(s, j);
                    let open = s[k..].find('{').map_or(s.len(), |x| k + x);
                    let (body, e) = arg(s, open);
                    self.define(&s[j..k], s[k..open].matches('#').count(), None, body);
                    return e;
                }
            }
            "newtheorem" => {
                let (n, e) = arg(s, e);
                let (shared, e) = option(s, e);
                let (t, e) = arg(s, e);
                let e = option(s, e).1;
                let t = self.inline(t);
                self.theorems.insert(n.into(), (t, if star { String::new() } else { format!("t:{}", shared.unwrap_or(n)) }));
                return e;
            }
            "ensuremath" => { let (t, e) = arg(s, e); let m = self.math(t); o.line += &m; return e }
            "bibliography" | "addbibresource" => {
                let (f, e) = arg(s, option(s, e).1);
                for f in f.split(',') { if let Some(x) = self.read(f, "bib") { self.bib.extend(bibliography(&x)) } }
                if c == "bibliography" { o.block(format!("{OPEN}B{CLOSE}")) }
                return e;
            }
            "printbibliography" => { o.block(format!("{OPEN}B{CLOSE}")); return option(s, e).1 }
            "hrulefill" | "hrule" => o.block("---"),
            "multirow" => { let e = arg(s, arg(s, option(s, e).1).1).1; let (t, e) = arg(s, e); let t = self.inline(t); o.line += &t; return e }
            "tableofcontents" | "listoffigures" | "listoftables" => {}
            _ => return option(s, after(e)).1.max(after(e)),
        }
        after(e)
    }

    fn define(&mut self, name: &str, args: usize, first: Option<&str>, body: &str) {
        let name = name.trim().trim_start_matches('\\');
        if !name.is_empty() && args < 10 { self.macros.insert(name.into(), Macro { args, first: first.map(Into::into), body: body.into() }); }
    }

    fn front(&mut self) -> Vec<String> {
        if std::mem::replace(&mut self.titled, true) { return vec![] }
        let [t, a, d] = self.title.clone().map(|x| x.replace("\\\n", " ").trim().to_string());
        let mut out = vec![];
        if !t.is_empty() { out.push(format!("# {t}")) }
        let by: Vec<_> = [a, d].into_iter().filter(|x| !x.is_empty()).collect();
        if !by.is_empty() { out.push(md::para(&by.join(" · "))) }
        out
    }

    /// Điền số cho mọi chỗ chờ.
    fn resolve(&self, s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        let mut parts = s.split(OPEN);
        out += parts.next().unwrap_or("");
        for p in parts {
            let Some((k, rest)) = p.split_once(CLOSE) else { out += p; continue };
            let mut it = k.chars();
            let (kind, k) = (it.next(), it.as_str());
            match kind {
                Some('C') => out += &if self.bib.contains_key(k) || self.bib.is_empty() && self.cites_known() { self.cites.iter().position(|x| x == k).map_or(md::esc(k), |n| (n + 1).to_string()) } else { md::esc(k) },
                Some('B') => {
                    let list: Vec<_> = self.cites.iter().enumerate().filter_map(|(n, k)| Some(format!("{}. {}", n + 1, self.bib.get(k)?))).collect();
                    if !list.is_empty() { out += &format!("## {}\n\n{}", self.name("Tài liệu tham khảo", "References"), list.join("\n")) }
                }
                Some(kind) => match self.labels.get(k) {
                    Some((name, n)) if !n.is_empty() => out += &match kind { 'E' => format!("({n})"), 'A' if !name.is_empty() => format!("{name} {n}"), _ => n.clone() },
                    _ => out += "?",
                },
                None => {}
            }
            out += rest;
        }
        out
    }

    fn cites_known(&self) -> bool {
        self.counts.contains_key("@bib")
    }
}

/// Đọc file `.bib` thành dòng trích dẫn cho từng khoá.
fn bibliography(s: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    for e in s.split("\n@").map(|e| e.trim_start_matches('@')) {
        let Some((_, rest)) = e.split_once('{') else { continue };
        let Some((key, mut rest)) = rest.split_once(',') else { continue };
        let mut f: HashMap<String, String> = HashMap::new();
        while let Some((k, v)) = rest.split_once('=') {
            let v = v.trim_start();
            let (value, left) = if v.starts_with('{') {
                let (a, e) = arg(v, 0);
                (a, &v[e..])
            } else if let Some(x) = v.strip_prefix('"') {
                let e = closing(x, 0, b'"').unwrap_or(x.len());
                (&x[..e], x.get(e + 1..).unwrap_or(""))
            } else {
                let e = v.find([',', '}', '\n']).unwrap_or(v.len());
                (&v[..e], &v[e..])
            };
            f.insert(k.trim_matches([',', ' ', '\n', '\r', '\t']).to_lowercase(), value.split_whitespace().collect::<Vec<_>>().join(" "));
            rest = left;
        }
        let mut one = Tex::new(Path::new(""));
        let mut get = |k: &str| f.get(k).map(|v| one.inline(v)).filter(|v| !v.is_empty());
        let mut parts = vec![];
        if let Some(a) = get("author") { parts.push(a.replace(" and ", "; ")) }
        if let Some(t) = get("title") { parts.push(md::wrap("*", &t)) }
        if let Some(j) = ["journal", "journaltitle", "booktitle", "publisher", "howpublished"].iter().find_map(|k| get(k)) { parts.push(j) }
        if let Some(y) = get("year").or_else(|| get("date")) { parts.push(y) }
        if let Some(u) = f.get("url").cloned().or_else(|| f.get("doi").map(|d| format!("https://doi.org/{d}"))) { parts.push(format!("<{u}>")) }
        out.insert(key.trim().into(), parts.join(". "));
    }
    out
}

impl<'a> Tex<'a> {
    fn new(dir: &'a Path) -> Self {
        Tex {
            dir, doc: Doc::default(), macros: HashMap::new(), counts: HashMap::new(), theorems: HashMap::new(), here: ("", String::new()), labels: HashMap::new(), feet: vec![], cites: vec![],
            bib: HashMap::new(), title: Default::default(), folders: vec![], titled: false, book: false, appendix: false, vi: false, in_table: false, in_sub: false, depth: 0, fuel: 4 << 20,
            missing: BTreeSet::new(), drawings: 0,
        }
    }
}

pub fn read(text: &str, dir: &Path) -> Doc {
    let mut t = Tex::new(dir);
    let s = strip(&text.replace(['\u{e000}', '\u{e001}'], ""));
    t.vi = ["{vietnam}", "{vntex}", "[vietnamese]", "{vietnamese}", ",vietnamese", "vietnamese,"].iter().any(|k| s.contains(k)) || s.chars().filter(|c| matches!(c, 'ă' | 'đ' | 'ơ' | 'ư' | '\u{1ea0}'..='\u{1ef9}')).count() > 20;
    if s.contains("\\begin{thebibliography}") { t.counts.insert("@bib".into(), 1); }
    let (head, body) = match s.find("\\begin{document}") { Some(i) => (&s[..i], environment(&s, i + 16, "document").0), None => ("", s.as_str()) };
    // Phần đầu chỉ có khai báo; chữ trong đó không hiện ra.
    let _ = t.walk(head);
    let had = body.contains("\\maketitle");
    let mut blocks = t.full(body);
    if !had && !head.is_empty() { let f = t.front(); blocks.splice(0..0, f); }
    for (i, f) in t.feet.clone().iter().enumerate() { blocks.push(format!("[^{}]: {}", i + 1, f)) }
    let md: String = t.resolve(&blocks.join("\n\n")).nfc().collect();
    let mut doc = std::mem::take(&mut t.doc);
    if t.drawings > 0 { doc.notes.push(format!("{} hình vẽ TikZ chưa hiện ở đây. Biên dịch rồi mở PDF để xem.", t.drawings)) }
    if !t.missing.is_empty() { doc.notes.push(format!("Không tìm thấy: {}", t.missing.iter().take(5).cloned().collect::<Vec<_>>().join(", "))) }
    doc.body = crate::Body::Markdown(md);
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tex(s: &str) -> String {
        match read(s, Path::new("/")).body { crate::Body::Markdown(m) => m, _ => unreachable!() }
    }

    #[test]
    fn reads_an_article() {
        let m = tex(r"\documentclass{article}\usepackage[utf8]{vietnam}
\newcommand{\R}{\mathbb{R}}\newcommand{\norm}[1]{\left\| #1 \right\|}\newtheorem{thm}{Định lý}
\title{Bài thử}\author{An \and Bình}
\begin{document}\maketitle
\begin{abstract}Ngắn gọn.\end{abstract}
\section{Mở đầu}\label{sec:a}
Xem Mục~\ref{sec:b} và \eqref{eq:x}. 50\% là \textbf{đậm}, \emph{nghiêng} % chú thích
và $x \in \R$.

\subsection{Con}\label{sec:b}
\begin{equation}\norm{x} = 1 \label{eq:x}\end{equation}
\begin{align} a &= b \\ c &= d \nonumber \end{align}
\begin{thm}[Tên] Đúng.\end{thm}
\begin{itemize}\item một \item hai\begin{enumerate}\item ba\end{enumerate}\end{itemize}
\end{document}");
        for x in ["# Bài thử\n\nAn, Bình", "> **Tóm tắt**\n>\n> Ngắn gọn.", "## 1 Mở đầu", "Mục\u{a0}1.1 và (1). 50% là **đậm**, *nghiêng* và $x \\in \\mathbb{R}$.", "### 1.1 Con",
            "$$\n\\left\\| x \\right\\| = 1 \\tag{1}\n$$", "\\begin{align*}a &= b \\tag{2}\\\\ c &= d  \\end{align*}", "> <strong>Định lý 1 (Tên).</strong> Đúng.", "- một\n- hai\n\n  1. ba"] {
            assert!(m.contains(x), "thiếu {x:?} trong:\n{m}");
        }
    }

    #[test]
    fn tables_figures_and_code() {
        let m = tex(r"\begin{table}\caption{Số liệu}\label{t}\begin{tabular}{l|c}\toprule Tên & $|x|$ \\ \midrule a\_b & 1 \\ \multicolumn{2}{c}{chung} \\ \bottomrule\end{tabular}\end{table}
Bảng \ref{t}.
\begin{lstlisting}[language=Python]
x = 1 % 2
\end{lstlisting}
\begin{figure}\includegraphics[width=1cm]{a}\caption{Ảnh}\end{figure} \verb|a_b| và \texttt{c\_d}");
        for x in ["<strong>Table 1.</strong> Số liệu", "| Tên | $\\vert x\\vert$ |\n| --- | :---: |\n| a\\_b | 1 |\n| chung |  |", "Bảng 1.", "```python\nx = 1 % 2\n```", "![](<a>)", "<strong>Figure 1.</strong> Ảnh", "`a_b` và `c_d`"] {
            assert!(m.contains(x), "thiếu {x:?} trong:\n{m}");
        }
    }

    #[test]
    fn accents_and_citations() {
        assert_eq!(tex(r"Ti\'{\^e}ng Vi\d{\^e}t, \'Etude"), "Tiếng Việt, Étude");
        let m = tex(r"Theo \cite{b,a}. \begin{thebibliography}{9}\bibitem{a} A. \bibitem{b} B.\end{thebibliography}");
        assert!(m.contains("Theo \\[2, 1\\].") && m.contains("1. A.\n2. B."), "{m}");
        let b = bibliography("@article{k,\n author = {Nguyễn A and B},\n title = \"T {X}\",\n year = 2020\n}");
        assert_eq!(b["k"], "Nguyễn A; B. *T X*. 2020");
    }

    #[test]
    fn broken_input_never_hangs_or_panics() {
        for s in [r"\def\a{\a\a}\a", r"\newcommand{\b}[1]{\b{#1#1}}\b{x}", r"\begin{itemize}\item", r"{{{{", r"$x", r"\[", r"\begin{", r"\", r"\verb", r"\section", r"\frac", "\\begin{tabular}", "$$ế", r"\cite", r"\'", "\\textbf{ế", r"\def\a#1{\a{#1}}$\a{x}$", "\\verb|ế", "\\begin{align}ế\\\\", r"\includegraphics", r"\href{a"] {
            tex(s);
        }
        tex(&"{".repeat(5000));
        tex(&r"\begin{quote}".repeat(300));
    }
}
