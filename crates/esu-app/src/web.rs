//! Trang web trong một tab, dùng trình duyệt có sẵn của hệ điều hành.
//! Trang là một khung riêng của hệ điều hành nằm đè lên GPUI, nên phải ẩn đi mỗi khi có menu hay bảng chọn.
use crate::app::Esu;
use crate::i18n::{t, tr};
use crate::ui::*;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use esu_core::browser;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;

/// Linux chưa nhúng được trang web, link mở ở trình duyệt ngoài.
pub const HERE: bool = cfg!(any(target_os = "macos", windows));

/// Trang chỉ được đi tới địa chỉ web, không được mở file trên máy hay gọi app khác.
pub fn allowed(url: &str) -> bool {
    let scheme = url.split(':').next().unwrap_or("").to_lowercase();
    matches!(scheme.as_str(), "http" | "https") || url == "about:blank" || url == "about:srcdoc" || scheme == "blob"
}

/// Địa chỉ người dùng gõ. Không đoán thành từ khoá, để chữ gõ nhầm không bị gửi cho máy tìm kiếm.
fn address(text: &str) -> Option<String> {
    let s = text.trim();
    if s.is_empty() || s.contains(char::is_whitespace) { return None }
    if let Some((scheme, rest)) = s.split_once("://") { return (matches!(scheme.to_lowercase().as_str(), "http" | "https") && !rest.is_empty()).then(|| s.into()) }
    let host = s.split(['/', '?', '#']).next()?;
    let (name, port) = match host.rsplit_once(':') { Some((n, p)) if !n.ends_with(':') && p.bytes().all(|b| b.is_ascii_digit()) && !p.is_empty() => (n, true), _ => (host, false) };
    // Máy đang chạy thử thường không có chứng chỉ.
    let near = name == "localhost" || name.ends_with(".localhost") || name == "[::1]" || name.parse::<std::net::Ipv4Addr>().is_ok();
    if name.is_empty() || name.contains(':') && !near || !(near || port || name.contains('.') && !name.starts_with('.') && !name.ends_with('.')) { return None }
    Some(format!("{}://{s}", if near { "http" } else { "https" }))
}

fn host(url: &str) -> &str {
    let s = url.split_once("://").map_or(url, |x| x.1);
    s.split(['/', '?', '#']).next().unwrap_or(s).rsplit('@').next().unwrap_or(s)
}

#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
enum Event {
    Started(String),
    Finished(String),
    Title(String),
    /// Trang muốn mở một cửa sổ mới.
    Open(String),
    Download(String),
}

/// Tab đang giao cho Claude.
#[derive(Default)]
struct Driven {
    /// Trang ngoài máy này được dùng cho tới khi đóng tab, và trang người dùng đã từ chối.
    once: HashSet<String>,
    no: HashSet<String>,
    /// Đang hỏi người dùng về trang này, và địa chỉ sẽ mở nếu họ đồng ý.
    asking: Option<(String, Option<String>)>,
    /// Lần mở gần nhất bị từ chối.
    refused: Option<String>,
    /// Việc Claude vừa làm: loại và tên phần tử.
    step: Option<(String, String)>,
    /// Trang có sẵn script đọc lỗi từ lúc bắt đầu tải.
    early: bool,
}

pub struct Web {
    esu: WeakEntity<Esu>,
    pub url: String,
    title: String,
    address: Entity<InputState>,
    #[cfg(any(target_os = "macos", windows))]
    page: Option<Entity<gpui_webview::WebView>>,
    /// Nơi trình duyệt cất cookie và bộ nhớ đệm trên Windows; macOS tự chọn chỗ.
    #[cfg_attr(not(windows), allow(dead_code))]
    data: PathBuf,
    shown: bool,
    loading: bool,
    /// Trang đã bắt đầu hiện, dù có thể chưa tải xong.
    came: bool,
    driven: Option<Driven>,
    /// Bề ngang khung trang, để thử giao diện hẹp. `None` là đầy tab.
    width: Option<f32>,
    /// Lời nhắn trên đầu trang, kèm địa chỉ để mở ở trình duyệt ngoài.
    note: Option<(String, String)>,
    /// Đếm số lần đi tới địa chỉ mới, để đồng hồ chờ cũ không báo nhầm.
    turn: usize,
    pub focus: FocusHandle,
    events: async_channel::Sender<Event>,
    _keep: Vec<Subscription>,
}

