//! Báo lỗi khi gõ, tìm nơi dùng, đổi tên trên cả dự án: dùng language server khi có,
//! còn lại dùng bộ phân tích có sẵn của IDE.
use crate::app::*;
use crate::i18n::{message, t, tr};
use crate::project::*;
use esu_core::complete::{self, Request, check, refs};
use esu_core::governor::State;
use esu_core::{files, lsp, symbols};
use gpui_kit::component::input::RopeExt as _;
use gpui_kit::*;
use lsp_types::{Position, Range, TextEdit};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Lần đổi tên gần nhất: đường dẫn, nội dung trước và sau.
pub struct Renamed {
    project: u64,
    old: String,
    new: String,
    files: Vec<(PathBuf, String, String)>,
}

fn as_lsp(p: &check::Problem) -> Value {
    let mut v = json!({
        "range": {"start": {"line": p.line, "character": p.col}, "end": {"line": p.end_line, "character": p.end_col}},
        "severity": p.severity, "source": "Esu", "code": p.code, "message": message(&p.message),
    });
    // Thẻ 1 của LSP: không dùng tới, editor vẽ mờ.
    if matches!(p.code, "unused" | "unreachable") { v["tags"] = json!([1]) }
    v
}

/// Áp các sửa đổi lên văn bản; `None` khi vị trí không còn khớp.
fn patch(text: &str, edits: &[TextEdit]) -> Option<String> {
    let starts: Vec<usize> = std::iter::once(0).chain(text.match_indices('\n').map(|x| x.0 + 1)).collect();
    let at = |p: Position| {
        let s = *starts.get(p.line as usize)?;
        let line = &text[s..starts.get(p.line as usize + 1).map_or(text.len(), |e| e - 1)];
        let (mut left, mut i) = (p.character as usize, s);
        for c in line.chars() {
            if left == 0 { break }
            left = left.checked_sub(c.len_utf16())?;
            i += c.len_utf8();
        }
        (left == 0).then_some(i)
    };
    let mut v = edits.iter().map(|e| Some((at(e.range.start)?, at(e.range.end)?, &e.new_text))).collect::<Option<Vec<_>>>()?;
    v.sort_by_key(|e| e.0);
    let (mut out, mut last) = (String::with_capacity(text.len()), 0);
    for (a, b, t) in v {
        out += text.get(last..a)?;
        out += t;
        last = b;
    }
    Some(out + text.get(last..)?)
}

fn edits(v: &[refs::Edit]) -> Vec<TextEdit> {
    v.iter().map(|e| TextEdit::new(Range::new(Position::new(e.line, e.col), Position::new(e.line, e.col + e.len)), e.text.clone())).collect()
}

impl Esu {
    /// Nội dung chưa lưu của các file đang mở.
    fn unsaved(&self, ix: usize, cx: &App) -> HashMap<PathBuf, String> {
        self.projects[ix].tabs.iter().filter_map(|t| match t { Tab::File(f) if f.dirty => Some((f.path.clone(), f.editor.read(cx).text().to_string())), _ => None }).collect()
    }

    /// Kiểm lại các file đang mở mà language server chưa trả lời. File vừa sửa được kiểm trước,
    /// các file khác kiểm sau vì có thể hỏng theo.
    pub(crate) fn recheck(&mut self, ix: usize, first: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(p) = self.projects.get(ix) else { return };
        // Chưa đọc xong dự án thì tên nào cũng như chưa khai báo.
        if p.state == State::Asleep || !p.symbols.ready() { return }
        let first = first.or_else(|| p.file().map(|f| f.path.clone()));
        let mut todo: Vec<_> = p.tabs.iter().filter_map(|t| match t { Tab::File(f) if !f.served && !f.plain => Some((f.path.clone(), f.language, f.editor.read(cx).text().clone())), _ => None }).collect();
        todo.sort_by_key(|f| Some(&f.0) != first.as_ref());
        todo.truncate(12);
        let (id, index, open) = (p.id, p.symbols.clone(), Arc::new(self.unsaved(ix, cx)));
        // Gõ tiếp thì lượt cũ bị thay, không chạy chồng lên nhau.
        self.projects[ix].checking = Some(cx.spawn(async move |this, cx| {
            for (path, language, text) in todo {
                let (index, open, file) = (index.clone(), open.clone(), path.clone());
                let items = cx.background_executor().spawn(async move {
                    let text = text.to_string();
                    let r = Request { index: &index, language, path: &file, text: &text, offset: 0, explicit: false };
                    Value::Array(check::check(&r, &open).iter().map(as_lsp).collect())
                }).await;
                let ok = this.update(cx, |this, cx| {
                    let Some(ix) = this.projects.iter().position(|p| p.id == id) else { return };
                    if this.projects[ix].find(&path).is_some_and(|f| !f.served) { this.show_problems(ix, path, items, cx) }
                });
                if ok.is_err() { return }
            }
        }));
    }

