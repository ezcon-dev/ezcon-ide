//! Nối client LSP của lõi vào editor: gợi ý, hover, đi tới định nghĩa.
use anyhow::Result;
use esu_core::lsp::{Client, uri};
use gpui_kit::component::input::{CompletionProvider, DefinitionProvider, HoverProvider, Rope, RopeExt as _};
use gpui_kit::*;
use lsp_types::{CompletionContext, CompletionResponse, GotoDefinitionResponse, Hover, LocationLink};
use serde_json::{Value, json};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;

/// Một file đang mở ở language server.
pub struct Doc {
    pub client: Arc<Client>,
    pub path: PathBuf,
    version: Cell<i64>,
    stale: Cell<bool>,
}

impl Doc {
    pub fn open(client: Arc<Client>, path: PathBuf, language: &str, text: &str) -> Self {
        client.open(&path, language, text);
        Self { client, path, version: Cell::new(0), stale: Cell::new(false) }
    }

    pub fn touch(&self) {
        self.stale.set(true);
    }

    /// Gửi nội dung mới nếu có, để câu hỏi ngay sau đó thấy đúng văn bản.
    pub fn sync(&self, text: &Rope) {
        if self.stale.take() {
            self.version.set(self.version.get() + 1);
            self.client.change(&self.path, self.version.get(), &text.to_string());
        }
    }

    fn at(&self, text: &Rope, offset: usize) -> Value {
        json!({"textDocument": {"uri": uri(&self.path)}, "position": text.offset_to_position(offset)})
    }

    fn ask(&self, method: &str, params: Value, cx: &App) -> Task<Result<Value>> {
        let (tx, rx) = async_channel::bounded(1);
        self.client.request(method, params, move |r| drop(tx.send_blocking(r)));
        cx.background_executor().spawn(async move { rx.recv().await? })
    }
}

impl Drop for Doc {
    fn drop(&mut self) {
        self.client.close(&self.path);
    }
}

fn read<T: serde::de::DeserializeOwned>(v: Value) -> Result<Option<T>> {
    Ok(if v.is_null() { None } else { Some(serde_json::from_value(v)?) })
}

impl CompletionProvider for Doc {
    fn completions(&self, text: &Rope, offset: usize, trigger: CompletionContext, _: &mut Window, cx: &mut App) -> Task<Result<CompletionResponse>> {
        self.sync(text);
        let mut p = self.at(text, offset);
        p["context"] = json!(trigger);
        let t = self.ask("textDocument/completion", p, cx);
        cx.background_executor().spawn(async move { Ok(read(t.await?)?.unwrap_or(CompletionResponse::Array(vec![]))) })
    }

    fn is_completion_trigger(&self, _: usize, new_text: &str, _: &mut App) -> bool {
        new_text.chars().last().is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':' | '>' | '/' | '"' | '<'))
    }
}

impl HoverProvider for Doc {
    fn hover(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Option<Hover>>> {
        self.sync(text);
        let t = self.ask("textDocument/hover", self.at(text, offset), cx);
        cx.background_executor().spawn(async move { read(t.await?) })
    }
}

impl DefinitionProvider for Doc {
    fn definitions(&self, text: &Rope, offset: usize, _: &mut Window, cx: &mut App) -> Task<Result<Vec<LocationLink>>> {
        self.sync(text);
        let t = self.ask("textDocument/definition", self.at(text, offset), cx);
        cx.background_executor().spawn(async move {
            let link = |l: lsp_types::Location| LocationLink {
                origin_selection_range: None, target_uri: l.uri, target_range: l.range, target_selection_range: l.range,
            };
            Ok(match read(t.await?)? {
                None => vec![],
                Some(GotoDefinitionResponse::Scalar(l)) => vec![link(l)],
                Some(GotoDefinitionResponse::Array(a)) => a.into_iter().map(link).collect(),
                Some(GotoDefinitionResponse::Link(l)) => l,
            })
        })
    }
}