impl Web {
    /// Trang chỉ được tải khi tab hiện ra lần đầu.
    pub fn new(esu: WeakEntity<Esu>, url: String, data: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder(t("Địa chỉ web, vd. localhost:3000")).default_value(url.clone()));
        let keep = vec![cx.subscribe_in(&address, window, |this, _, e: &InputEvent, window, cx| if let InputEvent::PressEnter { .. } = e { this.submit(window, cx) })];
        let (tx, rx) = async_channel::unbounded();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(e) = rx.recv().await {
                if this.update_in(cx, |this, window, cx| this.on(e, window, cx)).is_err() { return }
            }
        }).detach();
        Self {
            esu, url, title: String::new(), address, data, shown: false, loading: false, came: false, driven: None, width: None, note: None, turn: 0, focus: cx.focus_handle(), events: tx, _keep: keep,
            #[cfg(any(target_os = "macos", windows))]
            page: None,
        }
    }

    pub fn name(&self) -> String {
        if !self.title.trim().is_empty() { return self.title.chars().take(40).collect() }
        if self.url.is_empty() { t("Trang web").into() } else { host(&self.url).into() }
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.address.read(cx).value().to_string();
        match address(&text) {
            Some(url) => { self.go(url, window, cx); self.grab(window, cx) }
            None => { self.note = Some((t("Địa chỉ chưa đúng. Ví dụ: localhost:3000 hoặc example.com").into(), String::new())); cx.notify() }
        }
    }

    pub fn go(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.url = url;
        self.came = false;
        self.title.clear();
        self.type_in(window, cx);
        #[cfg(any(target_os = "macos", windows))]
        if let Some(p) = &self.page { let _ = p.read(cx).raw().load_url(&self.url); }
        self.wait(cx);
        self.changed(cx);
    }

    /// Đưa địa chỉ đang mở lên ô địa chỉ.
    fn type_in(&self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.url.clone();
        self.address.update(cx, |a, cx| a.set_value(url, window, cx));
    }

    /// Trình duyệt không báo khi không tới được máy chủ, nên chờ lâu quá thì nhắc.
    fn wait(&mut self, cx: &mut Context<Self>) {
        (self.loading, self.note) = (true, None);
        self.turn += 1;
        let turn = self.turn;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = this.update(cx, |this, cx| if this.turn == turn && this.loading {
                this.note = Some((tr!("{} chưa trả lời. Kiểm tra địa chỉ hoặc bấm tải lại.", host(&this.url)), this.url.clone()));
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    /// Tên tab do `Esu` vẽ.
    fn changed(&self, cx: &mut Context<Self>) {
        cx.notify();
        // `Esu` có thể đang là bên gọi, nên báo sau khi nó xong.
        let esu = self.esu.clone();
        cx.defer(move |cx| { let _ = esu.update(cx, |_, cx| cx.notify()); });
    }

    fn on(&mut self, e: Event, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            Event::Started(url) | Event::Finished(url) if !allowed(&url) || url.starts_with("about:") => {}
            Event::Started(url) => {
                // Trang đã trả lời: đồng hồ chờ không còn ý nghĩa.
                self.turn += 1;
                (self.url, self.loading, self.note, self.came) = (url, true, None, true);
                self.type_in(window, cx);
                if self.driven.as_ref().is_some_and(|d| !d.early) { self.listen(cx) }
                self.changed(cx);
            }
            Event::Finished(url) => { (self.url, self.loading, self.came) = (url, false, true); self.changed(cx) }
            Event::Title(s) => {
                self.title = s;
                // Trang một màn hình tự đổi địa chỉ mà không tải lại.
                #[cfg(any(target_os = "macos", windows))]
                if let Some(u) = self.page.as_ref().and_then(|p| p.read(cx).raw().url().ok()).filter(|u| allowed(u) && !u.starts_with("about:") && *u != self.url) {
                    self.url = u;
                    self.type_in(window, cx);
                }
                self.changed(cx);
            }
            // Claude chỉ có một tab, nên trang mới mở ngay tại chỗ.
            Event::Open(url) if allowed(&url) && self.driven.is_some() => self.go(url, window, cx),
            Event::Open(url) if allowed(&url) => {
                let esu = self.esu.clone();
                window.defer(cx, move |window, cx| { let _ = esu.update(cx, |e, cx| e.browse(&url, false, window, cx)); });
            }
            Event::Open(_) => {}
            Event::Download(url) => { self.note = Some((t("Trang này muốn tải một file về. Hãy tải bằng trình duyệt của bạn.").into(), url)); self.loading = false; cx.notify() }
        }
    }

    /// Ẩn hoặc hiện khung trang. Gọi mỗi lần vẽ cửa sổ.
    pub fn show(&mut self, on: bool, cx: &mut Context<Self>) {
        self.shown = on;
        #[cfg(any(target_os = "macos", windows))]
        if let Some(p) = &self.page && p.read(cx).visible() != on { let _ = p.read(cx).set_visible(on); }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = cx;
    }

    /// Báo cho trang biết app đang dùng nền sáng hay tối.
    pub fn recolor(&self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(p) = &self.page { let _ = p.read(cx).set_theme(if luma_dark() { wry::Theme::Dark } else { wry::Theme::Light }); }
        cx.notify();
    }

    /// Đưa bàn phím vào trang, hoặc vào ô địa chỉ khi chưa có trang.
    pub fn grab(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.url.is_empty() { return self.address.update(cx, |a, cx| a.focus(window, cx)) }
        #[cfg(any(target_os = "macos", windows))]
        if let Some(p) = self.page.clone() {
            window.focus(&p.read(cx).focus_handle(cx), cx);
            if self.shown { let _ = p.read(cx).focus(); }
            return;
        }
        window.focus(&self.focus, cx);
    }

    #[cfg(any(target_os = "macos", windows))]
    fn build(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use wry::{NewWindowResponse, PageLoadEvent, PermissionResponse, Theme, WebContext, WebViewBuilder};
        // Thư mục cài app có thể không ghi được, nên chỉ rõ chỗ cất dữ liệu.
        let mut context = WebContext::new(Some(self.data.clone()));
        let tx = || self.events.clone();
        let (load, title, open, save) = (tx(), tx(), tx(), tx());
        let builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_url(&self.url)
            .with_back_forward_navigation_gestures(true)
            .with_hotkeys_zoom(true)
            .with_devtools(cfg!(debug_assertions))
            .with_focused(false)
            .with_navigation_handler(|url| allowed(&url))
            .with_permission_handler(|_| PermissionResponse::Deny)
            .with_new_window_req_handler(move |url, _| { let _ = open.try_send(Event::Open(url)); NewWindowResponse::Deny })
            .with_download_started_handler(move |url, _| { let _ = save.try_send(Event::Download(url)); false })
            .with_document_title_changed_handler(move |s| { let _ = title.try_send(Event::Title(s)); })
            .with_on_page_load_handler(move |e, url| { let _ = load.try_send(match e { PageLoadEvent::Started => Event::Started(url), PageLoadEvent::Finished => Event::Finished(url) }); });
        let builder = if let Some(d) = &mut self.driven {
            d.early = true;
            builder.with_initialization_script_for_main_only(browser::early(), true)
        } else { builder };
        match gpui_webview::WebView::build(builder, window, cx) {
            Ok(p) => {
                let _ = p.set_theme(if luma_dark() { Theme::Dark } else { Theme::Light });
                let _ = p.set_visible(self.shown);
                self.page = Some(cx.new(|_| p));
                self.wait(cx);
                if self.focus.is_focused(window) { cx.on_next_frame(window, |this, window, cx| this.grab(window, cx)) }
            }
            // Vd. máy Windows chưa có WebView2.
            Err(e) => { log::warn!("webview: {e}"); self.note = Some((t("Máy này chưa hiện được trang web trong app.").into(), self.url.clone())) }
        }
    }

    fn bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let out = self.url.clone();
        #[cfg(any(target_os = "macos", windows))]
        let act = |id: &'static str, i: I, label: &'static str, f: fn(&gpui_webview::WebView), cx: &mut Context<Self>| icon_button(id, i, label).on_click(cx.listener(move |this, _, _, cx| if let Some(p) = &this.page { f(p.read(cx)) }));
        let bar = div().h(px(34.)).flex_none().flex().items_center().gap(px(4.)).px(px(8.)).border_b_1().border_color(c(LINE));
        #[cfg(any(target_os = "macos", windows))]
        let bar = bar
            .child(act("web-back", I::ArrowLeft, t("Trang trước"), |p| { let _ = p.raw().evaluate_script("history.back()"); }, cx))
            .child(act("web-next", I::ArrowRight, t("Trang sau"), |p| { let _ = p.raw().evaluate_script("history.forward()"); }, cx))
            .child(icon_button("web-reload", I::RefreshCw, t("Tải lại")).on_click(cx.listener(|this, _, window, cx| { let url = this.url.clone(); if !url.is_empty() { this.go(url, window, cx) } })));
        let narrow = self.width;
        let sizes = [(None, I::Maximize2, t("Đầy tab")), (Some(768.), I::Tablet, t("Rộng như máy tính bảng")), (Some(390.), I::Smartphone, t("Rộng như điện thoại"))];
        let next = (sizes.iter().position(|s| s.0 == narrow).unwrap_or(0) + 1) % sizes.len();
        let hand = self.driven.is_none() && !self.url.is_empty();
        let bar = bar.when(HERE, |d| d.child(icon_button("web-size", sizes[next].1, sizes[next].2).on_click(cx.listener(move |this, _, _, cx| { this.width = sizes[next].0; cx.notify() })))
            .when(hand, |d| d.child(icon_button("web-hand", I::Bot, t("Giao tab này cho Claude")).on_click(cx.listener(|this, _, window, cx| {
                let (esu, me) = (this.esu.clone(), cx.entity());
                window.defer(cx, move |_, cx| { let _ = esu.update(cx, |e, cx| e.hand_over(&me, cx)); });
            })))));
        bar.child(div().flex_1().min_w_0().child(Input::new(&self.address).appearance(false).h(px(26.)).text_size(px(12.))))
            .when(self.loading, |d| d.child(div().flex_none().text_size(px(12.)).text_color(c(MUT)).child(t("Đang mở trang…"))))
            .when(!out.is_empty(), |d| d.child(icon_button("web-out", I::ExternalLink, t("Mở bằng trình duyệt")).on_click(move |_, _, cx| cx.open_url(&out))))
    }
}