    /// Gạch chân lỗi trong editor và đưa vào bảng Vấn đề.
    pub(crate) fn show_problems(&mut self, ix: usize, path: PathBuf, items: Value, cx: &mut Context<Self>) {
        let p = &mut self.projects[ix];
        let list = items.as_array().into_iter().flatten().map(|d| Diagnostic {
            line: d["range"]["start"]["line"].as_u64().unwrap_or(0) as u32,
            column: d["range"]["start"]["character"].as_u64().unwrap_or(0) as u32,
            severity: d["severity"].as_u64().unwrap_or(1),
            message: d["message"].as_str().unwrap_or("").chars().take(1000).collect(),
        }).collect::<Vec<_>>();
        if let Some(f) = p.find(&path) {
            let parsed: Vec<lsp_types::Diagnostic> = serde_json::from_value(items.clone()).unwrap_or_default();
            f.editor.clone().update(cx, |e, cx| {
                let text = e.text().clone();
                if let Some(d) = e.diagnostics_mut() {
                    d.reset(&text);
                    d.extend(parsed);
                }
                cx.notify();
            });
        }
        if list.is_empty() {
            p.diagnostics.remove(&path);
        } else {
            p.diagnostics.insert(path, (items, list));
        }
        cx.notify();
    }

    /// Đọc lại những file đã đổi trên đĩa, báo cho language server và kiểm lại file đang mở.
    pub(crate) fn reindex(&mut self, ix: usize, cx: &mut Context<Self>) {
        let p = &self.projects[ix];
        let (id, s, first) = (p.id, p.symbols.clone(), !p.symbols.ready());
        self.background(id, cx, move || s.scan(), move |this, ix, changed, cx| {
            if changed.is_empty() && !first { return }
            for c in this.projects[ix].servers.values() { c.watched(&changed) }
            this.recheck(ix, None, cx);
        });
    }

    /// Tên dưới con trỏ của file đang mở.
    pub(crate) fn word(&self, cx: &App) -> String {
        let Some(f) = self.cur().and_then(Project::file) else { return String::new() };
        let e = f.editor.read(cx);
        complete::word_at(&e.value(), e.cursor()).trim_start_matches('$').to_string()
    }

    /// Mọi chỗ dùng ký hiệu dưới con trỏ, khi file không có language server.
    pub(crate) fn uses(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.word(cx);
        let Some((p, f)) = self.cur().and_then(|p| Some((p, p.file()?))) else { return };
        if name.is_empty() { return self.say(t("Đặt con trỏ vào một tên trước"), true, cx) }
        let e = f.editor.read(cx);
        let (id, root, language, path, index, text, offset) = (p.id, p.root.clone(), f.language, f.path.clone(), p.symbols.clone(), e.text().clone(), e.cursor());
        let open = self.unsaved(self.active, cx);
        self.pick(Mode::Pick, &tr!("Mọi nơi dùng {name}"), vec![], window, cx);
        self.background(id, cx, move || {
            let text = text.to_string();
            let r = Request { index: &index, language, path: &path, text: &text, offset, explicit: true };
            if let Some(f) = refs::uses(&r, &open, None).filter(|f| !f.uses.is_empty()) {
                return f.uses.into_iter().map(|u| {
                    let at = format!("{}:{}", u.path.strip_prefix(&root).unwrap_or(&u.path).display(), u.line + 1);
                    let at = if u.sure { at } else { tr!("{at} · trùng tên, chưa chắc") };
                    (u.text.into(), at.into(), Pick::Location(u.path, u.line, u.col))
                }).collect::<Vec<(SharedString, SharedString, Pick)>>();
            }
            // Ngôn ngữ không phân tích được: tìm theo chữ.
            let q = esu_core::search::Query { text: name, word: true, case: true, regex: false };
            let Ok(r) = esu_core::search::run(&root, &q, &false.into()) else { return vec![] };
            let same = |p: &Path| symbols::family(files::language(p)) == symbols::family(language);
            r.files.into_iter().filter(|(p, _)| same(p)).flat_map(|(p, hits)| hits.into_iter().map(move |h| (p.clone(), h))).map(|(p, h)| {
                let col = h.text[..h.range.start].encode_utf16().count() as u32;
                (h.text.trim().to_string().into(), format!("{}:{}", p.display(), h.line + 1).into(), Pick::Location(root.join(&p), h.line, col))
            }).collect()
        }, |this, _, all, cx| this.fill(all, cx));
    }

