//! reStructuredText, AsciiDoc và Org thành Markdown. Đọc theo dòng, phần không nhận ra thì giữ nguyên chữ.
use crate::md;
use std::collections::HashMap;

fn indent(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

/// Khối lùi vào kể từ dòng `i`, đã bỏ phần lùi chung; trả cả dòng kế tiếp.
fn indented(lines: &[&str], mut i: usize, over: usize) -> (Vec<String>, usize) {
    let from = i;
    while i < lines.len() && (lines[i].trim().is_empty() || indent(lines[i]) > over) { i += 1 }
    while i > from && lines[i - 1].trim().is_empty() { i -= 1 }
    let part = &lines[from..i];
    let cut = part.iter().filter(|l| !l.trim().is_empty()).map(|l| indent(l)).min().unwrap_or(0);
    let mut out: Vec<String> = part.iter().map(|l| l.get(cut..).unwrap_or("").to_string()).collect();
    while out.first().is_some_and(|l| l.is_empty()) { out.remove(0); }
    (out, i)
}

fn joined(v: &[String]) -> String {
    v.join("\n")
}

/// Tìm `mark…mark` trong `s`, theo luật chung: dấu mở đứng ở đầu từ, dấu đóng đứng ở cuối từ.
fn marked<'a>(s: &'a str, before: Option<char>, mark: &str) -> Option<(&'a str, usize)> {
    let rest = s.strip_prefix(mark)?;
    if before.is_some_and(char::is_alphanumeric) || rest.starts_with(char::is_whitespace) || rest.is_empty() { return None }
    let mut at = 0;
    loop {
        let e = at + rest[at..].find(mark)?;
        let after = rest[e + mark.len()..].chars().next();
        if e > 0 && !rest[..e].ends_with(char::is_whitespace) && !after.is_some_and(char::is_alphanumeric) {
            return Some((&rest[..e], mark.len() * 2 + e));
        }
        at = e + mark.len();
    }
}

/// Đọc chữ trong dòng: `rule` nhận phần còn lại và ký tự đứng trước, trả Markdown và số byte đã dùng.
fn inline(s: &str, rule: &mut dyn FnMut(&str, Option<char>) -> Option<(String, usize)>) -> String {
    let (mut out, mut i, mut before) = (String::new(), 0, None);
    while let Some(c) = s[i..].chars().next() {
        if let Some((t, n)) = rule(&s[i..], before).filter(|x| x.1 > 0) {
            out += &t;
            before = s[i..i + n].chars().last();
            i += n;
        } else {
            out += &md::esc(c.encode_utf8(&mut [0; 4]));
            before = Some(c);
            i += c.len_utf8();
        }
    }
    out
}

fn link(text: &str, to: &str) -> String {
    format!("[{text}](<{}>)", to.replace(['<', '>', '\n'], ""))
}

/// Địa chỉ web viết trần.
fn bare(s: &str, before: Option<char>) -> Option<usize> {
    if before.is_some_and(char::is_alphanumeric) || !["https://", "http://", "mailto:"].iter().any(|p| s.starts_with(p)) { return None }
    let e = s.find(|c: char| c.is_whitespace() || "<>[]\"'`".contains(c)).unwrap_or(s.len());
    Some(s[..e].trim_end_matches(['.', ',', ';', ':', ')', '!', '?', '*', '_']).len())
}

// ---- reStructuredText ----

struct Rst {
    /// Kiểu gạch chân, theo thứ tự gặp là cấp tiêu đề.
    levels: Vec<(char, bool)>,
    targets: HashMap<String, String>,
    subs: HashMap<String, String>,
}

pub fn rst(text: &str) -> String {
    let text = text.replace('\t', "        ");
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let (mut targets, mut subs) = (HashMap::new(), HashMap::new());
    for l in &lines {
        let l = l.trim();
        if let Some((n, to)) = l.strip_prefix(".. _").and_then(|r| r.split_once(": ")) { targets.insert(n.trim_matches('`').to_lowercase(), to.trim().to_string()); }
        if let Some((n, x)) = l.strip_prefix(".. |").and_then(|r| r.split_once('|')) && let Some(x) = x.trim().strip_prefix("replace::") { subs.insert(n.to_string(), x.trim().to_string()); }
    }
    let mut r = Rst { levels: vec![], targets, subs };
    r.blocks(&lines, 0).join("\n\n")
}

fn adornment(l: &str) -> Option<char> {
    let c = l.chars().next().filter(|c| c.is_ascii_punctuation())?;
    (l.len() > 1 && l.chars().all(|x| x == c)).then_some(c)
}

