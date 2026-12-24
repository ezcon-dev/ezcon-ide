//! Thông báo bản mới, tải về rồi tự khởi động lại.
use crate::app::*;
use crate::i18n::{message, t, tr};
use crate::ui::*;
use crate::view::Cx;
use esu_core::governor::State;
use esu_ext::update::{self, New, Ready, Way};
use gpui_kit::assets::IconName as I;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::Duration;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Default)]
pub enum Step {
    #[default]
    Idle,
    Asking,
    Found,
    /// Phần trăm đã tải.
    Fetching(Arc<AtomicU32>),
    /// Đã tải xong nhưng còn việc đang chạy, chờ người dùng bấm.
    Waiting(Ready),
    /// Đang thay bản cũ.
    Applying,
}

#[derive(Default)]
pub struct Updater {
    pub step: Step,
    pub new: Option<New>,
    /// Đã bấm "Để sau": chỉ còn nút nhỏ ở thanh trạng thái, tới khi có bản mới hơn nữa.
    pub hidden: bool,
    pub error: Option<String>,
    /// Không tự hỏi bản mới. Lưu cùng cài đặt.
    pub off: bool,
}

/// Bản tự biên dịch không tự hỏi: số phiên bản của nó không nói lên điều gì.
pub fn automatic() -> bool {
    option_env!("ESU_BUILD").is_some_and(|b| !b.is_empty())
}

