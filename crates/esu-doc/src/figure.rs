//! Công thức toán và sơ đồ Mermaid thành SVG.
use anyhow::{Result, anyhow};
use mermaid_rs_renderer::{RenderOptions, Theme};
use ratex_layout::{LayoutOptions, layout, to_display_list};
use ratex_svg::{SvgOptions, render_to_svg};
use ratex_types::{color::Color, display_item::DisplayItem, math_style::MathStyle};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// Hình vẽ kèm kích thước, tính theo cỡ chữ (em).
pub struct Figure {
    pub svg: String,
    pub width: f32,
    /// Phần trên và phần dưới đường chân chữ.
    pub above: f32,
    pub below: f32,
}

/// Cỡ chữ trong SVG; đủ lớn để nét khi phóng.
const EM: f64 = 32.;

/// `ink` là màu chữ `0xRRGGBB`.
pub fn math(tex: &str, block: bool, ink: u32) -> Result<Figure> {
    // Tài liệu là dữ liệu lạ: thư viện lỗi thì chỉ công thức đó hiện dạng chữ.
    catch_unwind(AssertUnwindSafe(|| {
        let nodes = ratex_parser::parser::parse(&letters(&number_last(tex))).map_err(|e| anyhow!("{e:?}"))?;
        let part = |s: u32| (ink >> s & 255) as f32 / 255.;
        let color = Color { r: part(16), g: part(8), b: part(0), a: 1. };
        let options = LayoutOptions::default().with_style(if block { MathStyle::Display } else { MathStyle::Text }).with_color(color);
        let mut list = to_display_list(&layout(&nodes, &options));
        let (marks, top, low) = marks(&mut list.items, color);
        let (over, under) = ((-top).max(0.) * EM, (low - list.height - list.depth).max(0.) * EM);
        let (w, h) = (list.width * EM, (list.height + list.depth) * EM);
        if !(w > 0. && h > 0. && w < 20_000. && h < 20_000.) {
            return Err(anyhow!("Công thức rỗng hoặc quá lớn"));
        }
        // Nét chữ có thể lấn ra ngoài khung một chút.
        let pad = EM / 16.;
        let svg = render_to_svg(&list, &SvgOptions { font_size: EM, padding: pad, stroke_width: EM / 26., embed_glyphs: true, font_dir: String::new() });
        let svg = if marks.is_empty() { svg } else {
            let body = &svg[svg.find('>').map_or(0, |i| i + 1)..svg.rfind("</svg>").unwrap_or(svg.len())];
            let (w, h) = (w + 2. * pad, h + 2. * pad + over + under);
            format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 {} {w} {h}" width="{w}pt" height="{h}pt">{body}<g transform="translate({pad} {pad}) scale({EM})" fill="none" stroke="#{:06x}" stroke-width=".045" stroke-linecap="round">{marks}</g></svg>"##, -over, ink & 0xffffff)
        };
        let em = |v: f64| ((v + pad) / EM) as f32;
        Ok(Figure { svg, width: ((w + 2. * pad) / EM) as f32, above: em(list.height * EM + over), below: em(list.depth * EM + under) })
    })).unwrap_or_else(|_| Err(anyhow!("Không dựng được công thức")))
}

/// Số thứ tự của cả công thức (`\\tag` nằm ngoài mọi khối) bị thư viện vẽ dính vào chữ cuối.
fn number_last(tex: &str) -> String {
    let Some(from) = tex.rfind("\\tag{").filter(|i| !tex[*i..].contains("\\end{")) else { return tex.into() };
    let mut deep = 0;
    let Some(to) = tex[from..].char_indices().find_map(|(i, c)| {
        deep += match c { '{' => 1, '}' => -1, _ => 0 };
        (c == '}' && deep == 0).then_some(from + i)
    }) else { return tex.into() };
    format!("{}{}\\qquad\\text{{({})}}", &tex[..from], &tex[to + 1..], &tex[from + 5..to])
}

/// Phông toán không có móc, dấu hỏi, dấu nặng và chữ đ. Những chữ đó được dựng bằng chữ gốc
/// tô một màu đánh dấu, rồi `marks` vẽ thêm phần còn thiếu.
const FLAG: u32 = 0x010100;
const HORN: u32 = 1;
const HOOK: u32 = 2;
const DOT: u32 = 4;
const BAR: u32 = 8;