impl Rst {
    fn inline(&self, s: &str) -> String {
        inline(s, &mut |s, before| {
            if let Some(r) = s.strip_prefix('\\') { let c = r.chars().next()?; return Some((if c == ' ' { String::new() } else { md::esc(&c.to_string()) }, 1 + c.len_utf8())) }
            if let Some((t, n)) = marked(s, before, "``") { return Some((md::code(t), n)) }
            // :role:`chữ`
            if s.starts_with(':') && let Some((role, r)) = s[1..].split_once(":`") && !role.is_empty() && role.chars().all(|c| c.is_alphanumeric() || "-_:+.".contains(c)) {
                let e = r.find('`')?;
                let t = &r[..e];
                let label = t.rfind(" <").filter(|_| t.ends_with('>')).map_or(t.trim_start_matches(['~', '!']), |i| &t[..i]);
                let out = match role { "math" => format!("${t}$"), "sup" | "superscript" => format!("<sup>{}</sup>", md::esc(t)), "sub" | "subscript" => format!("<sub>{}</sub>", md::esc(t)), "strong" => md::wrap("**", &md::esc(t)), "emphasis" => md::wrap("*", &md::esc(t)), "ref" | "doc" | "term" | "abbr" => md::esc(label), _ => md::code(label) };
                return Some((out, role.len() + e + 4));
            }
            if let Some((t, n)) = marked(s, before, "**") { return Some((md::wrap("**", &md::esc(t)), n)) }
            if let Some((t, n)) = marked(s, before, "*") { return Some((md::wrap("*", &md::esc(t)), n)) }
            if s.starts_with('`') && !before.is_some_and(char::is_alphanumeric) && let Some(e) = s[1..].find('`') {
                let (t, rest) = (&s[1..1 + e], &s[e + 2..]);
                let tail = rest.bytes().take_while(|b| *b == b'_').count().min(2);
                if tail == 0 { return Some((md::wrap("*", &md::esc(t)), e + 2)) }
                let out = match t.rfind('<').filter(|_| t.ends_with('>')) {
                    Some(i) => { let to = &t[i + 1..t.len() - 1]; link(&md::esc(if i == 0 { to } else { t[..i].trim() }), to.strip_suffix('_').and_then(|k| self.targets.get(&k.to_lowercase())).map_or(to, |x| x)) }
                    None => self.targets.get(&t.to_lowercase()).map_or_else(|| md::esc(t), |to| link(&md::esc(t), to)),
                };
                return Some((out, e + 2 + tail));
            }
            if s.starts_with('|') && let Some(e) = s[1..].find('|') && let Some(x) = self.subs.get(&s[1..1 + e]) { return Some((md::esc(x), e + 2)) }
            if s.starts_with('[') && let Some(e) = s.find("]_") && s[1..e].chars().all(|c| c.is_alphanumeric() || "#*-_".contains(c)) && e > 1 { return Some((format!("[^{}]", s[1..e].trim_start_matches('#')), e + 2)) }
            if !before.is_some_and(char::is_alphanumeric) {
                let n = s.find(|c: char| !c.is_alphanumeric() && c != '-' && c != '.').unwrap_or(s.len());
                if n > 0 && s[n..].starts_with('_') && !s[n..].trim_start_matches('_').starts_with(char::is_alphanumeric) && let Some(to) = self.targets.get(&s[..n].to_lowercase()) { return Some((link(&md::esc(&s[..n]), to), n + s[n..].bytes().take_while(|b| *b == b'_').count())) }
            }
            bare(s, before).map(|n| (format!("<{}>", &s[..n]), n))
        })
    }

    fn nested(&mut self, v: &[String], deep: usize) -> String {
        self.blocks(&v.iter().map(String::as_str).collect::<Vec<_>>(), deep + 1).join("\n\n")
    }

    fn heading(&mut self, c: char, over: bool, text: &str) -> String {
        let n = self.levels.iter().position(|x| *x == (c, over)).unwrap_or_else(|| { self.levels.push((c, over)); self.levels.len() - 1 });
        format!("{} {}", "#".repeat((n + 1).min(6)), self.inline(text.trim()))
    }

