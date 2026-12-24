//! Extension, marketplace, theme, ngôn ngữ, và cập nhật dữ liệu lẫn engine CVE.
use crate::app::*;
use crate::i18n::{self, t, tr};
use crate::project::*;
use crate::ui;
use esu_core::{lsp, security};
use esu_ext::engine;
use esu_ext::install::{self, Loaded, Update};
use esu_ext::registry::{Item as Listed, Registry};
use esu_ext::runtime::{self, Action, Outcome, Request};
use esu_ext::{manifest, package, sign};
use gpui_kit::*;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Kết quả tìm trên các marketplace.
#[derive(Default)]
pub struct Market {
    pub items: Vec<(Registry, Listed)>,
    pub errors: Vec<String>,
    pub loading: bool,
    pub updates: Vec<Update>,
    /// Extension đang tải.
    pub busy: BTreeSet<String>,
    pub engine: String,
    pub offer: Option<(Registry, engine::Offer)>,
}

impl Esu {
    /// Việc nền không gắn với dự án nào.
    pub fn job<R: Send + 'static>(
        &self, window: &mut Window, cx: &mut Context<Self>, work: impl FnOnce() -> R + Send + 'static,
        done: impl FnOnce(&mut Self, R, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let t = cx.background_executor().spawn(async move { work() });
        cx.spawn_in(window, async move |this, cx| {
            let r = t.await;
            let _ = this.update_in(cx, |this, window, cx| {
                done(this, r, window, cx);
                cx.notify();
            });
        })
        .detach();
    }

    // ---- Theme và ngôn ngữ ----

    /// (mã, tên) của mọi ngôn ngữ dùng được.
    pub fn languages(&self) -> Vec<(String, String)> {
        let mut v = vec![("vi".to_string(), "Tiếng Việt".to_string()), ("en".into(), "English".into())];
        v.extend(self.ext.loaded.iter().filter(|l| l.active()).flat_map(|l| l.manifest.contributes.locales.iter().map(|x| (format!("{}/{}", l.manifest.id, x.code), x.name.clone()))));
        v
    }

    pub fn themes(&self) -> Vec<String> {
        let more = self.ext.loaded.iter().filter(|l| l.active()).flat_map(|l| l.manifest.contributes.themes.iter().map(|x| x.name.clone()));
        ui::THEMES.iter().map(|s| s.to_string()).chain(more).collect()
    }

