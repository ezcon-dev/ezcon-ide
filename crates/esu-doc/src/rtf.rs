//! RTF thành Markdown: chữ, đậm, nghiêng, đoạn và bảng đơn giản.
use crate::md;
use anyhow::{Result, bail};
use encoding_rs::Encoding;

#[derive(Clone, Copy, Default, PartialEq)]
struct Style {
    bold: bool,
    italic: bool,
    skip: bool,
    /// Số ký tự thay thế đi sau `\u`.
    alt: usize,
}

struct Out {
    blocks: Vec<String>,
    line: String,
    run: String,
    style: Style,
    row: Vec<String>,
    rows: Vec<Vec<String>>,
    table: bool,
}

impl Out {
    fn cut(&mut self) {
        let t = md::esc(&std::mem::take(&mut self.run));
        let t = if self.style.italic { md::wrap("*", &t) } else { t };
        self.line += &if self.style.bold { md::wrap("**", &t) } else { t };
    }

    fn paragraph(&mut self) {
        self.cut();
        if self.table { self.line.push(' '); return }
        self.end_table();
        let p = md::para(&std::mem::take(&mut self.line));
        if !p.is_empty() { self.blocks.push(p) }
    }

    fn end_table(&mut self) {
        let rows = std::mem::take(&mut self.rows);
        if !rows.is_empty() { self.blocks.push(md::table(&rows, "")) }
    }

    fn put(&mut self, s: &Style, t: &str) {
        if s.skip { return }
        if (s.bold, s.italic) != (self.style.bold, self.style.italic) {
            self.cut();
            self.style = *s;
        }
        self.run += t;
    }
}