    fn blocks(&mut self, l: &[&str], deep: usize) -> Vec<String> {
        let mut out = vec![];
        if deep > 40 { return vec![md::fence("", &l.join("\n"))] }
        let mut i = 0;
        while i < l.len() {
            let x = l[i];
            let t = x.trim();
            if t.is_empty() { i += 1; continue }
            let next = l.get(i + 1).copied().unwrap_or("");
            // Tiêu đề có gạch trên và dưới, hoặc chỉ gạch dưới.
            if let Some(c) = adornment(t).filter(|_| indent(x) == 0) {
                if !next.trim().is_empty() && l.get(i + 2).is_some_and(|b| adornment(b) == Some(c)) { let h = self.heading(c, true, next); out.push(h); i += 3; continue }
                if t.len() > 3 && !t.starts_with("..") && c != ':' && !(c == '=' && next.trim().len() > 1 && t.contains(' ')) { out.push("---".into()); i += 1; continue }
            }
            if indent(x) == 0 && adornment(next).is_some() && next.len() >= t.chars().count().min(3) && !x.starts_with("..") { let h = self.heading(adornment(next).unwrap(), false, t); out.push(h); i += 2; continue }
            if indent(x) > 0 { let (b, e) = indented(l, i, 0); let b = self.nested(&b, deep); out.push(md::quote(&b)); i = e; continue }
            if t == ".." || t.starts_with(".. ") { let (b, e) = indented(l, i + 1, 0); if let Some(x) = self.directive(t.trim_start_matches("..").trim(), &b, deep) { out.push(x) } i = e.max(i + 1); continue }
            if t == "::" { let (b, e) = indented(l, i + 1, 0); out.push(md::fence("", &joined(&b))); i = e.max(i + 1); continue }
            // Bảng kẻ khung và bảng đơn giản.
            if t.starts_with("+-") || t.starts_with("+=") {
                let e = (i..l.len()).find(|k| !l[*k].trim().starts_with(['+', '|'])).unwrap_or(l.len());
                let (mut rows, mut row): (Vec<Vec<String>>, Vec<String>) = (vec![], vec![]);
                for r in &l[i..e] {
                    if r.trim().starts_with('+') { if !row.is_empty() { rows.push(std::mem::take(&mut row)) } continue }
                    for (n, c) in r.trim().trim_matches('|').split('|').enumerate() { if row.len() <= n { row.push(String::new()) } row[n] = format!("{} {}", row[n], c.trim()).trim().into() }
                }
                out.push(md::table(&rows.iter().map(|r| r.iter().map(|c| self.inline(c)).collect()).collect::<Vec<_>>(), ""));
                i = e;
                continue;
            }
            if t.starts_with("==") && t.contains(' ') && t.chars().all(|c| c == '=' || c == ' ') {
                let mut at = vec![];
                let mut p = 0;
                for part in x.split(' ') { if !part.is_empty() { at.push(p) } p += part.len() + 1 }
                let (mut rows, mut k) = (vec![], i + 1);
                while k < l.len() && !(l[k].is_empty() && l[k - 1].starts_with("==") && k > i + 1) {
                    if !l[k].is_empty() && !l[k].starts_with("==") {
                        let c: Vec<char> = l[k].chars().collect();
                        rows.push(at.iter().enumerate().map(|(n, a)| { let e = at.get(n + 1).copied().unwrap_or(c.len()).min(c.len()); self.inline(c.get(*a.min(&e)..e).unwrap_or(&[]).iter().collect::<String>().trim()) }).collect::<Vec<_>>());
                    }
                    k += 1;
                }
                out.push(md::table(&rows, ""));
                i = k;
                continue;
            }
            if let Some((mark, n)) = bullet(t) {
                let mut items = vec![];
                let mut loose = false;
                while i < l.len() && let Some((m, k)) = bullet(l[i]).filter(|b| b.0.starts_with('-') == mark.starts_with('-')) {
                    let (rest, e) = indented(l, i + 1, 0);
                    let mut b = vec![l[i][k..].trim_start().to_string()];
                    if l.get(i + 1).is_some_and(|x| x.is_empty()) { b.push(String::new()) }
                    b.extend(rest);
                    let b = self.nested(&b, deep);
                    items.push(md::hang(&m, &b));
                    i = e;
                    while i < l.len() && l[i].is_empty() { i += 1; loose = loose || b.contains("\n\n") }
                }
                let _ = n;
                out.push(items.join(if loose { "\n\n" } else { "\n" }));
                continue;
            }
            // Trường `:tên: giá trị`.
            if let Some((k, v)) = field(t) {
                let (mut rows, mut kv) = (vec![], Some((k, v)));
                while let Some((k, v)) = kv {
                    let (rest, e) = indented(l, i + 1, 0);
                    rows.push(format!("- {} {}", md::wrap("**", &format!("{}:", md::esc(k))), self.inline(&format!("{v} {}", rest.join(" ")))));
                    i = e;
                    kv = l.get(i).and_then(|x| field(x));
                }
                out.push(rows.join("\n"));
                continue;
            }
            if t.starts_with(">>> ") { let e = (i..l.len()).find(|k| l[*k].is_empty()).unwrap_or(l.len()); out.push(md::fence("python", &l[i..e].join("\n"))); i = e; continue }
            // Định nghĩa: một dòng rồi khối lùi vào ngay dưới.
            if indent(next) > 0 && !t.ends_with("::") { let (b, e) = indented(l, i + 1, 0); let b = self.nested(&b, deep); out.push(format!("{}\n\n{}", md::wrap("**", &self.inline(t)), md::quote(&b))); i = e; continue }
            let e = (i..l.len()).find(|k| l[*k].is_empty()).unwrap_or(l.len());
            let mut p = l[i..e].iter().map(|x| x.trim()).collect::<Vec<_>>().join(" ");
            if t.starts_with("| ") { out.push(l[i..e].iter().map(|x| self.inline(x.trim_start_matches('|').trim())).collect::<Vec<_>>().join("\\\n")); i = e; continue }
            let literal = p.ends_with("::");
            if literal { p.truncate(p.len() - if p.ends_with(" ::") { 3 } else { 1 }) }
            out.push(md::para(&self.inline(&p)));
            i = e;
            if literal { let (b, e) = indented(l, i, 0); out.push(md::fence("", &joined(&b))); i = e.max(i) }
        }
        out
    }

    fn directive(&mut self, head: &str, body: &[String], deep: usize) -> Option<String> {
        if let Some(r) = head.strip_prefix('[') {
            let (k, t) = r.split_once(']')?;
            let b = self.inline(&format!("{t} {}", body.join(" ")));
            return Some(format!("[^{}]: {}", k.trim_start_matches('#'), b.trim()));
        }
        let (name, arg) = head.split_once("::")?;
        if name.contains(' ') && !name.starts_with('|') { return None }
        let arg = arg.trim();
        let options: HashMap<&str, &str> = body.iter().map_while(|l| field(l)).collect();
        let rest: Vec<String> = body.iter().skip_while(|l| field(l).is_some()).skip_while(|l| l.is_empty()).cloned().collect();
        Some(match name {
            "code-block" | "code" | "sourcecode" | "highlight" if !rest.is_empty() => md::fence(arg, &joined(&rest)),
            "parsed-literal" => md::fence("", &joined(&rest)),
            "math" => format!("$$\n{}\n$$", format!("{arg}\n{}", rest.iter().filter(|l| !l.is_empty()).cloned().collect::<Vec<_>>().join("\n")).trim()),
            "image" => format!("![{}](<{arg}>)", md::esc(options.get("alt").unwrap_or(&""))),
            "figure" => format!("![{}](<{arg}>)\n\n{}", md::esc(options.get("alt").unwrap_or(&"")), self.nested(&rest, deep)),
            "note" | "warning" | "tip" | "important" | "caution" | "danger" | "hint" | "attention" | "error" | "seealso" | "admonition" | "versionadded" | "versionchanged" | "deprecated" | "topic" => {
                let title = if matches!(name, "admonition" | "topic") { self.inline(arg) } else { let mut c = name.chars(); format!("{}{}", c.next()?.to_uppercase(), c.as_str()) };
                let first = if matches!(name, "admonition" | "topic") || arg.is_empty() { String::new() } else { format!("{}\n\n", self.inline(arg)) };
                let b = self.nested(&rest, deep);
                md::quote(format!("**{title}**\n\n{first}{b}").trim_end())
            }
            "list-table" => {
                let mut rows: Vec<Vec<String>> = vec![];
                for l in &rest {
                    let t = l.trim_start();
                    if let Some(c) = t.strip_prefix("* -") { rows.push(vec![c.trim().into()]) } else if let Some(c) = t.strip_prefix('-') { rows.last_mut()?.push(c.trim().into()) } else if let Some(c) = rows.last_mut().and_then(|r| r.last_mut()) { *c += " "; *c += t }
                }
                let rows: Vec<Vec<_>> = rows.iter().map(|r| r.iter().map(|c| self.inline(c)).collect()).collect();
                format!("{}\n\n{}", md::wrap("**", &self.inline(arg)), md::table(&rows, ""))
            }
            "csv-table" => match crate::sheet::csv(&format!("{}\n{}", options.get("header").unwrap_or(&""), joined(&rest))).body {
                crate::Body::Tables(mut t) => { let t = t.remove(0); let rows: Vec<Vec<_>> = std::iter::once(&t.head).chain(&t.rows).map(|r| r.iter().map(|c| self.inline(c.trim())).collect()).collect(); md::table(&rows, "") }
                _ => return None,
            },
            "rubric" => md::wrap("**", &self.inline(arg)),
            "toctree" => rest.iter().filter(|l| !l.is_empty()).map(|l| format!("- {}", md::esc(l))).collect::<Vec<_>>().join("\n"),
            "contents" | "highlight" | "include" | "index" | "meta" | "raw" | "currentmodule" | "module" => return None,
            _ if name.starts_with('|') => return None,
            _ => { let b = self.nested(&rest, deep); format!("{}\n\n{b}", if arg.is_empty() { String::new() } else { md::code(arg) }) }
        })
    }
}