fn letters(tex: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    let mut out = String::with_capacity(tex.len());
    for c in tex.nfc() {
        let (mut plain, mut add) = (String::new(), 0);
        match c {
            'đ' | 'Đ' => { plain.push(if c == 'đ' { 'd' } else { 'D' }); add = BAR }
            'ơ' | 'Ơ' | 'ư' | 'Ư' | '\u{1ea0}'..='\u{1ef9}' => for x in std::iter::once(c).nfd() {
                match x { '\u{31b}' => add |= HORN, '\u{309}' => add |= HOOK, '\u{323}' => add |= DOT, _ => plain.push(x) }
            },
            _ => {}
        }
        if add == 0 { out.push(c); continue }
        if plain == "i" && add == HOOK { plain = "ı".into() }
        let gap = if add & HORN > 0 { "\\kern0.08em " } else { "" };
        out += &format!("{{\\textcolor{{#{:06x}}}{{{}}}{gap}}}", FLAG | add, plain.nfc().collect::<String>());
    }
    out
}

/// Nét vẽ thêm cho chữ có màu đánh dấu, cùng mép trên và mép dưới của chúng. Đơn vị là em.
fn marks(items: &mut [DisplayItem], ink: Color) -> (String, f64, f64) {
    use std::fmt::Write as _;
    let (mut out, mut top, mut low) = (String::new(), f64::MAX, f64::MIN);
    for i in 0..items.len() {
        let DisplayItem::GlyphPath { x, y, scale, char_code, color, .. } = &mut items[i] else { continue };
        let n = |v: f32| (v * 255.).round() as u32;
        let add = (n(color.r) << 16 | n(color.g) << 8 | n(color.b)) ^ FLAG;
        if add == 0 || add > 15 { continue }
        *color = ink;
        let (x, y, s) = (*x, *y, *scale);
        let Some(c) = char::from_u32(*char_code).filter(|c| c.is_alphabetic() && *char_code < 0x250) else { continue };
        let accented = matches!(items.get(i + 1), Some(DisplayItem::GlyphPath { char_code: 0x2c0..=0x2ff, .. }));
        let wide = match c { 'a' | 'o' => 0.5, 'e' => 0.444, 'i' | 'ı' => 0.278, 'u' => 0.556, 'y' => 0.528, 'd' => 0.556, 'A' | 'U' | 'Y' => 0.75, 'E' => 0.681, 'I' => 0.361, _ => 0.77 };
        let big = c.is_uppercase();
        let mut put = |px: f64, py: f64, d: &str| {
            let _ = write!(out, r#"<path transform="translate({} {}) scale({s})" d="{d}"/>"#, x + px * s, y + py * s);
            top = top.min(y + (py - 0.24) * s);
            low = low.max(y + (py + 0.05) * s);
        };
        if add & HORN > 0 {
            let (px, py) = match c { 'o' => (0.4, -0.38), 'u' => (0.46, -0.41), 'O' => (0.66, -0.58), _ => (0.7, -0.65) };
            put(px, py, "M0 0C.1 .01 .17 -.05 .13 -.14");
        }
        if add & HOOK > 0 {
            let py = -(if big { 0.74 } else { 0.5 }) - if accented { 0.2 } else { 0. };
            put(wide / 2., py, "M-.07 -.13C-.05 -.21 .09 -.2 .07 -.11C.06 -.06 0 -.07 0 0");
        }
        if add & DOT > 0 { put(wide * if c == 'y' { 0.75 } else { 0.5 }, 0.15, "M-.02 0A.02 .02 0 1 0 .02 0A.02 .02 0 1 0 -.02 0"); }
        if add & BAR > 0 { if big { put(0.03, -0.35, "M0 0H.33") } else { put(0.27, -0.58, "M0 0H.29") } }
    }
    (out, top, low)
}

pub fn mermaid(source: &str, dark: bool) -> Result<String> {
    if source.len() > 200_000 {
        return Err(anyhow!("Sơ đồ quá lớn"));
    }
    let mut theme = if dark { Theme::dark() } else { Theme::mermaid_default() };
    theme.background = "none".into();
    let options = RenderOptions { theme, layout: Default::default() };
    catch_unwind(AssertUnwindSafe(|| mermaid_rs_renderer::render_with_options(source, options))).unwrap_or_else(|_| Err(anyhow!("Không dựng được sơ đồ")))
}

/// Kích thước tự nhiên của một SVG, theo `width`/`height` rồi tới `viewBox`.
pub fn size(svg: &str) -> Option<(f32, f32)> {
    let from = svg.find("<svg")?;
    let head = &svg[from..from + svg[from..].find('>')?];
    let get = |k: &str| {
        let at = head.match_indices(k).map(|x| x.0).find(|i| head[..*i].ends_with(char::is_whitespace) && head[i + k.len()..].trim_start().starts_with('='))?;
        let v = head[at + k.len()..].trim_start().strip_prefix('=')?.trim_start();
        let q = v.chars().next()?;
        v[1..].split(q).next()
    };
    let number = |v: &str| {
        let v = v.trim();
        let n = v.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(v.len());
        let unit = match &v[n..] { "" | "px" => 1., "pt" => 4. / 3., "mm" => 96. / 25.4, "cm" => 96. / 2.54, "in" => 96., "em" => 16., _ => return None };
        v[..n].parse::<f32>().ok().map(|x| x * unit).filter(|x| *x > 0.)
    };
    let view: Vec<f32> = get("viewBox").map(|v| v.split([' ', ',']).filter_map(|x| x.parse().ok()).collect()).unwrap_or_default();
    match (get("width").and_then(number), get("height").and_then(number), &view[..]) {
        (Some(w), Some(h), _) => Some((w, h)),
        (Some(w), None, [_, _, a, b]) if *a > 0. => Some((w, w * b / a)),
        (None, Some(h), [_, _, a, b]) if *b > 0. => Some((h * a / b, h)),
        (_, _, [_, _, a, b]) if *a > 0. && *b > 0. => Some((*a, *b)),
        _ => None,
    }
}

/// Phóng SVG tới khi cạnh dài bằng `edge`, để biểu tượng nhỏ vẫn nét khi xem lớn.
pub fn enlarge(svg: &str, edge: f32) -> Option<(String, (f32, f32))> {
    use base64::Engine as _;
    let (w, h) = size(svg)?;
    let k = edge / w.max(h);
    let (w, h) = (w * k, h * k);
    let data = base64::engine::general_purpose::STANDARD.encode(svg);
    Some((format!(r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><image width="{w}" height="{h}" xlink:href="data:image/svg+xml;base64,{data}"/></svg>"#), (w, h)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_svg() {
        assert_eq!(size(r#"<?xml?><svg stroke-width="9" width="10mm" height='20mm'>"#).map(|x| x.0.round()), Some(38.));
        assert_eq!(size(r#"<svg width="100%" viewBox="0 0 24 12">"#), Some((24., 12.)));
        assert_eq!((size("<svg>"), size("x")), (None, None));
        assert_eq!(enlarge(r#"<svg viewBox="0 0 24 12"/>"#, 240.).unwrap().1, (240., 120.));
    }

    #[test]
    fn draws_formulas_and_diagrams() {
        let f = math(r"\frac{a}{b}", false, 0xff0000).unwrap();
        assert!(f.svg.contains("<path") && f.svg.contains("255") && f.width > 0.3 && f.below > 0.1);
        let marks = |s: &str| math(&format!("\\text{{{s}}}"), true, 0xffffff).unwrap().svg.matches("<path transform").count();
        assert_eq!(["đường", "ngọt", "ể", "ỉ", "Ợ", "é", "với"].map(marks), [3, 1, 1, 1, 2, 0, 1]);
        assert_eq!(number_last(r"x \tag{1}"), r"x \qquad\text{(1)}");
        assert_eq!(number_last(r"\begin{align*}x \tag{1}\end{align*}"), r"\begin{align*}x \tag{1}\end{align*}");
        assert!(math(r"\frac{", true, 0).is_err() && math("", true, 0).is_err());
        assert!(mermaid("flowchart LR\n A[Một] --> B", true).unwrap().contains("Một"));
        assert!(mermaid("không phải sơ đồ", true).is_err());
    }
}