    /// Mở ô đổi tên với tên cũ điền sẵn.
    pub(crate) fn ask_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.word(cx);
        if name.is_empty() { return self.say(t("Đặt con trỏ vào một tên trước"), true, cx) }
        self.pick(Mode::Rename, t("Tên mới"), vec![], window, cx);
        self.prefill(name, window, cx);
    }

    pub(crate) fn rename(&mut self, new: String, window: &mut Window, cx: &mut Context<Self>) {
        let old = self.word(cx);
        let Some((p, f)) = self.cur().and_then(|p| Some((p, p.file()?))) else { return };
        if new.is_empty() || new == old { return }
        if f.doc.is_some() { return self.rename_by_server(old, new, window, cx) }
        let e = f.editor.read(cx);
        let (id, language, path, index, text, offset) = (p.id, f.language, f.path.clone(), p.symbols.clone(), e.text().clone(), e.cursor());
        let (root, open, name) = (p.root.clone(), self.unsaved(self.active, cx), new.clone());
        let work = cx.background_executor().spawn(async move {
            let text = text.to_string();
            refs::rename(&Request { index: &index, language, path: &path, text: &text, offset, explicit: true }, &open, &name)
        });
        cx.spawn_in(window, async move |this, cx| {
            let r = match work.await {
                Ok(r) => r,
                Err(e) => { let _ = this.update(cx, |this, cx| this.say(format!("{e:#}"), true, cx)); return }
            };
            let count = |m: &std::collections::BTreeMap<PathBuf, Vec<refs::Edit>>| m.values().map(Vec::len).sum::<usize>();
            let (sure, maybe) = (count(&r.sure), count(&r.maybe));
            let mut all = maybe == 0;
            if maybe > 0 || r.clash.is_some() {
                let mut say = vec![];
                if let Some(c) = &r.clash { say.push(tr!("Tên {new} đã có ở {}:{}, đổi xong hai thứ sẽ trùng nhau.", c.path.strip_prefix(&root).unwrap_or(&c.path).display(), c.line + 1)) }
                if maybe > 0 {
                    say.push(tr!("{sure} chỗ chắc chắn là {old} này. {maybe} chỗ khác trùng tên nhưng chưa rõ có phải nó không, ví dụ:"));
                    let root = &root;
                    say.extend(r.maybe.iter().flat_map(|(p, v)| v.iter().map(move |e| format!("  {}:{}", p.strip_prefix(root).unwrap_or(p).display(), e.line + 1))).take(5));
                }
                let mut buttons = vec![t("Huỷ")];
                if sure > 0 { buttons.push(if maybe > 0 { t("Chỉ đổi chỗ chắc chắn") } else { t("Vẫn đổi") }) }
                if maybe > 0 { buttons.push(t("Đổi tất cả")) }
                let Ok(a) = this.update_in(cx, |_, window, cx| window.prompt(PromptLevel::Warning, &tr!("Đổi {old} thành {new}?"), Some(&say.join("\n")), &buttons, cx)) else { return };
                match a.await {
                    Ok(0) | Err(_) => return,
                    Ok(i) => all = maybe > 0 && i == buttons.len() - 1,
                }
            }
            let mut list = r.sure;
            if all { for (p, v) in r.maybe { list.entry(p).or_default().extend(v) } }
            let list = list.into_iter().map(|(p, v)| (p, edits(&v))).collect();
            let _ = this.update_in(cx, |this, window, cx| if let Some(ix) = this.projects.iter().position(|p| p.id == id) { this.write_rename(ix, old, new, list, window, cx) });
        })
        .detach();
    }

    fn rename_by_server(&mut self, old: String, new: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.cur().map(|p| p.id) else { return };
        self.lsp("textDocument/rename", json!({"newName": new}), window, cx, move |this, v, window, cx| {
            let Ok(w) = serde_json::from_value::<lsp_types::WorkspaceEdit>(v) else { return this.say(t("Không đổi tên được ở đây"), true, cx) };
            let mut all: Vec<(PathBuf, Vec<TextEdit>)> = vec![];
            for (u, e) in w.changes.into_iter().flatten() {
                all.extend(lsp::from_uri(u.as_str()).map(|p| (p, e)));
            }
            if let Some(lsp_types::DocumentChanges::Edits(d)) = w.document_changes {
                for d in d {
                    let e = d.edits.into_iter().map(|e| match e {
                        lsp_types::OneOf::Left(e) => e,
                        lsp_types::OneOf::Right(a) => a.text_edit,
                    }).collect();
                    all.extend(lsp::from_uri(d.text_document.uri.as_str()).map(|p| (p, e)));
                }
            }
            if all.is_empty() { return this.say(t("Không đổi tên được ở đây"), true, cx) }
            if let Some(ix) = this.projects.iter().position(|p| p.id == id) { this.write_rename(ix, old, new, all, window, cx) }
        });
    }

    /// Ghi kết quả đổi tên: file đang mở sửa qua editor, file khác ghi thẳng xuống đĩa.
    fn write_rename(&mut self, ix: usize, old: String, new: String, list: Vec<(PathBuf, Vec<TextEdit>)>, window: &mut Window, cx: &mut Context<Self>) {
        let (mut done, mut bad, mut n) = (vec![], vec![], 0);
        // Tính xong hết rồi mới ghi: một file không khớp thì bỏ riêng file đó và nói rõ.
        for (path, v) in list {
            let before = match self.projects[ix].find(&path) { Some(f) => Some(f.editor.read(cx).value().to_string()), None => std::fs::read_to_string(&path).ok() };
            match before.and_then(|b| patch(&b, &v).map(|a| (b, a))) {
                Some((b, a)) if a != b => { n += v.len(); done.push((path, b, a, v)) }
                Some(_) => {}
                None => bad.push(path),
            }
        }
        let mut kept = vec![];
        for (path, before, after, v) in done {
            match self.put(ix, &path, &after, Some(v), window, cx) {
                Ok(()) => kept.push((path, before, after)),
                Err(_) => bad.push(path),
            }
        }
        let m = kept.len();
        let project = self.projects[ix].id;
        self.renamed = (m > 0).then(|| Renamed { project, old: old.clone(), new: new.clone(), files: kept });
        self.reindex(ix, cx);
        if bad.is_empty() {
            self.say(tr!("Đã đổi {old} thành {new}: {n} chỗ trong {m} file. Muốn quay lại, chạy lệnh “Hoàn tác đổi tên”."), false, cx);
        } else {
            let names = bad.iter().map(|p| self.projects[ix].rel(p).display().to_string()).collect::<Vec<_>>().join(", ");
            self.say(tr!("Đã đổi tên trong {m} file, nhưng không ghi được: {names}"), true, cx);
        }
    }

    /// Đặt nội dung mới cho một file. File đang mở mà trước đó không sửa dở thì lưu luôn, để
    /// cả dự án luôn khớp nhau trên đĩa.
    fn put(&mut self, ix: usize, path: &Path, text: &str, v: Option<Vec<TextEdit>>, window: &mut Window, cx: &mut Context<Self>) -> anyhow::Result<()> {
        let id = self.projects[ix].id;
        let Some(f) = self.projects[ix].find(path) else {
            files::save(path, text, files::modified(path))?;
            return Ok(());
        };
        let (dirty, editor) = (f.dirty, f.editor.clone());
        editor.update(cx, |e, cx| {
            let v = v.unwrap_or_else(|| {
                let end = e.text().offset_to_position(e.text().len());
                vec![TextEdit::new(Range::new(Position::new(0, 0), end), text.into())]
            });
            e.apply_lsp_edits(&v, window, cx);
        });
        if !dirty {
            let path = path.to_path_buf();
            // Đợi editor báo "đã sửa" xong đã, nếu không file lại bị coi là chưa lưu.
            cx.defer_in(window, move |this, window, cx| {
                let Some(ix) = this.projects.iter().position(|p| p.id == id) else { return };
                let Some(tab) = this.projects[ix].tabs.iter().position(|t| matches!(t, Tab::File(f) if f.path == path)) else { return };
                this.save(ix, tab, false, window, cx);
            });
        }
        Ok(())
    }

    pub(crate) fn undo_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(r) = self.renamed.take() else { return self.say(t("Chưa có lần đổi tên nào để hoàn tác"), true, cx) };
        let Some(ix) = self.projects.iter().position(|p| p.id == r.project) else { return self.say(t("Chưa có lần đổi tên nào để hoàn tác"), true, cx) };
        let (mut n, mut bad) = (0, vec![]);
        for (path, before, after) in &r.files {
            let now = match self.projects[ix].find(path) { Some(f) => Some(f.editor.read(cx).value().to_string()), None => std::fs::read_to_string(path).ok() };
            // File đã sửa thêm sau khi đổi tên thì không đè.
            if now.as_deref() == Some(after) && self.put(ix, path, before, None, window, cx).is_ok() { n += 1 } else { bad.push(self.projects[ix].rel(path).display().to_string()) }
        }
        self.reindex(ix, cx);
        let (old, new) = (&r.old, &r.new);
        if bad.is_empty() {
            self.say(tr!("Đã trả {new} về {old} trong {n} file"), false, cx);
        } else {
            self.say(tr!("Đã trả lại {n} file. Để nguyên vì đã sửa thêm sau đó: {}", bad.join(", ")), true, cx);
        }
    }

    /// Cài một lượt mọi language server mà các ngôn ngữ trong dự án cần.
    pub(crate) fn install_servers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let mut count: HashMap<&str, usize> = HashMap::new();
        for f in p.symbols.paths().iter() { *count.entry(files::language(f)).or_default() += 1 }
        let mut need = BTreeSet::new();
        let mut names = BTreeSet::new();
        for l in count.into_keys() {
            if let lsp::Availability::Missing { program, install } = lsp::availability(l) { need.insert(install); names.insert(program); }
        }
        if need.is_empty() { return self.say(t("Mọi ngôn ngữ trong dự án đã có đủ language server"), false, cx) }
        let list = need.into_iter().collect::<Vec<_>>();
        let names = names.into_iter().collect::<Vec<_>>().join(", ");
        self.offer(names, list.join("\n"), list.join(if cfg!(windows) { "; " } else { " ; " }), window, cx);
    }

    /// Server vừa cài xong ở terminal: bật luôn, không bắt bấm lại.
    pub(crate) fn wake_servers(&mut self, cx: &mut Context<Self>) {
        let ix = self.active;
        let Some(p) = self.projects.get_mut(ix).filter(|p| p.state != State::Asleep && !p.absent.is_empty()) else { return };
        let waiting: BTreeSet<_> = p.tabs.iter().filter_map(|t| match t { Tab::File(f) if f.doc.is_none() && !f.plain => Some(f.language), _ => None }).collect();
        let mut any = false;
        for l in waiting {
            if let lsp::Availability::Ready { program } = lsp::availability(l) && p.absent.remove(program) { p.missing.remove(program); any = true }
        }
        if any { self.attach_all(ix, cx) }
    }
}