fn field(l: &str) -> Option<(&str, &str)> {
    let (k, v) = l.trim().strip_prefix(':')?.split_once(':')?;
    (!k.is_empty() && !k.starts_with(' ') && !v.starts_with(['`', ':']) && (v.is_empty() || v.starts_with(' '))).then(|| (k, v.trim()))
}

/// Dấu danh sách ở đầu dòng, đổi sang Markdown, và số byte của nó.
fn bullet(l: &str) -> Option<(String, usize)> {
    let (m, _) = l.split_once(' ')?;
    if matches!(m, "-" | "*" | "+" | "•") { return Some(("- ".into(), m.len())) }
    let n = m.trim_start_matches('(').strip_suffix(['.', ')'])?;
    if n == "#" { return Some(("1. ".into(), m.len())) }
    (n.len() < 5 && n.bytes().all(|b| b.is_ascii_digit()) && !n.is_empty()).then(|| (format!("{n}. "), m.len()))
}

// ---- AsciiDoc ----

struct Adoc {
    vars: HashMap<String, String>,
}

pub fn asciidoc(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    Adoc { vars: HashMap::new() }.blocks(&lines, 0).join("\n\n")
}

impl Adoc {
    fn inline(&self, s: &str) -> String {
        inline(s, &mut |s, before| {
            if let Some(r) = s.strip_prefix('{') && let Some(e) = r.find('}') && let Some(v) = self.vars.get(&r[..e]) { return Some((md::esc(v), e + 2)) }
            for (m, k) in [("**", "**"), ("__", "*")] { if let Some(r) = s.strip_prefix(m) && let Some(e) = r.find(m).filter(|e| *e > 0) { return Some((md::wrap(k, &self.inline(&r[..e])), e + 4)) } }
            if let Some((t, n)) = marked(s, before, "``").or_else(|| marked(s, before, "`")) { return Some((md::code(t.trim_matches('+')), n)) }
            if let Some((t, n)) = marked(s, before, "+") { return Some((md::esc(t), n)) }
            if let Some((t, n)) = marked(s, before, "*") { return Some((md::wrap("**", &self.inline(t)), n)) }
            if let Some((t, n)) = marked(s, before, "_") { return Some((md::wrap("*", &self.inline(t)), n)) }
            if let Some((t, n)) = marked(s, before, "#") { return Some((self.inline(t), n)) }
            for (m, k) in [("^", "sup"), ("~", "sub")] { if let Some(r) = s.strip_prefix(m) && let Some(e) = r.find(m).filter(|e| *e > 0 && !r[..*e].contains(' ')) { return Some((format!("<{k}>{}</{k}>", md::esc(&r[..e])), e + 2)) } }
            if let Some(r) = s.strip_prefix("<<") && let Some(e) = r.find(">>") { let t = r[..e].split_once(',').map_or(&r[..e], |x| x.1); return Some((md::esc(t.trim()), e + 4)) }
            if !before.is_some_and(char::is_alphanumeric) {
                for m in ["stem:[", "latexmath:[", "asciimath:["] { if let Some(r) = s.strip_prefix(m) && let Some(e) = r.find(']') { return Some((format!("${}$", r[..e].trim()), m.len() + e + 1)) } }
                if let Some(r) = s.strip_prefix("footnote:[") && let Some(e) = r.find(']') { return Some((format!(" ({})", self.inline(&r[..e])), e + 11)) }
                for m in ["image:", "link:", "xref:", "kbd:", "btn:"] {
                    if let Some(r) = s.strip_prefix(m) && let Some(a) = r.find('[').filter(|a| !r[..*a].contains(' ')) && let Some(e) = r[a..].find(']') {
                        let (to, t) = (&r[..a], &r[a + 1..a + e]);
                        let label = if t.is_empty() { md::esc(to) } else { self.inline(t.trim_end_matches('^')) };
                        return Some((match m { "image:" => format!("![{}](<{to}>)", md::esc(t.split(',').next().unwrap_or(""))), "kbd:" | "btn:" => md::code(t), _ => link(&label, to) }, m.len() + a + e + 1));
                    }
                }
            }
            let n = bare(s, before)?;
            if s[n..].starts_with('[') && let Some(e) = s[n..].find(']') { return Some((link(&self.inline(s[n + 1..n + e].split(',').next().unwrap_or("").trim_end_matches('^')), &s[..n]), n + e + 1)) }
            Some((format!("<{}>", &s[..n]), n))
        })
    }