// ---- Claude dùng trang ----

impl Web {
    pub fn driven(&self) -> bool {
        self.driven.is_some()
    }

    /// Giao hoặc lấy lại tab. Giao tab đang mở nghĩa là đồng ý cho dùng trang đang hiện.
    pub fn hand(&mut self, on: bool, cx: &mut Context<Self>) {
        self.driven = on.then(|| Driven { once: browser::site(&self.url).into_iter().collect(), ..Driven::default() });
        if on && self.came { self.listen(cx) }
        self.changed(cx);
    }

    /// Bắt đầu ghi console và lỗi của trang đang hiện.
    fn listen(&self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(p) = &self.page { let _ = p.read(cx).raw().evaluate_script(browser::early()); }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = cx;
    }

    /// Địa chỉ thật của trang lúc này; trang có thể vừa tự chuyển đi nơi khác.
    fn at(&self, cx: &App) -> String {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(u) = self.page.as_ref().and_then(|p| p.read(cx).raw().url().ok()).filter(|u| !u.is_empty()) { return u }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = cx;
        self.url.clone()
    }

    /// Claude có được dùng trang này không. Chưa rõ thì hỏi người dùng.
    fn gate(&mut self, url: &str, sites: &[String], then: Option<String>, cx: &mut Context<Self>) -> Option<Value> {
        let site = browser::site(url)?;
        let d = self.driven.as_mut()?;
        if d.once.contains(&site) || sites.contains(&site) { return None }
        if d.no.contains(&site) { return Some(json!({"state": "denied", "site": site})) }
        if d.asking.as_ref().is_none_or(|a| a.0 != site) { d.asking = Some((site.clone(), then)); cx.notify() }
        Some(json!({"state": "ask", "site": site}))
    }

