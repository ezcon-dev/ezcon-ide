//! Trang web trong một tab, dùng trình duyệt có sẵn của hệ điều hành.
//! Trang là một khung riêng của hệ điều hành nằm đè lên GPUI, nên phải ẩn đi mỗi khi có menu hay bảng chọn.
use crate::app::Esu;
use crate::i18n::{t, tr};
use crate::project::Tab;
use crate::ui::*;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use esu_core::browser;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// Linux chưa nhúng được trang web, link mở ở trình duyệt ngoài.
pub const HERE: bool = cfg!(any(target_os = "macos", windows));

/// Số tab một phiên Claude được có cùng lúc. Mỗi trang tốn hàng chục tới hàng trăm MB.
const MOST: usize = 6;
/// Tab Claude dùng xong bao lâu thì cho trang nghỉ, nếu người dùng không nhìn.
#[cfg(any(target_os = "macos", windows))]
const REST: Duration = Duration::from_secs(60);

/// Mã kho cookie và đăng nhập của một dự án. Theo thư mục, nên đóng dự án rồi mở lại vẫn còn đăng nhập.
pub fn jar(root: &Path) -> [u8; 16] {
    let sha = esu_ext::sign::sha256(root.to_string_lossy().as_bytes());
    let mut b: [u8; 16] = std::array::from_fn(|i| u8::from_str_radix(&sha[i * 2..i * 2 + 2], 16).unwrap_or(0));
    // Dạng UUID phiên bản 8, để macOS nhận.
    (b[6], b[8]) = (b[6] & 0x0f | 0x80, b[8] & 0x3f | 0x80);
    b
}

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

/// Phần trình duyệt của một phiên Claude, chung cho mọi tab của nó.
#[derive(Default)]
pub struct Seat {
    /// Trang ngoài máy này được dùng cho tới khi phiên hết tab.
    once: HashSet<String>,
    /// Trang người dùng đã từ chối. Hỏi lại được khi họ nhắn tiếp.
    no: HashSet<String>,
    /// Người dùng đã bấm Dừng; hết khi họ nhắn tiếp.
    halt: bool,
    /// Tab dùng gần nhất, và số của tab mới nhất.
    cur: u64,
    last: u64,
}

impl Seat {
    /// Người dùng vừa nhắn cho phiên này.
    pub fn spoken(&mut self) {
        self.halt = false;
        self.no.clear();
    }
}

