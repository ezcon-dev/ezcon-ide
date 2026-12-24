//! Trang web trong một tab, dùng trình duyệt có sẵn của hệ điều hành.
//! Trang là một khung riêng của hệ điều hành nằm đè lên GPUI, nên phải ẩn đi mỗi khi có menu hay bảng chọn.
use crate::app::Esu;
use crate::i18n::{t, tr};
use crate::ui::*;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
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
            esu, url, title: String::new(), address, data, shown: false, loading: false, note: None, turn: 0, focus: cx.focus_handle(), events: tx, _keep: keep,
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
        let _ = self.esu.update(cx, |_, cx| cx.notify());
    }

    fn on(&mut self, e: Event, window: &mut Window, cx: &mut Context<Self>) {
        match e {
            Event::Started(url) | Event::Finished(url) if !allowed(&url) || url.starts_with("about:") => {}
            Event::Started(url) => {
                // Trang đã trả lời: đồng hồ chờ không còn ý nghĩa.
                self.turn += 1;
                (self.url, self.loading, self.note) = (url, true, None);
                self.type_in(window, cx);
                self.changed(cx);
            }
            Event::Finished(url) => { (self.url, self.loading) = (url, false); self.changed(cx) }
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
        bar.child(div().flex_1().min_w_0().child(Input::new(&self.address).appearance(false).h(px(26.)).text_size(px(12.))))
            .when(self.loading, |d| d.child(div().flex_none().text_size(px(12.)).text_color(c(MUT)).child(t("Đang mở trang…"))))
            .when(!out.is_empty(), |d| d.child(icon_button("web-out", I::ExternalLink, t("Mở bằng trình duyệt")).on_click(move |_, _, cx| cx.open_url(&out))))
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
        let body = body.children(self.page.clone());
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