    pub fn open_for_claude(&mut self, v: &Value, sites: &[String], window: &mut Window, cx: &mut Context<Self>) -> Value {
        if let Some(w) = v["width"].as_f64() { self.width = (w >= 1.).then(|| w.clamp(240., 4000.) as f32); self.resize(window, cx) }
        if let Some(d) = &mut self.driven { (d.asking, d.refused) = (None, None) }
        if let Some(url) = v["url"].as_str().filter(|u| !u.trim().is_empty()) {
            let Some(url) = (if browser::web(url) { Some(url.to_string()) } else { address(url) }).filter(|u| browser::web(u)) else { return json!({"error": "Địa chỉ phải là http hoặc https"}) };
            if let Some(v) = self.gate(&url, sites, Some(url.clone()), cx) { return v }
            self.go(url, window, cx);
            self.prepare(window, cx);
        } else {
            match v["go"].as_str() {
                Some("reload") => { let url = self.at(cx); self.go(url, window, cx) }
                #[cfg(any(target_os = "macos", windows))]
                Some(way @ ("back" | "forward")) => if let Some(p) = &self.page { let _ = p.read(cx).raw().evaluate_script(if way == "back" { "history.back()" } else { "history.forward()" }); },
                _ if self.url.is_empty() => return json!({"error": "Thiếu url"}),
                _ => {}
            }
        }
        self.state(sites, cx)
    }