impl Esu {
    /// `quiet`: hỏi định kỳ, không có gì mới hay mất mạng thì im lặng.
    pub fn check_update(&mut self, quiet: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.updater.step, Step::Idle | Step::Found) {
            if !quiet { self.updater.hidden = false; cx.notify() }
            return;
        }
        self.updater.step = Step::Asking;
        cx.notify();
        self.job(window, cx, || update::check(VERSION), move |this, r, _, cx| {
            let u = &mut this.updater;
            match r {
                Ok(Some(n)) => {
                    // Đã bấm "Để sau" cho đúng bản này thì không hiện lại, trừ khi tự tay hỏi.
                    if !quiet || u.new.as_ref().is_none_or(|o| o.version != n.version) { (u.hidden, u.error) = (false, None) }
                    (u.new, u.step) = (Some(n), Step::Found);
                }
                Ok(None) => {
                    (u.new, u.step) = (None, Step::Idle);
                    if !quiet { this.say(tr!("Esu IDE {VERSION} là bản mới nhất"), false, cx) }
                }
                Err(e) => {
                    u.step = if u.new.is_some() { Step::Found } else { Step::Idle };
                    if !quiet { this.say(format!("{e:#}"), true, cx) }
                }
            }
            cx.notify();
        });
    }

    pub fn start_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(n) = self.updater.new.clone().filter(|_| matches!(self.updater.step, Step::Found)) else { return };
        if n.way == Way::Page { return cx.open_url(&update::page(&n.version)) }
        let done = Arc::new(AtomicU32::new(0));
        (self.updater.step, self.updater.error, self.updater.hidden) = (Step::Fetching(done.clone()), None, false);
        let cache = self.store.dir().join("update");
        self.job(window, cx, move || update::fetch(&n, &cache, &done), |this, r, window, cx| match r {
            Ok(r) if this.running_work(cx).is_empty() => this.restart_into(r, window, cx),
            Ok(r) => { this.updater.step = Step::Waiting(r); this.updater.hidden = false; cx.notify() }
            Err(e) => this.update_failed(e, cx),
        });
        // Vẽ lại phần trăm trong lúc tải.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            if !this.update(cx, |this, cx| { cx.notify(); matches!(this.updater.step, Step::Fetching(_)) }).unwrap_or(false) { return }
        }).detach();
        cx.notify();
    }

    fn update_failed(&mut self, e: anyhow::Error, cx: &mut Context<Self>) {
        (self.updater.step, self.updater.error, self.updater.hidden) = (Step::Found, Some(message(&format!("{e:#}"))), false);
        cx.notify();
    }

    /// Những việc sẽ dừng nếu khởi động lại: tên dự án.
    fn running_work(&self, cx: &App) -> Vec<String> {
        self.projects.iter().filter(|p| p.state != State::Asleep && p.busy(cx)).map(|p| p.name.clone()).collect()
    }

    fn restart_into(&mut self, r: Ready, window: &mut Window, cx: &mut Context<Self>) {
        // Chữ chưa lưu nằm trong bản nháp; không ghi được thì không được thoát.
        if !self.persist(cx) {
            self.updater.step = Step::Waiting(r);
            self.updater.error = Some(t("Chưa khởi động lại được: không ghi được bản nháp ra đĩa").into());
            return cx.notify();
        }
        self.updater.step = Step::Applying;
        cx.notify();
        self.job(window, cx, move || update::apply(r), |this, r, _, cx| match r {
            Ok(()) => cx.quit(),
            Err(e) => this.update_failed(e, cx),
        });
    }

    /// Thẻ ở góc phải dưới, không chặn việc đang làm.
    pub fn update_card(&self, cx: &mut Cx) -> Option<AnyElement> {
        let u = &self.updater;
        let n = u.new.as_ref().filter(|_| !u.hidden)?;
        let v = &n.version;
        let work = self.running_work(cx);
        let (title, text) = match &u.step {
            Step::Idle => return None,
            Step::Fetching(d) => (tr!("Đang tải Esu IDE {v}"), tr!("{}%. Bạn cứ làm việc tiếp, tải xong app sẽ tự khởi động lại.", d.load(Relaxed))),
            Step::Waiting(_) if work.is_empty() => (tr!("Đã tải xong Esu IDE {v}"), t("Các tab và chữ chưa lưu sẽ được mở lại.").into()),
            Step::Waiting(_) => (tr!("Đã tải xong Esu IDE {v}"), tr!("Đang có việc chạy trong {}. Khởi động lại thì việc đó dừng.", work.join(", "))),
            Step::Applying => (tr!("Đang cài Esu IDE {v}"), t("App sẽ tự đóng rồi mở lại.").into()),
            Step::Found | Step::Asking if n.way == Way::Page => (tr!("Đã có Esu IDE {v}"), tr!("Bạn đang dùng {VERSION}. Bản cài này không tự cập nhật được, hãy tải về và cài lại.")),
            Step::Found | Step::Asking => (tr!("Đã có Esu IDE {v}"), tr!("Bạn đang dùng {VERSION}. Các tab và chữ chưa lưu sẽ được mở lại sau khi cập nhật.")),
        };
        let page = update::page(v);
        let later = |cx: &mut Cx| button("up-later", t("Để sau"), false).on_click(cx.listener(|this, _, _, cx| { this.updater.hidden = true; cx.notify() }));
        let buttons = div().flex().justify_end().gap(px(8.));
        let buttons = match &u.step {
            Step::Found | Step::Asking => {
                let auto = n.way != Way::Page;
                Some(buttons.child(later(cx))
                    .when(auto, |d| d.child(button("up-notes", t("Có gì mới"), false).on_click(move |_, _, cx| cx.open_url(&page))))
                    .child(button("up-go", if auto { t("Cập nhật và khởi động lại") } else { t("Mở trang tải về") }, true).on_click(cx.listener(|this, _, w, cx| this.start_update(w, cx)))))
            }
            Step::Waiting(_) => Some(buttons.child(later(cx)).child(button("up-now", t("Khởi động lại ngay"), true).on_click(cx.listener(|this, _, w, cx| {
                if let Step::Waiting(r) = std::mem::take(&mut this.updater.step) { this.restart_into(r, w, cx) }
            })))),
            _ => None,
        };
        Some(div().id("update-card").role(Role::Alert).aria_label(title.clone()).absolute().right(px(14.)).bottom(px(42.)).w(px(400.)).p(px(14.)).flex().flex_col().gap(px(10.))
            .rounded(px(8.)).bg(c(SIDE)).border_1().border_color(c(0x474d55)).shadow_lg().occlude()
            .child(div().flex().gap(px(10.)).child(icon(I::CircleArrowUp, 18., ACC)).child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title)).child(div().text_size(px(12.)).line_height(px(18.)).text_color(c(MUT)).child(text))
                .children(u.error.clone().map(|e| div().text_size(px(12.)).line_height(px(18.)).text_color(c(RED)).child(e)))))
            .when_some(match &u.step { Step::Fetching(d) => Some(d.load(Relaxed)), _ => None }, |d, n| d.child(div().h(px(4.)).w_full().rounded_full().bg(c(SELECT)).child(div().h_full().w(relative(n as f32 / 100.)).rounded_full().bg(c(ACC)))))
            .children(buttons).into_any_element())
    }

    /// Nút nhỏ ở thanh trạng thái khi thẻ đã được cất đi.
    pub fn update_pill(&self, cx: &mut Cx) -> Option<AnyElement> {
        let n = self.updater.new.as_ref().filter(|_| self.updater.hidden)?;
        let label = tr!("Có bản {}", n.version);
        Some(div().id("st-update").role(Role::Button).aria_label(label.clone()).h_full().px(px(8.)).flex().flex_none().items_center().gap(px(5.)).cursor_pointer().text_color(c(ACC)).hover(|s| s.bg(c(SELECT)))
            .on_click(cx.listener(|this, _, _, cx| { this.updater.hidden = false; cx.notify() })).child(icon(I::CircleArrowUp, 12., ACC)).child(label).into_any_element())
    }
}
