//! Nhắc lệnh, chú thích và đi tới định nghĩa trong editor: chỉ mục ký hiệu của dự án
//! luôn có mặt, language server bổ sung khi máy đã cài.
use anyhow::Result;
use esu_core::complete::{self, Item, Request};
use esu_core::lsp::{Client, uri};
use esu_core::symbols::{Index, Kind};
use gpui_kit::component::input::{CompletionProvider, DefinitionProvider, HoverProvider, Rope, RopeExt as _};
use gpui_kit::*;
use lsp_types::{
    CompletionContext, CompletionItem, CompletionItemKind, CompletionResponse, CompletionTextEdit, CompletionTriggerKind, Documentation, GotoDefinitionResponse, Hover, HoverContents, LocationLink, MarkupContent, MarkupKind,
    Position, Range, TextEdit,
};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// Một file đang mở ở language server.
pub struct Doc {
    pub client: Arc<Client>,
    pub path: PathBuf,
    version: Cell<i64>,
    /// Nội dung server đang có. So trực tiếp, vì editor hỏi gợi ý trước cả khi báo đã sửa.
    sent: RefCell<Rope>,
}

type Reply = async_channel::Receiver<Option<Value>>;

impl Doc {
    pub fn open(client: Arc<Client>, path: PathBuf, language: &str, text: &Rope) -> Self {
        client.open(&path, language, &text.to_string());
        Self { client, path, version: Cell::new(0), sent: RefCell::new(text.clone()) }
    }

    /// Gửi nội dung mới nếu có, để câu hỏi ngay sau đó thấy đúng văn bản.
    pub fn sync(&self, text: &Rope) {
        if *self.sent.borrow() != *text {
            self.sent.replace(text.clone());
            self.version.set(self.version.get() + 1);
            self.client.change(&self.path, self.version.get(), &text.to_string());
        }
    }

    fn at(&self, text: &Rope, offset: usize) -> Value {
        json!({"textDocument": {"uri": uri(&self.path)}, "position": text.offset_to_position(offset)})
    }

    /// Hỏi, và thôi chờ sau `limit`: server còn đang nạp dự án thì dùng chỉ mục.
    fn ask(&self, method: &str, params: Value, limit: Duration, cx: &App) -> Reply {
        ask(&self.client, method, params, limit, cx.background_executor())
    }
}

fn ask(client: &Client, method: &str, params: Value, limit: Duration, exec: &BackgroundExecutor) -> Reply {
    let (tx, rx) = async_channel::bounded(2);
    let late = tx.clone();
    client.request(method, params, move |r| drop(tx.try_send(r.ok())));
    let timer = exec.timer(limit);
    exec.spawn(async move { timer.await; drop(late.try_send(None)) }).detach();
    rx
}

async fn answer<T: serde::de::DeserializeOwned>(rx: Option<Reply>) -> Option<T> {
    let v = rx?.recv().await.ok()??;
    if v.is_null() { None } else { serde_json::from_value(v).ok() }
}

impl Drop for Doc {
    fn drop(&mut self) {
        self.client.close(&self.path);
    }
}

/// Bộ nhắc lệnh của một file đang mở.
pub struct Assist {
    pub index: Arc<Index>,
    pub doc: Option<Rc<Doc>>,
    pub path: PathBuf,
    pub language: &'static str,
}

impl Assist {
    fn send(&self, method: &str, text: &Rope, offset: usize, limit: u64, cx: &App) -> Option<Reply> {
        let d = self.doc.as_ref()?;
        d.sync(text);
        Some(d.ask(method, d.at(text, offset), Duration::from_millis(limit), cx))
    }
}

fn kind(k: Kind) -> CompletionItemKind {
    match k {
        Kind::Function | Kind::Macro => CompletionItemKind::FUNCTION,
        Kind::Method => CompletionItemKind::METHOD,
        Kind::Class | Kind::CssClass | Kind::CssId => CompletionItemKind::CLASS,
        Kind::Interface | Kind::Type => CompletionItemKind::INTERFACE,
        Kind::Enum => CompletionItemKind::ENUM,
        Kind::Variant => CompletionItemKind::ENUM_MEMBER,
        Kind::Field => CompletionItemKind::FIELD,
        Kind::Const => CompletionItemKind::CONSTANT,
        Kind::Var => CompletionItemKind::VARIABLE,
        Kind::Module => CompletionItemKind::MODULE,
        Kind::Keyword => CompletionItemKind::KEYWORD,
        Kind::File => CompletionItemKind::FILE,
        Kind::Text => CompletionItemKind::TEXT,
    }
}