    fn blocks(&mut self, l: &[&str], deep: usize) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        if deep > 40 { return vec![md::fence("", &l.join("\n"))] }
        let (mut i, mut attrs, mut title) = (0, String::new(), String::new());
        while i < l.len() {
            let t = l[i].trim();
            if t.is_empty() { i += 1; continue }
            if t.starts_with("////") { i = (i + 1..l.len()).find(|k| l[*k].trim() == t).map_or(l.len(), |k| k + 1); continue }
            if t.starts_with("//") { i += 1; continue }
            if t.starts_with(':') && let Some((k, v)) = field(t) { self.vars.insert(k.trim_end_matches('!').into(), v.into()); i += 1; continue }
            if t.starts_with('[') && t.ends_with(']') { attrs = t[1..t.len() - 1].into(); i += 1; continue }
            if t.starts_with('.') && t.len() > 1 && !t.starts_with("..") && !t.starts_with(". ") { title = md::wrap("**", &self.inline(&t[1..])); i += 1; continue }
            let eq = t.bytes().take_while(|b| *b == b'=' || *b == b'#').count();
            if (1..7).contains(&eq) && t[eq..].starts_with(' ') { out.push(format!("{} {}", "#".repeat(eq), self.inline(t[eq..].trim()))); i += 1; (attrs, title) = Default::default(); continue }
            let (a, head) = (std::mem::take(&mut attrs), std::mem::take(&mut title));
            if !head.is_empty() { out.push(head) }
            let words: Vec<&str> = a.split(',').map(str::trim).collect();
            let admonition = words.first().and_then(|w| ["NOTE", "TIP", "IMPORTANT", "WARNING", "CAUTION"].into_iter().find(|x| x == w));
            // Khối có dấu mở và đóng.
            let fence = ["----", "....", "====", "____", "****", "++++", "|===", "```", "--", ",==="].into_iter().find(|f| t.starts_with(f) && (t == *f || *f == "```" || t.chars().all(|c| f.starts_with(c))));
            if let Some(f) = fence {
                let close = if f == "```" { "```" } else { t };
                let e = (i + 1..l.len()).find(|k| l[*k].trim() == close).unwrap_or(l.len());
                let body = &l[(i + 1).min(e)..e];
                i = (e + 1).min(l.len()).max(i + 1);
                let lang = if f == "```" { t.trim_start_matches('`') } else if words[0] == "source" { words.get(1).copied().unwrap_or("") } else { "" };
                out.push(match f {
                    "----" | "...." | "```" => if words[0].starts_with("mermaid") { md::fence("mermaid", &body.join("\n")) } else { md::fence(lang, &body.join("\n")) },
                    "++++" if words[0].contains("stem") || words[0].contains("math") => format!("$$\n{}\n$$", body.join("\n").trim()),
                    "++++" => md::fence("html", &body.join("\n")),
                    "|===" | ",===" => self.table(body, &a),
                    "--" if admonition.is_none() => self.blocks(body, deep + 1).join("\n\n"),
                    _ => { let b = self.blocks(body, deep + 1).join("\n\n"); md::quote(&admonition.map_or(b.clone(), |x| format!("**{x}**\n\n{b}"))) }
                });
                continue;
            }
            if t == "'''" || t == "---" { out.push("---".into()); i += 1; continue }
            if t == "<<<" || t.starts_with("toc::") { i += 1; continue }
            if let Some(r) = t.strip_prefix("image::") && let Some((to, alt)) = r.split_once('[') { out.push(format!("![{}](<{to}>)", md::esc(alt.trim_end_matches(']').split(',').next().unwrap_or("").trim_matches('"')))); i += 1; continue }
            if let Some(r) = t.strip_prefix("include::") { out.push(format!("*→ {}*", md::esc(r.split('[').next().unwrap_or("")))); i += 1; continue }
            // Danh sách: số dấu `*` hoặc `.` là mức lùi.
            if item(t).is_some() {
                let (mut rows, mut pads): (Vec<String>, Vec<(char, usize, usize)>) = (vec![], vec![]);
                while i < l.len() {
                    let x = l[i].trim();
                    if let Some((c, n, text)) = item(x) {
                        while pads.last().is_some_and(|p| (p.0, p.1) != (c, n)) && pads.iter().any(|p| (p.0, p.1) == (c, n)) { pads.pop(); }
                        if pads.last().is_none_or(|p| (p.0, p.1) != (c, n)) { pads.push((c, n, if c == '.' { 3 } else { 2 })) }
                        let pad: usize = pads[..pads.len() - 1].iter().map(|p| p.2).sum();
                        let text = text.replacen("[ ] ", "\u{1}", 1).replacen("[x] ", "\u{2}", 1).replacen("[*] ", "\u{2}", 1);
                        rows.push(format!("{}{}{}", " ".repeat(pad), if c == '.' { "1. " } else { "- " }, self.inline(&text).replace('\u{1}', "[ ] ").replace('\u{2}', "[x] ")));
                        i += 1;
                    } else if x == "+" {
                        let e = l[i + 1..].iter().scan(None::<&str>, |f, x| { let x = x.trim(); if let Some(o) = f { if x == *o { *f = None } return Some(true) } if matches!(x, "----" | "...." | "====") { *f = Some(x) } Some(!x.is_empty() && item(x).is_none()) }).take_while(|x| *x).count();
                        let b = self.blocks(&l[i + 1..i + 1 + e], deep + 1).join("\n\n");
                        let pad: usize = pads.iter().map(|p| p.2).sum();
                        rows.push(format!("\n{}\n", md::hang(&" ".repeat(pad), &b)));
                        i += 1 + e;
                    } else if x.is_empty() {
                        if l.get(i + 1).is_some_and(|n| item(n.trim()).is_some()) { i += 1 } else { break }
                    } else if x.starts_with(['[', '|', '=']) || x.starts_with("----") {
                        break;
                    } else {
                        if let Some(r) = rows.last_mut() { *r += " "; *r += &self.inline(x) }
                        i += 1;
                    }
                }
                out.push(rows.join("\n"));
                continue;
            }
            if let Some((k, v)) = t.split_once(":: ").or_else(|| t.strip_suffix("::").map(|k| (k, ""))) { out.push(format!("{} {}", md::wrap("**", &self.inline(k)), self.inline(v))); i += 1; continue }
            if l[i].starts_with(' ') { let (b, e) = indented(l, i, 0); out.push(md::fence("", &joined(&b))); i = e.max(i + 1); continue }
            let e = (i + 1..l.len()).find(|k| { let x = l[*k].trim(); x.is_empty() || x.starts_with("----") || x.starts_with("|===") || x.starts_with("====") }).unwrap_or(l.len());
            let p = l[i..e].iter().map(|x| x.trim()).filter(|x| !x.starts_with("//")).map(|x| x.strip_suffix(" +").map_or(format!("{} ", self.inline(x)), |x| format!("{}\\\n", self.inline(x)))).collect::<String>();
            let p = md::para(&p);
            let lead = ["NOTE", "TIP", "IMPORTANT", "WARNING", "CAUTION"].into_iter().find_map(|x| Some((x, p.strip_prefix(x)?.strip_prefix(": ")?.to_string())));
            out.push(match (lead, admonition) {
                (Some((x, r)), _) => md::quote(&format!("**{x}**\n\n{r}")),
                (None, Some(x)) => md::quote(&format!("**{x}**\n\n{p}")),
                _ if words[0] == "quote" || words[0] == "verse" => md::quote(&p),
                _ if words[0] == "source" || words[0] == "listing" => md::fence(words.get(1).unwrap_or(&""), &l[i..e].join("\n")),
                _ => p,
            });
            i = e;
        }
        out
    }

    fn table(&self, body: &[&str], attrs: &str) -> String {
        let cells = |l: &str| l.split('|').skip(1).map(|c| c.trim().to_string()).collect::<Vec<_>>();
        // Số cột: từ `cols`, hoặc từ dòng đầu có ô.
        let spec = attrs.split_once("cols=").map(|x| x.1).map(|c| if let Some(q) = c.strip_prefix('"') { q.split('"').next().unwrap_or("") } else { c.split(',').next().unwrap_or("") });
        let n = spec.map(|c| c.split_once('*').and_then(|x| x.0.trim().parse().ok()).unwrap_or(c.split([',', ';']).count())).or_else(|| body.iter().find(|l| l.contains('|')).map(|l| cells(l).len())).unwrap_or(1).max(1);
        let mut all: Vec<String> = vec![];
        for l in body {
            if !l.trim_start().starts_with('|') && !l.contains(" |") { if let Some(c) = all.last_mut() { *c += " "; *c += l.trim() } continue }
            all.extend(cells(l));
        }
        let rows: Vec<Vec<String>> = all.chunks(n).map(|r| r.iter().map(|c| self.inline(c.trim())).collect()).collect();
        md::table(&rows, "")
    }
}