    /// Cửa sổ đang bị che thì không vẽ lại, nhưng Claude vẫn cần trang: dựng luôn, ẩn, với cỡ gần đúng.
    /// Lần vẽ tới sẽ đặt đúng chỗ.
    fn prepare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", windows))]
        if self.page.is_none() {
            self.build(window, cx);
            if let Some(p) = &self.page { let _ = p.read(cx).set_visible(false); }
            self.resize(window, cx);
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = (window, cx);
    }

    fn resize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", windows))]
        if let Some(p) = &self.page {
            let p = p.read(cx);
            let now = p.bounds().size;
            let full = if f32::from(now.width) > 1. && self.width.is_none() { now } else { let v = window.viewport_size(); size(v.width * 0.6, v.height - px(110.)) };
            let w = self.width.map_or(full.width, |w| px(w).min(full.width));
            let at = wry::dpi::LogicalPosition::new(f64::from(p.bounds().origin.x), f64::from(p.bounds().origin.y));
            let _ = p.set_bounds(wry::Rect { position: at.into(), size: wry::dpi::LogicalSize::new(f64::from(w), f64::from(full.height)).into() });
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = window;
        cx.notify();
    }

    pub fn state(&mut self, sites: &[String], cx: &mut Context<Self>) -> Value {
        let Some(d) = &self.driven else { return json!({"state": "missing"}) };
        if let Some((site, _)) = &d.asking { return json!({"state": "ask", "site": site}) }
        if let Some(site) = &d.refused { return json!({"state": "denied", "site": site}) }
        if self.url.is_empty() { return json!({"state": "missing"}) }
        let url = self.at(cx);
        #[cfg(any(target_os = "macos", windows))]
        if self.page.is_none() && let Some((n, _)) = &self.note { return json!({"state": "off", "note": n}) }
        #[cfg(any(target_os = "macos", windows))]
        let ready = self.page.is_some() && !self.loading;
        #[cfg(not(any(target_os = "macos", windows)))]
        let ready = false;
        if !ready { return json!({"state": "loading", "url": self.url, "shown": self.came}) }
        self.gate(&url, sites, None, cx).unwrap_or_else(|| json!({"state": "ready", "url": url}))
    }

