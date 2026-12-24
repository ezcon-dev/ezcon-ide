//! Sổ Jupyter: ô chữ, ô mã và kết quả đã lưu trong file. Không chạy lại mã.
use crate::{Body, Doc, md};
use anyhow::{Context as _, Result};
use base64::Engine as _;
use serde_json::Value;

/// Kết quả dài hơn mức này chỉ hiện phần đầu.
const LINES: usize = 200;

fn joined(v: &Value) -> String {
    match v {
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        v => v.as_str().unwrap_or("").into(),
    }
}

/// Bỏ mã màu của terminal.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\u{1b}' {
            if it.next_if_eq(&'[').is_some() { while it.next().is_some_and(|c| !c.is_ascii_alphabetic()) {} }
        } else {
            out.push(c);
        }
    }
    out
}

fn shown(s: &str) -> String {
    let s = plain(s);
    let n = s.lines().count();
    if n <= LINES { return md::fence("", &s) }
    md::fence("", &format!("{}\n… {} +", s.lines().take(LINES).collect::<Vec<_>>().join("\n"), n - LINES))
}

pub fn read(text: &str) -> Result<Doc> {
    let v: Value = serde_json::from_str(text).context("Sổ Jupyter không đúng định dạng JSON")?;
    let lang = v.pointer("/metadata/language_info/name").or(v.pointer("/metadata/kernelspec/language")).and_then(Value::as_str).unwrap_or("python").to_string();
    // Bản 3 để ô trong `worksheets`.
    let cells = v["cells"].as_array().or(v.pointer("/worksheets/0/cells").and_then(Value::as_array)).context("Sổ Jupyter không có ô nào")?;
    let (mut out, mut doc) = (vec![], Doc::default());
    let picture = |mime: &str, data: String, doc: &mut Doc| {
        let bytes = if mime == "image/svg+xml" { data.into_bytes() } else { base64::engine::general_purpose::STANDARD.decode(data.split_whitespace().collect::<String>()).ok()? };
        let key = format!("nb-{}", doc.images.len());
        doc.images.insert(key.clone(), bytes);
        Some(format!("![](<{key}>)"))
    };
    for c in cells {
        let source = joined(if c["source"].is_null() { &c["input"] } else { &c["source"] });
        match c["cell_type"].as_str() {
            Some("markdown") => {
                let mut s = source;
                for (name, data) in c["attachments"].as_object().into_iter().flatten() {
                    if let Some((mime, d)) = data.as_object().and_then(|d| d.iter().next()) && let Some(x) = picture(mime, joined(d), &mut doc) {
                        s = s.replace(&format!("attachment:{name}"), x.trim_start_matches("![](<").trim_end_matches(">)"));
                    }
                }
                out.push(s);
            }
            Some("heading") => out.push(format!("{} {source}", "#".repeat(c["level"].as_u64().unwrap_or(1).clamp(1, 6) as usize))),
            Some("code") if !source.trim().is_empty() || c["outputs"].as_array().is_some_and(|o| !o.is_empty()) => {
                let n = c["execution_count"].as_u64().or(c["prompt_number"].as_u64()).map_or(" ".into(), |n| n.to_string());
                out.push(format!("`[{n}]`"));
                out.push(md::fence(&lang, &source));
                for o in c["outputs"].as_array().into_iter().flatten() {
                    if o["output_type"] == "stream" { out.push(shown(&joined(&o["text"]))); continue }
                    if let Some(t) = o["traceback"].as_array() {
                        out.push(shown(&t.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("\n")));
                        continue;
                    }
                    let data = if o["data"].is_object() { &o["data"] } else { o };
                    let image = ["image/png", "image/jpeg", "image/gif", "image/svg+xml"].into_iter().find(|m| !data[m].is_null());
                    if let Some(x) = image.and_then(|m| picture(m, joined(&data[m]), &mut doc)) {
                        out.push(x);
                    } else if !data["text/markdown"].is_null() {
                        out.push(joined(&data["text/markdown"]));
                    } else if !data["text/latex"].is_null() {
                        let t = joined(&data["text/latex"]);
                        out.push(format!("$$\n{}\n$$", t.trim().trim_matches('$').trim().trim_start_matches("\\displaystyle").trim()));
                    } else if let Some(t) = data["text/html"].is_null().then_some(None).unwrap_or_else(|| tables(&joined(&data["text/html"]))) {
                        out.push(t);
                    } else {
                        let t = joined(if data["text/plain"].is_null() { &data["text"] } else { &data["text/plain"] });
                        if !t.trim().is_empty() { out.push(shown(&t)) }
                    }
                }
            }
            Some("raw") if !source.trim().is_empty() => out.push(md::fence("", &source)),
            _ => {}
        }
    }
    doc.body = Body::Markdown(out.join("\n\n"));
    Ok(doc)
}

/// Bảng của pandas nằm trong HTML; lấy ô ra thành bảng Markdown.
fn tables(html: &str) -> Option<String> {
    let t = &html[html.find("<table")?..html.find("</table>")?];
    let text = |s: &str| {
        let (mut out, mut tag) = (String::new(), false);
        for c in s.chars() { match c { '<' => tag = true, '>' if tag => tag = false, c if !tag => out.push(c), _ => {} } }
        md::esc(&out.replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&quot;", "\"").replace("&amp;", "&").split_whitespace().collect::<Vec<_>>().join(" "))
    };
    let mut rows = vec![];
    for r in t.split("<tr").skip(1).take(LINES) {
        let r = r.split("</tr>").next()?;
        let row: Vec<_> = r.split("<t").skip(1).filter(|c| c.starts_with(['h', 'd'])).map(|c| text(c.split_once('>').map_or("", |x| x.1))).collect();
        if !row.is_empty() { rows.push(row) }
    }
    (!rows.is_empty()).then(|| md::table(&rows, ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shows_cells_and_saved_output() {
        let d = read(r##"{"metadata":{"language_info":{"name":"python"}},"cells":[
          {"cell_type":"markdown","source":["# Tiêu đề\n","chữ"]},
          {"cell_type":"code","execution_count":3,"source":"print(1)","outputs":[
            {"output_type":"stream","text":["\u001b[31m1\u001b[0m\n"]},
            {"output_type":"display_data","data":{"image/png":"aGk=\n","text/plain":"x"}},
            {"output_type":"execute_result","data":{"text/html":"<style>a</style><table><thead><tr><th></th><th>a</th></tr></thead><tr><th>0</th><td>1 &lt; 2</td></tr></table>","text/plain":"y"}}]}]}"##).unwrap();
        let Body::Markdown(m) = &d.body else { panic!() };
        assert_eq!(m, "# Tiêu đề\nchữ\n\n`[3]`\n\n```python\nprint(1)\n```\n\n```\n1\n```\n\n![](<nb-0>)\n\n|  | a |\n| --- | --- |\n| 0 | 1 \\< 2 |");
        assert_eq!(d.images["nb-0"], b"hi");
        assert!(read("{}").is_err() && read("x").is_err());
    }
}