#[cfg(test)]
mod tests {
    use super::{as_lsp, patch};
    use lsp_types::{Position, Range, TextEdit};

    #[test]
    fn patches_text() {
        let e = |l, a, b, t: &str| TextEdit::new(Range::new(Position::new(l, a), Position::new(l, b)), t.into());
        assert_eq!(patch("é🙂 ab\r\nab", &[e(1, 0, 2, "xyz"), e(0, 4, 6, "c")]).unwrap(), "é🙂 c\r\nxyz");
        assert!(patch("ab", &[e(3, 0, 1, "x")]).is_none());
        assert!(patch("ab\ncd", &[e(0, 0, 9, "x")]).is_none());
        // Hai sửa đổi chồng nhau thì không đoán.
        assert!(patch("abcd", &[e(0, 0, 3, "x"), e(0, 1, 2, "y")]).is_none());
    }

    #[test]
    fn problems_read_as_lsp() {
        let p = esu_core::complete::check::Problem { line: 1, col: 2, end_line: 1, end_col: 5, severity: 4, code: "unused", message: "x".into() };
        let d: lsp_types::Diagnostic = serde_json::from_value(as_lsp(&p)).unwrap();
        assert_eq!((d.range.start.line, d.range.end.character, d.tags), (1, 5, Some(vec![lsp_types::DiagnosticTag::UNNECESSARY])));
    }
}