    /// Nhờ trang làm một việc. Trả lời qua `back` vì trang chạy script không đồng bộ.
    pub fn call(&mut self, v: &Value, sites: &[String], back: Sender<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.state(sites, cx);
        let shown = now["state"] == "loading" && now["shown"] == true;
        if now["state"] != "ready" && !shown { let _ = back.send(now); return }
        let url = self.at(cx);
        if shown && let Some(v) = self.gate(&url, sites, None, cx) { let _ = back.send(v); return }
        #[cfg(any(target_os = "macos", windows))]
        if let Some(p) = &self.page {
            if v["do"] == "shot" {
                let raw = p.read(cx).raw();
                let size = raw.bounds().map(|r| r.size.to_logical::<f32>(f64::from(window.scale_factor()))).map_or((0., 0.), |s| (s.width, s.height));
                crate::web_shot::take(raw, size, back);
                return;
            }
            let Some(js) = browser::script(v["call"].as_str().unwrap_or(""), &v["args"], browser::local(&url)) else { let _ = back.send(json!({"error": "Không hiểu yêu cầu"})); return };
            let _ = p.read(cx).raw().evaluate_script_with_callback(&js, move |s| {
                // Kết quả là chuỗi JSON nằm trong một chuỗi JSON. Trống nghĩa là trang vừa chuyển đi giữa chừng.
                let v = serde_json::from_str::<String>(&s).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok());
                let _ = back.send(v.unwrap_or_else(|| json!({"state": "loading", "lost": true})));
            });
            return;
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = window;
        let _ = back.send(json!({"state": "missing"}));
    }

    pub fn step(&mut self, v: &Value, cx: &mut Context<Self>) {
        let s = |k: &str| v[k].as_str().unwrap_or("").chars().take(60).collect::<String>();
        if let Some(d) = &mut self.driven { d.step = Some((s("verb"), s("what"))); cx.notify() }
    }

    fn answer(&mut self, yes: bool, always: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.driven else { return };
        let Some((site, then)) = d.asking.take() else { return };
        if !yes { d.no.insert(site.clone()); d.refused = Some(site); return cx.notify() }
        d.once.insert(site.clone());
        if always {
            let (esu, me) = (self.esu.clone(), cx.entity());
            window.defer(cx, move |_, cx| { let _ = esu.update(cx, |e, cx| e.always_allow(&me, site, cx)); });
        }
        if let Some(url) = then { self.go(url, window, cx) }
        cx.notify();
    }