/// Mục danh sách AsciiDoc: loại dấu, mức và chữ.
fn item(t: &str) -> Option<(char, usize, &str)> {
    let c = t.chars().next().filter(|c| "*.-".contains(*c))?;
    let n = t.chars().take_while(|x| *x == c).count();
    (n < 7 && (c != '-' || n == 1) && t[n..].starts_with(' ')).then(|| (c, n, t[n..].trim()))
}

// ---- Org ----

fn org_inline(s: &str) -> String {
    inline(s, &mut |s, before| {
        if let Some(r) = s.strip_prefix("[[") && let Some(e) = r.find("]]") {
            let (to, t) = r[..e].split_once("][").map_or((&r[..e], None), |x| (x.0, Some(x.1)));
            let to = to.strip_prefix("file:").unwrap_or(to);
            let picture = t.is_none() && ["png", "jpg", "jpeg", "gif", "svg", "webp"].iter().any(|x| to.to_lowercase().ends_with(&format!(".{x}")));
            let inner = !to.contains(['/', '.', ':']) || to.starts_with(['*', '#']);
            return Some((if picture { format!("![](<{to}>)") } else if inner { md::esc(t.unwrap_or(to)) } else { link(&t.map_or_else(|| md::esc(to), org_inline), to) }, e + 4));
        }
        if let Some(r) = s.strip_prefix("[fn:") && let Some(e) = r.find(']') && !r[..e].contains(':') { return Some((format!("[^{}]", &r[..e]), e + 5)) }
        for m in ["=", "~"] { if let Some((t, n)) = marked(s, before, m) { return Some((md::code(t), n)) } }
        for (m, k) in [("*", "**"), ("/", "*"), ("+", "~~")] { if let Some((t, n)) = marked(s, before, m) { return Some((md::wrap(k, &org_inline(t)), n)) } }
        if let Some((t, n)) = marked(s, before, "_") { return Some((org_inline(t), n)) }
        if let Some((t, n)) = marked(s, before, "$") { return Some((format!("${t}$"), n)) }
        for (a, b) in [("\\(", "\\)")] { if let Some(r) = s.strip_prefix(a) && let Some(e) = r.find(b) { return Some((format!("${}$", r[..e].trim()), e + 4)) } }
        bare(s, before).map(|n| (format!("<{}>", &s[..n]), n))
    })
}