fn markdown(value: String) -> MarkupContent {
    MarkupContent { kind: MarkupKind::Markdown, value }
}

/// Khi hẹp chỗ, editor chỉ hiện dòng đầu của chú thích. Dồn chữ ký và câu đầu vào đó,
/// thay vì để dòng đầu là dấu mở khối code.
fn headline(doc: &str) -> String {
    let Some((code, rest)) = doc.trim_start().strip_prefix("```").and_then(|d| d.split_once('\n')).and_then(|(_, d)| d.split_once("\n```")) else { return doc.into() };
    let sign = code.split_whitespace().collect::<Vec<_>>().join(" ");
    if sign.contains('`') || sign.is_empty() { return doc.into() }
    let (first, more) = rest.trim_start().split_once('\n').unwrap_or((rest.trim_start(), ""));
    format!("`{sign}` {first}\n{more}")
}

fn own_item(i: Item, text: &Rope, offset: usize) -> CompletionItem {
    let range = |r: std::ops::Range<usize>| Range::new(text.offset_to_position(r.start), text.offset_to_position(r.end));
    CompletionItem {
        label: i.label,
        kind: Some(kind(i.kind)),
        detail: (!i.detail.is_empty()).then_some(i.detail),
        documentation: (!i.doc.is_empty()).then(|| Documentation::MarkupContent(markdown(headline(&i.doc)))),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(range(i.from..offset), i.insert))),
        additional_text_edits: i.extra.map(|(r, s)| vec![TextEdit::new(range(r), s)]),
        ..Default::default()
    }
}

/// Trộn gợi ý của chỉ mục với của language server, xếp hạng chung một thang.
/// Editor không tự lọc, nên danh sách trả về là đúng những gì hiện ra.
fn merge(own: Vec<Item>, theirs: Vec<CompletionItem>, text: &Rope, from: usize, offset: usize, member: bool) -> Vec<CompletionItem> {
    let prefix = text.slice(from..offset).to_string();
    let word = Range::new(text.offset_to_position(from), text.offset_to_position(offset));
    // Server biết rõ kiểu thì tin server; chỉ mục chỉ đoán.
    let own = if member && !theirs.is_empty() { vec![] } else { own };
    let mut mine: HashMap<String, Item> = own.into_iter().map(|i| (i.name.clone(), i)).collect();
    let mut order: Vec<usize> = (0..theirs.len()).collect();
    order.sort_by_key(|i| theirs[*i].sort_text.clone().unwrap_or_else(|| theirs[*i].label.clone()));
    let mut rank = vec![0; theirs.len()];
    for (n, i) in order.into_iter().enumerate() { rank[i] = n }
    let mut all: Vec<(i32, CompletionItem)> = vec![];
    for (i, mut c) in theirs.into_iter().enumerate() {
        let key = c.filter_text.clone().unwrap_or_else(|| c.label.clone());
        // Server có thể thay một đoạn dài hơn chữ đang gõ (đường dẫn, `this.`): so với cả đoạn đó.
        let wide = matches!(&c.text_edit, Some(CompletionTextEdit::Edit(e)) if e.range.start != word.start);
        let bare = |s: &str| s.trim_start_matches(['.', ' ', '•']).to_string();
        let typed = match &c.text_edit {
            Some(CompletionTextEdit::Edit(e)) if wide => {
                let start = text.position_to_offset(&e.range.start);
                if start > offset { continue }
                bare(&text.slice(start..offset).to_string())
            }
            _ => prefix.clone(),
        };
        let Some(s) = complete::score(&typed, &bare(&key)) else { continue };
        let name = c.insert_text.clone().unwrap_or_else(|| c.label.clone());
        let same = mine.remove(name.trim()).or_else(|| mine.remove(c.label.trim()));
        let score = (s + 30 - (rank[i] as i32 / 4).min(20)).max(same.as_ref().map_or(0, |m| m.score + 2));
        let edit = match c.text_edit.take() {
            Some(CompletionTextEdit::Edit(e)) => TextEdit::new(Range::new(e.range.start, e.range.end.min(word.end)), e.new_text),
            Some(CompletionTextEdit::InsertAndReplace(e)) => TextEdit::new(e.insert, e.new_text),
            None => TextEdit::new(word, name),
        };
        c.text_edit = Some(CompletionTextEdit::Edit(edit));
        if let Some(d) = c.label_details.take() {
            if let Some(s) = d.detail && c.label.len() + s.len() < 60 { c.label.push_str(&s) }
            c.detail = d.description.or(c.detail);
        }
        if let Some(d) = &mut c.detail && d.chars().count() > 36 { *d = d.chars().take(35).chain(['…']).collect() }
        if let Some(m) = same && c.documentation.is_none() && !m.doc.is_empty() { c.documentation = Some(Documentation::MarkupContent(markdown(headline(&m.doc)))) }
        all.push((score, c));
    }
    all.extend(mine.into_values().map(|i| (i.score, own_item(i, text, offset))));
    all.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.len().cmp(&b.1.label.len())).then_with(|| a.1.label.cmp(&b.1.label)).then_with(|| a.1.detail.cmp(&b.1.detail)));
    all.truncate(80);
    all.into_iter().map(|x| x.1).collect()
}