    /// Dải trên đầu trang: Claude đang làm gì, hoặc câu hỏi có cho dùng trang này không.
    fn strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let d = self.driven.as_ref()?;
        let line = div().flex_none().flex().items_center().gap(px(8.)).px(px(12.)).py(px(5.)).border_b_1().border_color(c(LINE)).text_size(px(12.)).child(icon(I::Bot, 14., ACC));
        Some(if let Some((site, _)) = &d.asking {
            line.py(px(10.)).child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).child(div().font_weight(FontWeight::SEMIBOLD).child(tr!("Cho Claude dùng {site}?")))
                    .child(div().text_color(c(MUT)).child(t("Claude sẽ đọc được trang, bấm và gõ thay bạn, kể cả ở tài khoản bạn đã đăng nhập trong app này."))))
                .child(button("web-no", t("Không"), false).on_click(cx.listener(|this, _, w, cx| this.answer(false, false, w, cx))))
                .child(button("web-once", t("Lần này"), false).on_click(cx.listener(|this, _, w, cx| this.answer(true, false, w, cx))))
                .child(button("web-always", t("Luôn cho phép"), true).on_click(cx.listener(|this, _, w, cx| this.answer(true, true, w, cx)))).into_any_element()
        } else {
            let doing = match d.step.as_ref().map(|(v, w)| (v.as_str(), w)) {
                Some(("click", w)) => tr!("Bấm “{w}”"), Some(("type", w)) => tr!("Gõ vào “{w}”"), Some(("select", w)) => tr!("Chọn trong “{w}”"), Some(("press", w)) => tr!("Nhấn {w}"),
                Some(("hover", w)) => tr!("Trỏ vào “{w}”"), Some(("scroll", _)) => t("Cuộn trang").into(), Some(("wait", w)) if !w.is_empty() => tr!("Đợi “{w}”"), Some(("wait", _)) => t("Đang đợi").into(),
                Some(("shot", _)) => t("Chụp màn hình").into(), _ => String::new(),
            };
            line.child(div().flex_none().child(t("Claude đang dùng tab này"))).child(div().flex_1().min_w_0().truncate().text_color(c(MUT)).child(doing))
                .child(button("web-stop", t("Dừng"), false).on_click(cx.listener(|this, _, window, cx| {
                    let (esu, me) = (this.esu.clone(), cx.entity());
                    window.defer(cx, move |_, cx| { let _ = esu.update(cx, |e, cx| e.take_back(&me, cx)); });
                }))).into_any_element()
        })
    }
}

impl Esu {
    /// Yêu cầu của MCP server về trình duyệt trong app.
    pub fn on_web(&mut self, ix: usize, v: &Value, back: Sender<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let p = &self.projects[ix];
        let say = |v: Value| { let _ = back.send(v); };
        if !HERE || p.saved.claude.no_browser { return say(json!({"state": "off", "note": "Người dùng đã tắt trình duyệt trong app cho dự án này"})) }
        if p.web_halt { return say(json!({"state": "stopped"})) }
        let sites = p.saved.claude.sites.clone();
        let mine = |p: &crate::project::Project, cx: &App| p.tabs.iter().enumerate().find_map(|(i, t)| if let crate::project::Tab::Web(w) = t && w.read(cx).driven() { Some((i, w.clone())) } else { None });
        if v["do"] == "open" {
            if ix != self.active { self.activate(ix, window, cx) }
            let w = match mine(&self.projects[ix], cx) {
                Some((i, w)) => { self.projects[ix].tab = i; w }
                None => {
                    self.open_web(String::new(), window, cx);
                    let Some(crate::project::Tab::Web(w)) = self.projects[ix].tabs.last() else { return };
                    let w = w.clone();
                    w.update(cx, |w, cx| w.hand(true, cx));
                    w
                }
            };
            cx.notify();
            return say(w.update(cx, |w, cx| w.open_for_claude(v, &sites, window, cx)));
        }
        let Some((_, w)) = mine(p, cx) else { return say(json!({"state": "missing"})) };
        w.update(cx, |w, cx| match v["do"].as_str() {
            Some("state") => { let _ = back.send(w.state(&sites, cx)); }
            Some("step") => { w.step(v, cx); let _ = back.send(json!({})); }
            Some("call" | "shot") => w.call(v, &sites, back, window, cx),
            _ => { let _ = back.send(json!({"error": "Không hiểu yêu cầu"})); }
        });
    }

    fn home_of(&mut self, w: &Entity<Web>) -> Option<&mut crate::project::Project> {
        self.projects.iter_mut().find(|p| p.tabs.iter().any(|t| matches!(t, crate::project::Tab::Web(x) if x == w)))
    }