/// Tab đang giao cho Claude.
struct Driven {
    seat: Rc<RefCell<Seat>>,
    /// Phiên Claude đang giữ tab, và số của tab trong phiên đó.
    who: String,
    n: u64,
    /// Claude tự mở, không phải người dùng giao.
    made: bool,
    /// Đang hỏi người dùng về trang này, và địa chỉ sẽ mở nếu họ đồng ý.
    asking: Option<(String, Option<String>)>,
    /// Đã báo cho người dùng là có câu hỏi.
    told: bool,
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
    /// Kho cookie của dự án.
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
    jar: [u8; 16],
    shown: bool,
    /// Lần cuối Claude dùng trang.
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
    used: Option<Instant>,
    /// Đang chạy ở ngoài rìa cửa sổ: trang bị ẩn thì trình duyệt cho nó ngủ, Claude sẽ thấy trang đứng im.
    #[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
    away: bool,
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
    pub fn new(esu: WeakEntity<Esu>, url: String, data: PathBuf, jar: [u8; 16], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let address = cx.new(|cx| InputState::new(window, cx).placeholder(t("Địa chỉ web, vd. localhost:3000")).default_value(url.clone()));
        let keep = vec![cx.subscribe_in(&address, window, |this, _, e: &InputEvent, window, cx| if let InputEvent::PressEnter { .. } = e { this.submit(window, cx) })];
        let (tx, rx) = async_channel::unbounded();
        cx.spawn_in(window, async move |this, cx| {
            while let Ok(e) = rx.recv().await {
                if this.update_in(cx, |this, window, cx| this.on(e, window, cx)).is_err() { return }
            }
        }).detach();
        Self {
            esu, url, title: String::new(), address, data, jar, shown: false, used: None, away: false, loading: false, came: false, driven: None, width: None, note: None, turn: 0, focus: cx.focus_handle(), events: tx, _keep: keep,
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
            Event::Open(url) if allowed(&url) && self.driven.is_some() => {
                let (esu, me) = (self.esu.clone(), cx.entity());
                window.defer(cx, move |window, cx| { let _ = esu.update(cx, |e, cx| e.popup(&me, url, window, cx)); });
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
        if let Some(p) = &self.page {
            if p.read(cx).visible() != on { let _ = p.read(cx).set_visible(on); }
            if on { self.away = false } else { self.park(cx) }
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        let _ = cx;
    }

    /// Tab Claude đang dùng mà người dùng không nhìn: trang vẫn chạy, nằm ngoài rìa cửa sổ. Dùng xong thì ẩn hẳn.
    #[cfg(any(target_os = "macos", windows))]
    fn park(&mut self, cx: &mut Context<Self>) {
        let away = self.driven.is_some() && self.used.is_some_and(|t| t.elapsed() < REST);
        let Some(p) = &self.page else { return };
        let raw = p.read(cx).raw();
        stay_awake(raw, away);
        if self.shown || away == self.away { return }
        if away && let Ok(mut b) = raw.bounds() {
            b.position = wry::dpi::LogicalPosition::new(-20_000., 0.).into();
            let _ = raw.set_bounds(b);
        }
        let _ = raw.set_visible(away);
        self.away = away;
    }

    /// Claude vừa dùng trang.
    fn touch(&mut self, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "macos", windows))]
        {
            let running = self.used.replace(Instant::now()).is_some_and(|t| t.elapsed() < REST);
            self.park(cx);
            if running { return }
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let Ok(true) = this.update(cx, |this, cx| {
                    let on = this.used.is_some_and(|t| t.elapsed() < REST);
                    if !on { this.used = None; this.park(cx) }
                    on
                }) else { return };
            }).detach();
        }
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
        // Mỗi dự án một kho cookie. macOS dưới 14 không có tính năng này nên dùng chung.
        #[cfg(target_os = "macos")]
        let builder = wry::WebViewBuilderExtDarwin::with_data_store_identifier(builder, self.jar);
        #[cfg(windows)]
        let builder = wry::WebViewBuilderExtWindows::with_profile_name(builder, format!("p{}", self.jar.iter().map(|b| format!("{b:02x}")).collect::<String>()));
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

    /// Claude tự mở tab này và vẫn đang giữ nó.
    pub fn made(&self) -> bool {
        self.driven.as_ref().is_some_and(|d| d.made)
    }

    /// Đang đợi người dùng trả lời có cho dùng một trang không.
    pub fn asking(&self) -> bool {
        self.driven.as_ref().is_some_and(|d| d.asking.is_some())
    }

    fn give(&mut self, d: Option<Driven>, cx: &mut Context<Self>) {
        let on = d.is_some();
        self.driven = d;
        if on && self.came { self.listen(cx) }
        #[cfg(any(target_os = "macos", windows))]
        self.park(cx);
        self.changed(cx);
    }

    /// Câu hỏi có thể vừa được trả lời ở tab khác của cùng phiên.
    fn settle(&mut self, sites: &[String], window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &mut self.driven else { return };
        let Some((site, _)) = &d.asking else { return };
        let (yes, no) = { let s = d.seat.borrow(); (s.once.contains(site) || sites.contains(site), s.no.contains(site)) };
        if !yes && !no { return }
        let Some((site, then)) = d.asking.take() else { return };
        if !yes { d.refused = Some(site) } else if let Some(url) = then { self.go(url, window, cx); self.prepare(window, cx); self.touch(cx) }
        cx.notify();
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
        let (yes, no) = { let s = d.seat.borrow(); (s.once.contains(&site) || sites.contains(&site), s.no.contains(&site)) };
        if yes { return None }
        if no { return Some(json!({"state": "denied", "site": site})) }
        if d.asking.as_ref().is_none_or(|a| a.0 != site) { (d.asking, d.told) = (Some((site.clone(), then)), false); cx.notify() }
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
            self.touch(cx);
        } else {
            match v["go"].as_str() {
                Some("reload") => { let url = self.at(cx); self.go(url, window, cx) }
                #[cfg(any(target_os = "macos", windows))]
                Some(way @ ("back" | "forward")) => if let Some(p) = &self.page { let _ = p.read(cx).raw().evaluate_script(if way == "back" { "history.back()" } else { "history.forward()" }); },
                _ if self.url.is_empty() => return json!({"error": "Thiếu url"}),
                _ => {}
            }
            self.prepare(window, cx);
            self.touch(cx);
        }
        self.state(sites, window, cx)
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

    pub fn state(&mut self, sites: &[String], window: &mut Window, cx: &mut Context<Self>) -> Value {
        self.settle(sites, window, cx);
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
        let now = self.state(sites, window, cx);
        let shown = now["state"] == "loading" && now["shown"] == true;
        if now["state"] != "ready" && !shown { let _ = back.send(now); return }
        let url = self.at(cx);
        if shown && let Some(v) = self.gate(&url, sites, None, cx) { let _ = back.send(v); return }
        self.touch(cx);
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
        if !yes { d.seat.borrow_mut().no.insert(site.clone()); d.refused = Some(site); return cx.notify() }
        d.seat.borrow_mut().once.insert(site.clone());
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

impl crate::project::Project {
    /// Tab web đang đợi người dùng cho phép.
    pub fn web_asks(&self, cx: &App) -> Option<usize> {
        self.tabs.iter().position(|t| matches!(t, Tab::Web(w) if w.read(cx).asking()))
    }

    /// Các tab của một phiên Claude: vị trí, số và trang. Theo thứ tự mở.
    fn webs_of(&self, who: &str, cx: &App) -> Vec<(usize, u64, Entity<Web>)> {
        let mut all: Vec<_> = self.tabs.iter().enumerate().filter_map(|(i, t)| {
            let Tab::Web(w) = t else { return None };
            w.read(cx).driven.as_ref().filter(|d| d.who == who).map(|d| (i, d.n, w.clone()))
        }).collect();
        all.sort_by_key(|x| x.1);
        all
    }
}

/// Đầu tên của những phiên Claude nằm trong khung chat của cửa sổ này.
fn ours() -> String {
    format!("c{}-", std::process::id())
}

impl Esu {
    /// Tên phiên Claude đang hiện, để trình duyệt biết tab nào của ai.
    pub fn who(&mut self) -> String {
        let id = self.id();
        let Some(p) = self.cur_mut() else { return String::new() };
        if p.chat.who.is_empty() { p.chat.who = format!("{}{id}", ours()) }
        p.chat.who.clone()
    }

    /// Người dùng vừa nhắn cho phiên đang hiện. Phiên chạy ngoài IDE không biết lúc nào được nhắn, nên tính luôn.
    pub fn spoke(&mut self) {
        if let Some(p) = self.cur_mut() {
            for (_, s) in p.web.iter().filter(|(k, _)| **k == p.chat.who || !k.starts_with(&ours())) { s.borrow_mut().spoken() }
        }
    }

    fn seat(&mut self, ix: usize, w: &Entity<Web>, who: &str, made: bool, cx: &mut Context<Self>) -> Rc<RefCell<Seat>> {
        let seat = self.projects[ix].web.entry(who.into()).or_default().clone();
        let n = { let mut s = seat.borrow_mut(); s.last += 1; s.last };
        let d = Driven { seat: seat.clone(), who: who.into(), n, made, asking: None, told: false, refused: None, step: None, early: false };
        w.update(cx, |w, cx| w.give(Some(d), cx));
        seat
    }

    /// Yêu cầu của MCP server về trình duyệt trong app.
    pub fn on_web(&mut self, ix: usize, v: &Value, back: Sender<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let p = &mut self.projects[ix];
        let say = |v: Value| { let _ = back.send(v); };
        if !HERE || p.saved.claude.no_browser { return say(json!({"state": "off", "note": "Người dùng đã tắt trình duyệt trong app cho dự án này"})) }
        if p.state == esu_core::governor::State::Asleep { return say(json!({"state": "off", "note": "Dự án này đang ngủ trong Esu IDE. Nhờ người dùng bấm mở nó rồi thử lại."})) }
        let who = v["who"].as_str().unwrap_or("").to_string();
        let seat = p.web.entry(who.clone()).or_default().clone();
        if seat.borrow().halt { return say(json!({"state": "stopped"})) }
        let sites = p.saved.claude.sites.clone();
        let mine = p.webs_of(&who, cx);
        let (want, cur) = (v["tab"].as_u64().filter(|n| *n > 0), seat.borrow().cur);
        let find = |n: u64| mine.iter().find(|m| m.1 == n).cloned();
        let now = match want { Some(n) => find(n), None => find(cur).or_else(|| mine.last().cloned()) };
        let op = v["do"].as_str().unwrap_or("");
        if op == "tabs" {
            if let Some((i, _, w)) = &now && v["close"] == true {
                // Tab người dùng giao thì trả lại, không đóng.
                if w.read(cx).made() { self.take_tab(ix, *i, cx) } else { w.update(cx, |w, cx| w.give(None, cx)) }
                cx.notify();
            } else if v["close"] == true { return say(json!({"error": "Không có tab này"})) }
            return say(json!({"tabs": self.roll(ix, &who, &sites, cx)}));
        }
        let new = op == "open" && (v["new"] == true || now.is_none() && want.is_none());
        let (n, w) = if new {
            if v["url"].as_str().is_none_or(|u| u.trim().is_empty()) { return say(json!({"error": "Thiếu url"})) }
            if mine.len() >= MOST { return say(json!({"error": format!("Đã có {MOST} tab. Đóng bớt bằng browser_tabs, hoặc mở ngay trong một tab đang có.")})) }
            if mine.is_empty() { seat.borrow_mut().once.clear() }
            let w = self.new_web(ix, String::new(), window, cx);
            self.seat(ix, &w, &who, true, cx);
            // Tab đầu tiên hiện ra khi người dùng đang xem đúng phiên này; còn lại mở ở nền.
            let p = &mut self.projects[ix];
            if mine.is_empty() && ix == self.active && p.chat.who == who { p.tab = p.tabs.len() - 1 }
            let n = seat.borrow().last;
            (n, w)
        } else {
            let Some((_, n, w)) = now else { return say(json!({"state": "missing"})) };
            (n, w)
        };
        seat.borrow_mut().cur = n;
        match op {
            "open" | "state" => {
                let mut r = w.update(cx, |w, cx| if op == "open" { w.open_for_claude(v, &sites, window, cx) } else { w.state(&sites, window, cx) });
                if new && (!r["error"].is_null() || r["state"] == "denied") && let Some(i) = self.projects[ix].webs_of(&who, cx).iter().find(|m| m.1 == n).map(|m| m.0) { self.take_tab(ix, i, cx) }
                (r["tab"], r["tabs"]) = (json!(n), self.roll(ix, &who, &sites, cx));
                say(r);
            }
            "step" => { w.update(cx, |w, cx| w.step(v, cx)); say(json!({})) }
            "call" | "shot" => w.update(cx, |w, cx| w.call(v, &sites, back.clone(), window, cx)),
            _ => say(json!({"error": "Không hiểu yêu cầu"})),
        }
        self.call_user(ix, &w, cx);
        cx.notify();
    }

    /// Danh sách tab của một phiên, cho Claude đọc. Trang chưa được phép thì chỉ nói tên trang.
    fn roll(&self, ix: usize, who: &str, sites: &[String], cx: &App) -> Value {
        json!(self.projects[ix].webs_of(who, cx).iter().map(|(_, n, w)| {
            let w = w.read(cx);
            let closed = browser::site(&w.url).filter(|s| !sites.contains(s) && !w.driven.as_ref().is_some_and(|d| d.seat.borrow().once.contains(s)));
            match closed { Some(s) => json!({"n": n, "title": "", "url": s}), None => json!({"n": n, "title": w.title.chars().take(60).collect::<String>(), "url": w.url.chars().take(200).collect::<String>()}) }
        }).collect::<Vec<_>>())
    }

    /// Có câu hỏi mới thì đưa tab ra trước nếu người dùng đang xem đúng phiên đó, còn không thì chỉ báo.
    fn call_user(&mut self, ix: usize, w: &Entity<Web>, cx: &mut Context<Self>) {
        let Some(site) = w.update(cx, |w, _| w.driven.as_mut().filter(|d| !d.told).and_then(|d| { let s = d.asking.as_ref()?.0.clone(); d.told = true; Some(s) })) else { return };
        let p = &mut self.projects[ix];
        let here = ix == self.active && w.read(cx).driven.as_ref().is_some_and(|d| d.who == p.chat.who);
        if here && let Some(i) = p.tabs.iter().position(|t| matches!(t, Tab::Web(x) if x == w)) { p.tab = i; return }
        let name = p.name.clone();
        self.say(tr!("Claude ở {name} muốn dùng {site}. Bấm vào dự án đó để trả lời."), false, cx);
    }

    /// Trang Claude đang dùng muốn mở cửa sổ mới: thành một tab nữa của phiên đó.
    fn popup(&mut self, w: &Entity<Web>, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.home_of(w) else { return };
        let Some(who) = w.read(cx).driven.as_ref().map(|d| d.who.clone()) else { return };
        if self.projects[ix].webs_of(&who, cx).len() >= MOST { return w.update(cx, |w, cx| w.go(url, window, cx)) }
        let new = self.new_web(ix, String::new(), window, cx);
        self.seat(ix, &new, &who, true, cx);
        new.update(cx, |n, cx| { n.go(url, window, cx); n.prepare(window, cx); n.touch(cx) });
        let p = &mut self.projects[ix];
        if matches!(p.tabs.get(p.tab), Some(Tab::Web(x)) if x == w) { p.tab = p.tabs.len() - 1 }
        cx.notify();
    }

    /// Phiên Claude đã đóng thì trả tab: tab Claude tự mở mà không ai đang xem thì đóng luôn.
    pub fn free_webs(&mut self, ix: usize, cx: &mut Context<Self>) {
        let p = &mut self.projects[ix];
        let live: HashSet<String> = p.chats().map(|c| c.who.clone()).collect();
        let gone = |k: &str| k.starts_with(&ours()) && !live.contains(k);
        p.web.retain(|k, _| !gone(k));
        for i in (0..p.tabs.len()).rev() {
            let p = &self.projects[ix];
            let Tab::Web(w) = &p.tabs[i] else { continue };
            let Some((who, made)) = w.read(cx).driven.as_ref().map(|d| (d.who.clone(), d.made)) else { continue };
            if !gone(&who) { continue }
            if made && i != p.main_ix() { self.take_tab(ix, i, cx) } else { w.clone().update(cx, |w, cx| w.give(None, cx)) }
        }
    }

    fn home_of(&self, w: &Entity<Web>) -> Option<usize> {
        self.projects.iter().position(|p| p.tabs.iter().any(|t| matches!(t, Tab::Web(x) if x == w)))
    }

    /// Người dùng giao một tab cho phiên Claude đang hiện. Giao nghĩa là đồng ý cho dùng trang đang mở.
    fn hand_over(&mut self, w: &Entity<Web>, cx: &mut Context<Self>) {
        let Some(ix) = self.home_of(w).filter(|ix| *ix == self.active) else { return };
        let who = self.who();
        let site = browser::site(&w.read(cx).url);
        let seat = self.seat(ix, w, &who, false, cx);
        {
            let mut s = seat.borrow_mut();
            s.spoken();
            s.cur = s.last;
            s.once.extend(site);
        }
        let p = &mut self.projects[ix];
        let (id, off) = (p.id, std::mem::take(&mut p.saved.claude.no_browser));
        if off { self.refresh_claude(id, cx) }
        self.say(t("Đã giao tab này. Hãy nói với Claude cần làm gì trên trang."), false, cx);
    }

    /// Người dùng bấm Dừng: phiên đó mất mọi tab, và chỉ được dùng lại trình duyệt sau khi họ nhắn tiếp.
    fn take_back(&mut self, w: &Entity<Web>, cx: &mut Context<Self>) {
        let Some(ix) = self.home_of(w) else { return };
        let Some((who, seat)) = w.read(cx).driven.as_ref().map(|d| (d.who.clone(), d.seat.clone())) else { return };
        seat.borrow_mut().halt = true;
        for (_, _, w) in self.projects[ix].webs_of(&who, cx) { w.update(cx, |w, cx| w.give(None, cx)) }
        cx.notify();
    }

    fn always_allow(&mut self, w: &Entity<Web>, site: String, cx: &mut Context<Self>) {
        if let Some(p) = self.home_of(w).map(|ix| &mut self.projects[ix]) && !p.saved.claude.sites.contains(&site) { p.saved.claude.sites.push(site) }
        self.persist(cx);
    }
}

/// Cửa sổ IDE bị app khác che thì WebKit cho trang ngủ: hoạt ảnh đứng im, đồng hồ chạy mỗi giây một nhịp.
/// Claude đang thử trang thì phải thấy nó chạy thật. Windows không ngủ theo cửa sổ che.
#[cfg(target_os = "macos")]
fn stay_awake(raw: &wry::WebView, on: bool) {
    use objc2::{msg_send, runtime::NSObjectProtocol, sel};
    use wry::WebViewExtMacOS;
    let v = raw.webview();
    // WebKit không công bố lời gọi này, nên chỉ dùng khi máy còn có.
    if v.respondsToSelector(sel!(_setWindowOcclusionDetectionEnabled:)) {
        // SAFETY: đã kiểm là có; nhận một BOOL và không trả về gì.
        let _: () = unsafe { msg_send![&*v, _setWindowOcclusionDetectionEnabled: !on] };
    }
}

#[cfg(windows)]
fn stay_awake(_: &wry::WebView, _: bool) {}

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
    use super::{Seat, address, allowed, host, jar};
    use std::path::Path;

    #[test]
    fn each_project_keeps_its_own_logins() {
        let a = jar(Path::new("/du-an/a"));
        // Mã này là nơi đăng nhập đang nằm: đổi cách tính là mọi người bị đăng xuất.
        assert_eq!(a, jar(Path::new("/du-an/a")));
        assert_ne!(a, jar(Path::new("/du-an/b")));
        assert_eq!((a[6] >> 4, a[8] >> 6), (8, 2));
    }

    #[test]
    fn a_new_message_lifts_stop_and_refusals_only() {
        let mut s = Seat { halt: true, cur: 2, last: 3, ..Seat::default() };
        s.no.insert("a.com".into());
        s.once.insert("b.com".into());
        s.spoken();
        assert!(!s.halt && s.no.is_empty() && s.once.contains("b.com") && (s.cur, s.last) == (2, 3));
    }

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