pub fn read(b: &[u8]) -> Result<String> {
    if !b.starts_with(b"{\\rtf") {
        bail!("File RTF bị hỏng");
    }
    let mut enc: &'static Encoding = encoding_rs::WINDOWS_1252;
    let mut o = Out { blocks: vec![], line: String::new(), run: String::new(), style: Style::default(), row: vec![], rows: vec![], table: false };
    let (mut s, mut stack, mut i, mut raw, mut high) = (Style { alt: 1, ..Style::default() }, vec![], 0, vec![], None::<u16>);
    let mut pass = 0;
    while i < b.len() {
        // Byte `\'hh` liền nhau có thể là một chữ nhiều byte.
        if !raw.is_empty() && !b[i..].starts_with(b"\\'") {
            let t = enc.decode_without_bom_handling(&raw).0.into_owned();
            raw.clear();
            o.put(&s, &t);
        }
        match b[i] {
            b'{' => { stack.push(s); pass = 0; i += 1 }
            b'}' => { if let Some(x) = stack.pop() { s = x } pass = 0; i += 1 }
            b'\r' | b'\n' => i += 1,
            b'\\' => {
                i += 1;
                let Some(&c) = b.get(i) else { break };
                if !c.is_ascii_alphabetic() {
                    i += 1;
                    match c {
                        b'\'' => {
                            let v = b.get(i..i + 2).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok());
                            i += 2;
                            if pass > 0 { pass -= 1 } else if let Some(v) = v && !s.skip { raw.push(v) }
                        }
                        b'*' => s.skip = true,
                        b'~' => o.put(&s, "\u{a0}"),
                        b'_' => o.put(&s, "-"),
                        b'\\' | b'{' | b'}' => o.put(&s, std::str::from_utf8(&[c])?),
                        b'\n' | b'\r' if !s.skip => o.paragraph(),
                        _ => {}
                    }
                    continue;
                }
                let from = i;
                while i < b.len() && b[i].is_ascii_alphabetic() { i += 1 }
                let word = std::str::from_utf8(&b[from..i])?;
                let from = i;
                if b.get(i) == Some(&b'-') { i += 1 }
                while i < b.len() && b[i].is_ascii_digit() { i += 1 }
                let n = std::str::from_utf8(&b[from..i])?.parse::<i32>().ok();
                if b.get(i) == Some(&b' ') { i += 1 }
                match word {
                    "fonttbl" | "colortbl" | "stylesheet" | "info" | "pict" | "header" | "footer" | "headerl" | "headerr" | "footerl" | "footerr" | "object" | "listtable" | "listoverridetable" | "fldinst" | "themedata" | "datastore" | "generator" | "pntext" | "footnote" => s.skip = true,
                    "bin" => i = i.saturating_add(n.unwrap_or(0).max(0) as usize).min(b.len()),
                    "ansicpg" => enc = match n { Some(1258) => encoding_rs::WINDOWS_1258, Some(1250) => encoding_rs::WINDOWS_1250, Some(1251) => encoding_rs::WINDOWS_1251, Some(932) => encoding_rs::SHIFT_JIS, Some(936) => encoding_rs::GBK, Some(949) => encoding_rs::EUC_KR, Some(950) => encoding_rs::BIG5, Some(65001) => encoding_rs::UTF_8, _ => enc },
                    "uc" => s.alt = n.unwrap_or(1).clamp(0, 8) as usize,
                    "u" => {
                        let v = n.unwrap_or(0) as u16;
                        pass = s.alt;
                        match (high.take(), v) {
                            (_, 0xd800..0xdc00) => high = Some(v),
                            (Some(h), 0xdc00..0xe000) => { let t = String::from_utf16_lossy(&[h, v]); o.put(&s, &t) }
                            _ => { let t = String::from_utf16_lossy(&[v]); o.put(&s, &t) }
                        }
                    }
                    _ if s.skip => {}
                    "b" => s.bold = n != Some(0),
                    "i" => s.italic = n != Some(0),
                    "plain" => (s.bold, s.italic) = (false, false),
                    "par" | "sect" | "page" => o.paragraph(),
                    "pard" => { if o.table && o.row.is_empty() && o.line.trim().is_empty() && o.run.trim().is_empty() { o.table = false } }
                    "intbl" => o.table = true,
                    "cell" => { o.cut(); let c = std::mem::take(&mut o.line); o.row.push(c.trim().into()) }
                    "row" => { let r = std::mem::take(&mut o.row); o.rows.push(r); o.table = false }
                    "line" => { o.cut(); o.line += "\\\n" }
                    "tab" => o.put(&s, " "),
                    "emdash" => o.put(&s, "—"),
                    "endash" => o.put(&s, "–"),
                    "bullet" => o.put(&s, "•"),
                    "lquote" => o.put(&s, "‘"),
                    "rquote" => o.put(&s, "’"),
                    "ldblquote" => o.put(&s, "“"),
                    "rdblquote" => o.put(&s, "”"),
                    _ => {}
                }
            }
            c => {
                i += 1;
                if pass > 0 { pass -= 1 } else if c.is_ascii() { o.put(&s, char::from(c).encode_utf8(&mut [0; 4])) } else if !s.skip { raw.push(c) }
            }
        }
    }
    o.table = false;
    o.paragraph();
    o.end_table();
    Ok(o.blocks.join("\n\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_text_style_and_tables() {
        let r = br"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0 Arial;}}{\*\x y}Xin ch\u224?o \b \'e9m\b0  th\u7871?\par 1. *a*\par
\trowd\intbl m\u7897?t\cell hai\cell\row\pard sau\par}";
        assert_eq!(read(r).unwrap(), "Xin chào **ém** thế\n\n1\\. \\*a\\*\n\n| một | hai |\n| --- | --- |\n\nsau");
        assert!(read(b"x").is_err());
        for b in [&b"{\\rtf1\\'"[..], b"{\\rtf1\\u", b"{\\rtf1\\bin99999999999 ", b"{\\rtf1}}}}", b"{\\rtf1\\u-10179?\\u-8704?"] { read(b).unwrap(); }
    }
}