    /// Người dùng giao một tab cho Claude. Mỗi dự án chỉ một tab.
    fn hand_over(&mut self, w: &Entity<Web>, cx: &mut Context<Self>) {
        let Some(p) = self.home_of(w) else { return };
        p.web_halt = false;
        let (id, off) = (p.id, std::mem::take(&mut p.saved.claude.no_browser));
        let all: Vec<_> = p.tabs.iter().filter_map(|t| if let crate::project::Tab::Web(x) = t { Some(x.clone()) } else { None }).collect();
        for x in all { let on = x == *w; if on || x.read(cx).driven() { x.update(cx, |x, cx| x.hand(on, cx)) } }
        if off { self.refresh_claude(id, cx) }
        self.say(t("Đã giao tab này. Hãy nói với Claude cần làm gì trên trang."), false, cx);
    }

    fn take_back(&mut self, w: &Entity<Web>, cx: &mut Context<Self>) {
        // Claude chỉ được dùng lại sau khi người dùng nhắn tiếp.
        if let Some(p) = self.home_of(w) { p.web_halt = true }
        w.update(cx, |w, cx| w.hand(false, cx));
        cx.notify();
    }

    fn always_allow(&mut self, w: &Entity<Web>, site: String, cx: &mut Context<Self>) {
        if let Some(p) = self.home_of(w) && !p.saved.claude.sites.contains(&site) { p.saved.claude.sites.push(site) }
        self.persist(cx);
    }
}

/// Bộ màu đang dùng là nền tối.
#[cfg(any(target_os = "macos", windows))]
fn luma_dark() -> bool {
    c(BG).l < 0.5
}

impl Render for Web {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(any(target_os = "macos", windows))]
        if self.page.is_none() && self.note.is_none() && self.shown && !self.url.is_empty() { self.build(window, cx) }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = window;
        let note = self.note.clone().map(|(text, url)| {
            div().flex_none().flex().items_center().gap(px(10.)).px(px(14.)).py(px(6.)).border_b_1().border_color(c(LINE)).text_size(px(12.)).text_color(c(MUT))
                .child(div().flex_1().min_w_0().child(text))
                .when(!url.is_empty(), |d| d.child(button("web-note", t("Mở bằng trình duyệt"), false).on_click(move |_, _, cx| if allowed(&url) { cx.open_url(&url) })))
        });
        let body = div().flex_1().min_h_0();
        #[cfg(any(target_os = "macos", windows))]
        let body = body.flex().justify_center().child(div().h_full().w_full().when_some(self.width, |d, w| d.max_w(px(w)).border_x_1().border_color(c(LINE))).children(self.page.clone()));
        let note = self.strip(cx).into_iter().chain(note.map(IntoElement::into_any_element)).collect::<Vec<_>>();
        div().id("web").size_full().flex().flex_col().key_context("Web").track_focus(&self.focus).child(self.bar(cx)).children(note).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{address, allowed, host};

    #[test]
    fn reads_typed_addresses() {
        let a = |s: &str| address(s).unwrap_or_default();
        assert_eq!([a("localhost:3000/x"), a(" 127.0.0.1 "), a("[::1]:80"), a("api.localhost")], ["http://localhost:3000/x", "http://127.0.0.1", "http://[::1]:80", "http://api.localhost"]);
        assert_eq!([a("example.com/a?b"), a("may:8080"), a("HTTP://a.b"), a("https://a")], ["https://example.com/a?b", "https://may:8080", "HTTP://a.b", "https://a"]);
        for s in ["", "xin chào", "abc", "file:///etc/passwd", "javascript:alert(1)", "javascript://a.b", ".com", "a:b:c"] { assert_eq!(a(s), "", "{s}") }
        assert_eq!([host("https://u@a.b:1/c"), host("https://a.b?x")], ["a.b:1", "a.b"]);
    }

    #[test]
    fn pages_stay_on_the_web() {
        assert!(["https://a.b", "HTTP://a.b", "about:blank", "blob:https://a.b/1"].iter().all(|u| allowed(u)));
        assert!(["file:///etc/passwd", "javascript:1", "vscode://x", "data:text/html,x", "about:config", ""].iter().all(|u| !allowed(u)));
    }
}