pub fn org(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    org_blocks(&lines, 0).join("\n\n")
}

fn org_blocks(l: &[&str], deep: usize) -> Vec<String> {
    let mut out = vec![];
    if deep > 40 { return vec![md::fence("", &l.join("\n"))] }
    let mut i = 0;
    while i < l.len() {
        let t = l[i].trim();
        let low = t.to_lowercase();
        if t.is_empty() { i += 1; continue }
        let stars = l[i].bytes().take_while(|b| *b == b'*').count();
        if stars > 0 && l[i][stars..].starts_with(' ') {
            let mut h = l[i][stars..].trim();
            // Bỏ nhãn `:a:b:` ở cuối.
            if h.ends_with(':') && let Some(k) = h.rfind(" :") && !h[k + 1..].contains(' ') { h = h[..k].trim() }
            let state = ["TODO", "DONE", "NEXT", "WAITING"].into_iter().find(|s| h.starts_with(&format!("{s} ")));
            let h = state.map_or(org_inline(h), |s| format!("`{s}` {}", org_inline(h[s.len()..].trim())));
            out.push(format!("{} {h}", "#".repeat((stars + 1).min(6))));
            i += 1;
            continue;
        }
        if let Some(r) = low.strip_prefix("#+begin_") {
            let kind = r.split_whitespace().next().unwrap_or("").to_string();
            let end = format!("#+end_{kind}");
            let e = (i + 1..l.len()).find(|k| l[*k].trim().to_lowercase().starts_with(&end)).unwrap_or(l.len());
            let body = &l[(i + 1).min(e)..e];
            out.push(match kind.as_str() {
                "src" => { let (b, _) = indented(body, 0, 0); let b = if b.len() == body.len() { joined(&b) } else { body.join("\n") }; md::fence(t.split_whitespace().nth(1).unwrap_or(""), &b) }
                "quote" | "verse" | "center" | "abstract" => md::quote(&org_blocks(body, deep + 1).join("\n\n")),
                "comment" => String::new(),
                _ => md::fence("", &body.join("\n")),
            });
            i = (e + 1).min(l.len());
            continue;
        }
        if let Some(r) = low.strip_prefix("#+") {
            let v = t[2..].split_once(':').map_or("", |x| x.1).trim();
            if r.starts_with("title:") { out.push(format!("# {}", org_inline(v))) } else if r.starts_with("author:") || r.starts_with("date:") || r.starts_with("subtitle:") { out.push(md::para(&org_inline(v))) } else if r.starts_with("caption:") { out.push(md::wrap("*", &org_inline(v))) }
            i += 1;
            continue;
        }
        if t.starts_with("# ") || t == "#" { i += 1; continue }
        if t.starts_with(':') && t.ends_with(':') && t.len() > 2 && !t.contains(' ') { i = (i + 1..l.len()).find(|k| l[*k].trim().eq_ignore_ascii_case(":end:")).map_or(i + 1, |k| k + 1); continue }
        if ["scheduled:", "deadline:", "closed:"].iter().any(|k| low.starts_with(k)) { out.push(md::code(t)); i += 1; continue }
        if t.starts_with('|') {
            let e = (i..l.len()).find(|k| !l[*k].trim().starts_with('|')).unwrap_or(l.len());
            let rows: Vec<Vec<_>> = l[i..e].iter().map(|r| r.trim()).filter(|r| !r.starts_with("|-")).map(|r| r.trim_matches('|').split('|').map(|c| org_inline(c.trim())).collect()).collect();
            out.push(md::table(&rows, ""));
            i = e;
            continue;
        }
        if t.starts_with(": ") || t == ":" { let e = (i..l.len()).find(|k| !l[*k].trim().starts_with(':')).unwrap_or(l.len()); out.push(md::fence("", &l[i..e].iter().map(|x| x.trim().trim_start_matches(':').strip_prefix(' ').unwrap_or("")).collect::<Vec<_>>().join("\n"))); i = e; continue }
        if t.len() > 4 && t.bytes().all(|b| b == b'-') { out.push("---".into()); i += 1; continue }
        if t.starts_with("\\[") || t.starts_with("\\begin{") || t.starts_with("$$") {
            let e = (i..l.len()).find(|k| *k > i && l[*k].trim().is_empty()).unwrap_or(l.len());
            let b = l[i..e].join("\n");
            out.push(format!("$$\n{}\n$$", b.trim().trim_start_matches("\\[").trim_end_matches("\\]").trim_matches('$').trim()));
            i = e;
            continue;
        }
        if let Some(r) = t.strip_prefix("[fn:") && let Some((k, v)) = r.split_once("] ") { out.push(format!("[^{k}]: {}", org_inline(v))); i += 1; continue }
        if bullet(t).is_some() {
            let (mut rows, mut pads): (Vec<String>, Vec<(usize, usize)>) = (vec![], vec![]);
            while i < l.len() && !l[i].trim().is_empty() {
                let (x, at) = (l[i].trim(), indent(l[i]));
                if at == 0 && l[i].starts_with('*') || x.starts_with("#+") || x.starts_with('|') { break }
                // Dòng thường không lùi sâu hơn dấu đầu dòng thì đã ra khỏi danh sách.
                if bullet(x).is_none() && pads.first().is_some_and(|p| at <= p.0) { break }
                if let Some((m, n)) = bullet(x) {
                    while pads.last().is_some_and(|p| p.0 >= at) { pads.pop(); }
                    let pad: usize = pads.iter().map(|p| p.1).sum();
                    pads.push((at, m.len()));
                    let mut text = x[n..].trim();
                    let mut done = "";
                    for (a, b) in [("[ ] ", "[ ] "), ("[X] ", "[x] "), ("[-] ", "[ ] ")] { if let Some(r) = text.strip_prefix(a) { (text, done) = (r, b) } }
                    let body = text.split_once(" :: ").map_or_else(|| org_inline(text), |(k, v)| format!("{} {}", md::wrap("**", &org_inline(k)), org_inline(v)));
                    rows.push(format!("{}{m}{done}{body}", " ".repeat(pad)));
                } else if let Some(r) = rows.last_mut() {
                    *r += " ";
                    *r += &org_inline(x);
                }
                i += 1;
            }
            out.push(rows.join("\n"));
            continue;
        }
        let e = (i + 1..l.len()).find(|k| { let x = l[*k].trim(); x.is_empty() || x.starts_with("#+") || x.starts_with('|') || l[*k].starts_with("* ") || bullet(x).is_some() }).unwrap_or(l.len());
        out.push(md::para(&l[i..e].iter().map(|x| x.trim().strip_suffix("\\\\").map_or_else(|| format!("{} ", org_inline(x.trim())), |x| format!("{}\\\n", org_inline(x)))).collect::<String>()));
        i = e;
    }
    out.retain(|b| !b.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has(m: &str, parts: &[&str]) {
        for p in parts { assert!(m.contains(p), "thiếu {p:?} trong:\n{m}") }
    }

    #[test]
    fn reads_rst() {
        let m = rst("Tựa\n===\n\nChữ **đậm**, *nghiêng*, ``mã_x`` và `trang <https://a.b>`_, xem docs_.\n\nCon\n---\n\n- một\n- hai\n\n  - ba\n\n1. x\n2. y\n\nVí dụ::\n\n    a = 1\n\n.. code-block:: python\n   :linenos:\n\n   print(1)\n\n.. note:: Nhớ nhé\n\n.. image:: a.png\n   :alt: Ảnh\n\n.. _docs: https://d.e\n\n+----+----+\n| a  | b  |\n+====+====+\n| 1  | 2  |\n+----+----+\n\n=== ===\nx   y\n=== ===\n1   2\n=== ===\n\nhết :math:`x^2`");
        has(&m, &["# Tựa", "Chữ **đậm**, *nghiêng*, `mã_x` và [trang](<https://a.b>), xem [docs](<https://d.e>).", "## Con", "- một", "- hai\n\n  - ba", "1. x\n2. y", "Ví dụ:\n\n```\na = 1\n```", "```python\nprint(1)\n```", "> **Note**\n>\n> Nhớ nhé", "![Ảnh](<a.png>)", "| a | b |\n| --- | --- |\n| 1 | 2 |", "| x | y |\n| --- | --- |\n| 1 | 2 |", "hết $x^2$"]);
    }

    #[test]
    fn reads_asciidoc() {
        let m = asciidoc("= Tựa\n:ten: Esu\n\nChào *{ten}* và _bạn_, `mã`, https://a.b[trang].\n\n== Mục\n\n* một\n** con\n* hai\n\nRồi:\n\n. x\n. y\n\n[source,rust]\n----\nlet a = 1;\n----\n\nNOTE: Chú ý.\n\n[cols=\"1,1\"]\n|===\n|a |b\n\n|1\n|2\n|===\n\nimage::a.png[Ảnh]");
        has(&m, &["# Tựa", "Chào *", "Esu", "*bạn*, `mã`, [trang](<https://a.b>).", "## Mục", "- một\n  - con\n- hai", "1. x\n1. y", "```rust\nlet a = 1;\n```", "> **NOTE**\n>\n> Chú ý.", "| a | b |\n| --- | --- |\n| 1 | 2 |", "![Ảnh](<a.png>)"]);
    }

    #[test]
    fn reads_org() {
        assert_eq!(org("- a\n  tiếp\n| x |\n- b\nngoài"), "- a tiếp\n\n| x |\n| --- |\n\n- b\n\nngoài");
        let m = org("#+TITLE: Tựa\n* TODO Việc :nhãn:\n:PROPERTIES:\n:ID: x\n:END:\nChữ *đậm* /nghiêng/ =mã= [[https://a.b][trang]] và 1/2.\n- [X] xong\n  - con\n- chưa\n#+BEGIN_SRC python\nx = 1\n#+END_SRC\n| a | b |\n|---+---|\n| 1 | 2 |\n[[file:a.png]]");
        has(&m, &["# Tựa", "## `TODO` Việc", "Chữ **đậm** *nghiêng* `mã` [trang](<https://a.b>) và 1/2.", "- [x] xong\n  - con\n- chưa", "```python\nx = 1\n```", "| a | b |\n| --- | --- |\n| 1 | 2 |", "![](<a.png>)"]);
        assert!(!m.contains("PROPERTIES"));
    }

    #[test]
    fn broken_input_ends() {
        for s in ["::", "..", ".. note::", "===", "+-", "= ", "----", "|===", "* ", "+", "[", "#+begin_src", ":a:", "- ", "`", "**", "`ế", ":x:`ế", "* a\n+\n----\nx", ".. |a| replace:: b\n|a|", "\\", "ế\n==", "=== ===\nế"] {
            (rst(s), asciidoc(s), org(s));
        }
    }
}