    /// Áp lại mọi thứ phụ thuộc cài đặt và extension đang bật.
    pub fn apply_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on: Vec<&Loaded> = self.ext.loaded.iter().filter(|l| l.active()).collect();
        let code = if self.language.is_empty() { i18n::system() } else { &self.language };
        let extra = on.iter().find_map(|l| {
            let x = l.manifest.contributes.locales.iter().find(|x| format!("{}/{}", l.manifest.id, x.code) == code)?;
            std::fs::read_to_string(l.dir.join(&x.file)).ok()
        });
        i18n::set(code, extra.as_deref());
        ui::palette(&self.theme, on.iter().flat_map(|l| &l.manifest.contributes.themes).find(|x| x.name == self.theme).map(|x| &x.colors));
        ui::theme(cx);
        for t in self.projects.iter().flat_map(|p| &p.tabs) { if let crate::project::Tab::Web(w) = t { w.clone().update(cx, |w, cx| w.recolor(cx)) } }
        let servers: Vec<lsp::ExtraServer> = on.iter().flat_map(|l| &l.manifest.contributes.servers).map(|s| (s.language.clone(), s.extensions.clone(), s.program.clone(), s.args.clone(), s.install.clone())).collect();
        lsp::set_extra(&servers);
        crate::menus::set(cx);
        if let Some(b) = &self.menu_bar { b.update(cx, |b, cx| b.reload(cx)) }
        for (i, s) in [(&self.palette_input, "Gõ để lọc"), (&self.search_input, "Tìm trong dự án"), (&self.ext_input, "Tìm extension")] {
            i.update(cx, |i, cx| i.set_placeholder(t(s), window, cx));
        }
        for (i, s) in [(&self.commit_input, "Nội dung commit"), (&self.chat_input, "Hỏi Claude. Gõ / để xem lệnh, @ để nhắc file")] {
            i.update(cx, |i, cx| i.set_placeholder(t(s), window, cx));
        }
        window.refresh();
    }

    // ---- Marketplace ----

    pub fn search_market(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let q = self.ext_input.read(cx).value().trim().to_string();
        let from = self.ext.registries().to_vec();
        self.market.loading = !from.is_empty();
        let asked = q.clone();
        self.job(window, cx, move || from.into_iter().map(|r| (r.search(&q, 1), r)).collect::<Vec<_>>(), move |this, all, _, cx| {
            // Người dùng đã gõ tiếp: kết quả này cũ rồi.
            if this.ext_input.read(cx).value().trim() != asked {
                return;
            }
            (this.market.items, this.market.errors, this.market.loading) = (vec![], vec![], false);
            for (r, from) in all {
                match r {
                    Ok(p) => this.market.items.extend(p.items.into_iter().map(|i| (from.clone(), i))),
                    Err(e) => this.market.errors.push(format!("{}: {}", from.name, i18n::message(&format!("{e:#}")))),
                }
            }
        });
        cx.notify();
    }

    pub fn add_market(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.job(window, cx, move || Registry::discover(&url), |this, r, window, cx| {
            let r = match r {
                Ok(r) => r,
                Err(e) => return this.say(format!("{e:#}"), true, cx),
            };
            let text = tr!("{}\n{}\n\nVân tay khoá ký:\n{}\n\nHãy so vân tay này với bản người vận hành công bố. Mọi gói và engine CVE từ đây sẽ được kiểm bằng khoá này.", r.name, r.url, sign::fingerprint(&r.key));
            let a = window.prompt(PromptLevel::Info, t("Thêm marketplace này?"), Some(&text), &[t("Huỷ"), t("Thêm")], cx);
            cx.spawn_in(window, async move |this, cx| {
                if a.await != Ok(1) { return }
                let _ = this.update_in(cx, |this, window, cx| {
                    match this.ext.add_registry(r) {
                        Ok(()) => this.search_market(window, cx),
                        Err(e) => this.say(format!("{e:#}"), true, cx),
                    }
                    this.check_market(window, cx);
                });
            })
            .detach();
        });
    }

    pub fn remove_market(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.ext.remove_registry(url) {
            self.say(format!("{e:#}"), true, cx);
        }
        self.market.offer = None;
        self.search_market(window, cx);
    }

    /// Tải bản mới nhất từ marketplace rồi hỏi quyền.
    pub fn fetch_ext(&mut self, r: Registry, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.market.busy.insert(id.clone()) {
            return;
        }
        let (r2, id2) = (r.clone(), id.clone());
        let work = move || {
            let d = r2.detail(&id2)?;
            let v = d.latest().ok_or_else(|| anyhow::anyhow!("Không có bản nào chạy được với IDE này"))?;
            r2.fetch(&id2, v)
        };
        self.job(window, cx, work, move |this, b, window, cx| {
            this.market.busy.remove(&id);
            match b {
                Ok(b) => this.offer_ext(b, r.url, window, cx),
                Err(e) => this.say(format!("{id}: {}", i18n::message(&format!("{e:#}"))), true, cx),
            }
        });
        cx.notify();
    }

    pub fn install_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(t("Cài extension").into()) };
        self.choose_paths(options, window, cx, |this, v, window, cx| this.install_path(&v[0], window, cx));
    }

    pub fn install_path(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        match path.metadata().map(|m| m.len() <= package::MAX_PACKAGE).and_then(|ok| if ok { std::fs::read(path) } else { Err(std::io::Error::other(t("Gói quá lớn"))) }) {
            Ok(b) => self.offer_ext(b, String::new(), window, cx),
            Err(e) => self.say(format!("{}: {e}", path.display()), true, cx),
        }
    }

    /// Hiện đủ các quyền; chỉ cài khi người dùng đồng ý. Bản mới không xin thêm quyền thì cài luôn.
    fn offer_ext(&mut self, bytes: Vec<u8>, source: String, window: &mut Window, cx: &mut Context<Self>) {
        let m = match package::inspect(&bytes) {
            Ok(m) => m,
            Err(e) => return self.say(format!("{e:#}"), true, cx),
        };
        let needs = m.needs();
        let old = self.ext.get(&m.id).filter(|l| l.entry.source == source && !source.is_empty());
        if old.is_some_and(|l| needs.within(&l.entry.granted)) {
            return self.finish_ext(bytes, source, needs, window, cx);
        }
        let list = needs.describe();
        let list = if list.is_empty() { t("Không cần quyền nào.").to_string() } else { list.iter().map(|x| format!("• {}\n", i18n::message(x))).collect() };
        let from = if source.is_empty() { t("Cài từ file, không có chữ ký để kiểm ai là người viết.").to_string() } else { tr!("Từ {source}. Chữ ký hợp lệ.") };
        let title = if old.is_some() { tr!("{} {} xin thêm quyền", m.name, m.version) } else { tr!("Cài {} {}?", m.name, m.version) };
        let a = window.prompt(PromptLevel::Info, &title, Some(&format!("{}\n{from}\n\n{list}", m.id)), &[t("Huỷ"), t("Cài")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if a.await == Ok(1) {
                let _ = this.update_in(cx, |this, window, cx| this.finish_ext(bytes, source, needs, window, cx));
            }
        })
        .detach();
    }

    fn finish_ext(&mut self, bytes: Vec<u8>, source: String, granted: manifest::Permissions, window: &mut Window, cx: &mut Context<Self>) {
        match self.ext.install(&bytes, &source, &granted) {
            Ok(m) => {
                self.market.updates.retain(|u| !matches!(u, Update::Available { id, .. } if *id == m.id));
                self.say(tr!("Đã cài {} {}", m.name, m.version), false, cx);
                self.ext_changed(window, cx);
            }
            Err(e) => self.say(format!("{e:#}"), true, cx),
        }
    }

    fn ext_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_look(window, cx);
        // Server vừa có thêm hoặc vừa mất: thử nối lại các file đang mở.
        for p in &mut self.projects {
            p.missing.clear();
        }
        if !self.projects.is_empty() {
            self.relabel(self.active);
            self.attach_all(self.active, cx);
        }
        cx.notify();
    }

    pub fn enable_ext(&mut self, id: &str, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.ext.enable(id, on) {
            self.say(format!("{e:#}"), true, cx);
        }
        self.ext_changed(window, cx);
    }

    pub fn uninstall_ext(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let a = window.prompt(PromptLevel::Warning, &tr!("Gỡ {id}?"), Some(t("Dữ liệu extension này đã lưu trên máy cũng bị xoá.")), &[t("Huỷ"), t("Gỡ")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if a.await != Ok(1) { return }
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(e) = this.ext.uninstall(&id) {
                    this.say(format!("{e:#}"), true, cx);
                }
                this.ext_changed(window, cx);
            });
        })
        .detach();
    }

    /// Hỏi bản mới của extension và của engine CVE.
    pub fn check_market(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (sources, from) = (self.ext.sources(), self.ext.registries().to_vec());
        let work = move || {
            let have = security::CVE.find().and_then(|e| security::CVE.version(&e)).unwrap_or_default();
            let offer = from.into_iter().find_map(|r| Some((r.clone(), engine::check(&r, security::CVE, &have).ok()??)));
            (install::check_updates(sources), have, offer)
        };
        self.job(window, cx, work, |this, (updates, have, offer), window, cx| {
            (this.market.engine, this.market.offer) = (have, offer);
            for u in &updates {
                if let Update::Revoked { id } = u && this.ext.get(id).is_some_and(|l| l.entry.enabled) {
                    this.enable_ext(id, false, window, cx);
                    this.say(tr!("Đã tắt {id}: người phát hành đã thu hồi bản này"), true, cx);
                }
            }
            this.market.updates = updates.into_iter().filter(|u| matches!(u, Update::Available { .. })).collect();
        });
    }

    pub fn install_engine(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((r, o)) = self.market.offer.take() else { return };
        let v = o.release.version.clone();
        self.job(window, cx, move || engine::install(&r, security::CVE, &o, &security::CVE.installed()?), move |this, r, window, cx| {
            match r {
                Ok(()) => {
                    this.say(tr!("Đã cập nhật engine CVE lên {v}"), false, cx);
                    this.scan_all(window, cx);
                }
                Err(e) => this.say(format!("{e:#}"), true, cx),
            }
            this.check_market(window, cx);
        });
    }

    // ---- Chạy extension ----

    /// (extension, lệnh, tên hiện) của mọi lệnh đang dùng được.
    pub fn ext_commands(&self) -> Vec<(String, String, String)> {
        self.ext.loaded.iter().filter(|l| l.active()).flat_map(|l| l.manifest.contributes.commands.iter().map(|c| (l.manifest.id.clone(), c.id.clone(), format!("{}: {}", l.manifest.name, c.title)))).collect()
    }

    pub fn run_ext(&mut self, id: &str, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = self.ext.get(id).filter(|l| l.active()).cloned() else { return };
        let path = self.cur().and_then(Project::file).map(|f| f.path.clone());
        self.call_ext(l, "command", command, path, window, cx);
    }

    pub fn ext_event(&mut self, event: &'static str, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let on: Vec<_> = self.ext.loaded.iter().filter(|l| l.active() && l.manifest.events.contains(event)).cloned().collect();
        for l in on {
            self.call_ext(l, event, "", Some(path.into()), window, cx);
        }
    }

    fn call_ext(&mut self, l: Loaded, event: &'static str, command: &str, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let ix = self.active;
        let Some(p) = self.projects.get_mut(ix) else { return self.say(t("Hãy mở một dự án trước"), true, cx) };
        let (id, root, name) = (p.id, p.root.clone(), l.manifest.name.clone());
        let mut r = Request { event: event.into(), command: command.into(), file: path.as_ref().map(|f| p.rel(f).display().to_string()), ..Default::default() };
        let mut before = None;
        if let Some(f) = path.as_ref().and_then(|f| p.find(f)) {
            let e = f.editor.read(cx);
            before = Some(e.value());
            (r.language, r.text, r.selection) = (f.language.into(), Some(e.value().to_string()), Some(e.selected_value().to_string()));
        }
        self.job(window, cx, move || runtime::call(&l, &root, r), move |this, r, window, cx| match r {
            Ok(o) => this.ext_done(id, path, before, event == "save", &name, o, window, cx),
            Err(e) => this.say(format!("{name}: {}", i18n::message(&format!("{e:#}"))), true, cx),
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn ext_done(&mut self, id: u64, path: Option<PathBuf>, before: Option<SharedString>, saved: bool, name: &str, o: Outcome, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.projects.iter().position(|p| p.id == id) else { return };
        for a in o.actions {
            match a {
                Action::Message { text, error } => self.say(format!("{name}: {}", text.chars().take(500).collect::<String>()), error, cx),
                Action::Edit { text } | Action::Insert { text } if path.is_none() => self.say(tr!("{name}: chưa mở file nào để ghi {} ký tự", text.len()), true, cx),
                Action::Edit { text } => {
                    let Some(f) = self.projects[ix].find(path.as_ref().unwrap()) else { continue };
                    // Người dùng đã gõ tiếp trong lúc extension chạy: giữ bản của họ.
                    if before.as_ref() != Some(&f.editor.read(cx).value()) {
                        self.say(tr!("{name}: file đã đổi trong lúc chạy nên không ghi đè"), true, cx);
                        continue;
                    }
                    if before.as_ref().is_some_and(|b| **b == *text) { continue }
                    f.editor.clone().update(cx, |e, cx| {
                        let (at, scroll) = (e.cursor(), e.scroll_offset());
                        e.replace_all(text, window, cx);
                        let mut at = at.min(e.text().len());
                        while !e.text().is_char_boundary(at) { at -= 1 }
                        e.set_selected_range(at..at, cx);
                        e.set_scroll_offset(scroll, cx);
                    });
                    self.edited(path.as_ref().unwrap(), cx);
                    if saved && let Some(tab) = self.projects[ix].tabs.iter().position(|t| matches!(t, Tab::File(f) if Some(&f.path) == path.as_ref())) {
                        self.save_quietly(ix, tab, window, cx);
                    }
                }
                Action::Insert { text } => {
                    if let Some(f) = self.projects[ix].find(path.as_ref().unwrap()) {
                        f.editor.clone().update(cx, |e, cx| e.insert(text, window, cx));
                    }
                }
                Action::Report { title, markdown } if ix == self.active => {
                    if let Some(p) = self.cur_mut() { p.tabs.retain(|t| !matches!(t, Tab::Page(Page::Report(x, _)) if **x == *title)) }
                    self.page(Page::Report(title.into(), markdown.into()), window, cx);
                }
                Action::Open { path, line } if ix == self.active => {
                    let f = self.projects[ix].root.join(path);
                    self.open(&f, Some((line.max(1) - 1, 0)), None, window, cx);
                }
                Action::Report { .. } | Action::Open { .. } => {}
            }
        }
    }

    // ---- CVE ----

    /// Tải dữ liệu mới rồi quét lại mọi dự án. `quiet`: chạy tự động theo giờ.
    pub fn update_cves(&mut self, quiet: bool, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.updating, true) {
            return;
        }
        // Lỗi mạng thì đợi nửa giờ mới thử lại, không gọi dồn dập.
        self.cve_retry = now() + 1800;
        self.job(window, cx, || security::update(&security::CVE.find()?), move |this, r, window, cx| {
            this.updating = false;
            match r {
                Ok(()) => {
                    this.cve.updated = now();
                    if !quiet { this.say(t("Đã cập nhật dữ liệu CVE"), false, cx) }
                    this.scan_all(window, cx);
                    this.persist(cx);
                }
                Err(e) if quiet => this.market.errors = vec![tr!("Cập nhật CVE: {e:#}")],
                Err(e) => this.say(tr!("Cập nhật CVE: {e:#}"), true, cx),
            }
        });
        cx.notify();
    }

    /// Quét lần lượt mọi dự án, báo những lỗ hổng chưa từng thấy.
    pub fn scan_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all: Vec<_> = self.projects.iter().map(|p| (p.id, p.root.clone())).collect();
        self.job(window, cx, move || {
            let e = security::CVE.find();
            all.into_iter().filter_map(|(id, root)| Some((id, security::scan(e.as_ref().ok()?, &root).ok()?))).collect::<Vec<_>>()
        }, |this, all, _, cx| {
            let (mut new, mut count) = (vec![], 0);
            for (id, r) in all {
                let n = this.fresh_cves(id, &r);
                if let Some(p) = this.projects.iter_mut().find(|p| p.id == id) {
                    if n > 0 { new.push(tr!("{} ở {}", n, p.name)) }
                    count += n;
                    p.report = Some(Ok(r));
                }
            }
            if !new.is_empty() {
                this.new_cves += count;
                this.say(tr!("Lỗ hổng mới: {}", new.join(", ")), true, cx);
            }
        });
    }

    /// Số lỗ hổng chưa từng báo cho dự án này. Lần quét đầu chỉ ghi nhớ.
    pub fn fresh_cves(&mut self, id: u64, r: &security::Report) -> usize {
        let Some(root) = self.projects.iter().find(|p| p.id == id).map(|p| p.root.display().to_string()) else { return 0 };
        let file = "seen-cves.json";
        let mut seen: BTreeMap<String, BTreeSet<String>> = std::fs::read(self.store.dir().join(file)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let first = !seen.contains_key(&root);
        let known = seen.entry(root).or_default();
        let n = r.findings.iter().filter(|f| known.insert(format!("{} {}", f.id, f.package))).count();
        if (n > 0 || first) && let Ok(b) = serde_json::to_vec(&seen) {
            let _ = self.store.write(file, &b);
        }
        if first { 0 } else { n }
    }
}