impl CompletionProvider for Assist {
    fn completions(&self, text: &Rope, offset: usize, trigger: CompletionContext, _: &mut Window, cx: &mut App) -> Task<Result<CompletionResponse>> {
        let explicit = trigger.trigger_kind == CompletionTriggerKind::INVOKED;
        let reply = self.doc.as_ref().map(|d| {
            d.sync(text);
            let mut p = d.at(text, offset);
            // Editor đưa cả chữ đang gõ vào đây; server chỉ nhận đúng một ký tự kích hoạt.
            let c = text.slice(offset.saturating_sub(1)..offset).to_string();
            p["context"] = if !explicit && matches!(&*c, "." | ":" | ">" | "/" | "\"" | "<" | "'" | "@") { json!({"triggerKind": 2, "triggerCharacter": c}) } else { json!({"triggerKind": 1}) };
            d.ask("textDocument/completion", p, Duration::from_millis(if explicit { 1500 } else { 600 }), cx)
        });
        let client = self.doc.as_ref().map(|d| d.client.clone());
        let (text, index, path, language) = (text.clone(), self.index.clone(), self.path.clone(), self.language);
        let exec = cx.background_executor().clone();
        cx.background_executor().spawn(async move {
            let s = text.to_string();
            if complete::in_comment(&s, offset, language) { return Ok(CompletionResponse::Array(vec![])) }
            let own = complete::complete(&Request { index: &index, language, path: &path, text: &s, offset, explicit });
            let theirs = match answer::<CompletionResponse>(reply).await {
                Some(CompletionResponse::Array(v)) => v,
                Some(CompletionResponse::List(l)) => l.items,
                None => vec![],
            };
            let from = complete::prefix(&s, offset, language);
            let mut out = merge(own, theirs, &text, from, offset, complete::after_dot(&s, offset, language));
            // Dòng import và chú thích thường chỉ có khi hỏi riêng từng mục.
            if let Some(c) = client {
                let asked: Vec<_> = out.iter().enumerate().take(12).filter(|(_, i)| i.data.is_some() && i.additional_text_edits.is_none())
                    .map(|(n, i)| (n, ask(&c, "completionItem/resolve", json!(i), Duration::from_millis(250), &exec))).collect();
                for (n, rx) in asked {
                    let Some(full) = answer::<CompletionItem>(Some(rx)).await else { continue };
                    out[n].additional_text_edits = full.additional_text_edits;
                    if full.documentation.is_some() { out[n].documentation = full.documentation }
                }
            }
            for i in &mut out { if let Some(Documentation::MarkupContent(m)) = &mut i.documentation { m.value = headline(&m.value) } }
            Ok(CompletionResponse::Array(out))
        })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        // Dán cả đoạn thì không bật bảng gợi ý.
        new_text.chars().count() <= 24 && new_text.chars().last().is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '$' | '-' | '@' | '.' | ':' | '>' | '/' | '"' | '\'' | '<'))
    }
}

impl HoverProvider for Assist {
    fn hover(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Option<Hover>>> {
        let reply = self.send("textDocument/hover", text, offset, 2000, cx);
        let (text, index, path, language) = (text.clone(), self.index.clone(), self.path.clone(), self.language);
        cx.background_executor().spawn(async move {
            if let Some(h) = answer::<Hover>(reply).await { return Ok(Some(h)) }
            let s = text.to_string();
            let h = complete::hover(&Request { index: &index, language, path: &path, text: &s, offset, explicit: false });
            Ok(h.map(|h| Hover { contents: HoverContents::Markup(markdown(h)), range: None }))
        })
    }
}

impl DefinitionProvider for Assist {
    fn definitions(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Vec<LocationLink>>> {
        let reply = self.send("textDocument/definition", text, offset, 3000, cx);
        let (text, index, path, language) = (text.clone(), self.index.clone(), self.path.clone(), self.language);
        cx.background_executor().spawn(async move {
            let link = |l: lsp_types::Location| LocationLink { origin_selection_range: None, target_uri: l.uri, target_range: l.range, target_selection_range: l.range };
            let found = match answer(reply).await {
                None => vec![],
                Some(GotoDefinitionResponse::Scalar(l)) => vec![link(l)],
                Some(GotoDefinitionResponse::Array(a)) => a.into_iter().map(link).collect(),
                Some(GotoDefinitionResponse::Link(l)) => l,
            };
            if !found.is_empty() { return Ok(found) }
            let s = text.to_string();
            Ok(complete::define(&Request { index: &index, language, path: &path, text: &s, offset, explicit: false }).into_iter().filter_map(|p| {
                let range = Range::new(Position::new(p.line, p.col), Position::new(p.line, p.col + p.len));
                Some(link(lsp_types::Location { uri: uri(&p.path).parse().ok()?, range }))
            }).collect())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{headline, merge};
    use esu_core::complete::Item;
    use esu_core::symbols::Kind;
    use gpui_kit::component::input::Rope;
    use lsp_types::{CompletionItem, CompletionTextEdit, Position, Range, TextEdit};

    fn own(name: &str, score: i32) -> Item {
        Item { label: format!("{name}()"), name: name.into(), kind: Kind::Function, detail: String::new(), doc: "chú thích".into(), from: 2, insert: name.into(), extra: Some((0..0, "import\n".into())), score }
    }

    #[test]
    fn first_line_says_something() {
        assert_eq!(headline("```ts\nf(a): B\n```\n\nLàm việc.\nThêm.\n\na.ts:1"), "`f(a): B` Làm việc.\nThêm.\n\na.ts:1");
        assert_eq!(headline("Chữ thường"), "Chữ thường");
    }

    #[test]
    fn server_items_win_and_are_filtered() {
        let text = Rope::from("x ge");
        let c = |l: &str| CompletionItem { label: l.into(), ..Default::default() };
        let v = merge(vec![own("getUser", 90), own("getOther", 80)], vec![c("getUser"), c("setUser"), c("get")], &text, 2, 4, false);
        assert_eq!(v.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["get", "getUser", "getOther()"]);
        // Mục nào cũng nói rõ đoạn cần thay, không thì editor chèn nối vào chữ đang gõ.
        assert!(v.iter().all(|i| matches!(&i.text_edit, Some(CompletionTextEdit::Edit(e)) if e.range.start.character == 2 && e.range.end.character == 4)));
        assert!(v[1].documentation.is_some() && v[2].additional_text_edits.is_some());
        let v = merge(vec![own("getUser", 90)], vec![c("get")], &text, 2, 4, true);
        assert_eq!(v.len(), 1);
    }

    #[test]
    fn wider_edits_match_the_whole_piece() {
        let text = Rope::from("a.b/c");
        let c = |l: &str, start| CompletionItem { label: l.into(), text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(Range::new(Position::new(0, start), Position::new(0, 5)), l.into()))), ..Default::default() };
        let v = merge(vec![], vec![c("b/code", 2), c("__PRETTY__", 0), c("void", 2)], &text, 4, 5, false);
        assert_eq!(v.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(), ["b/code"]);
    }
}
