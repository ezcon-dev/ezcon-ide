//! Trang Cài đặt, trang Extension và trang báo cáo.
use crate::app::*;
use crate::i18n::{message, t, tr};
use crate::ui::*;
use crate::view::faint;
use esu_core::desktop::Link;
use esu_ext::install::{Loaded, Update};
use gpui_kit::assets::IconName as I;
use gpui_kit::component::input::Input;
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;

type Cx<'a> = Context<'a, Esu>;

pub fn title(s: &'static str) -> Div {
    div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(s)
}

pub fn part(s: &'static str) -> Div {
    div().pt(px(22.)).pb(px(6.)).font_weight(FontWeight::SEMIBOLD).child(s)
}

pub fn setting(label: &'static str, hint: impl Into<SharedString>) -> Div {
    div().flex().items_center().gap(px(12.)).py(px(12.)).border_b_1().border_color(c(LINE)).max_w(px(760.))
        .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).child(label).child(div().text_size(px(12.)).text_color(c(MUT)).child(hint.into())))
}

pub fn toggle(id: impl Into<ElementId>, label: impl Into<SharedString>, on: bool) -> Stateful<Div> {
    div().id(id).role(Role::Switch).aria_label(label.into()).w(px(34.)).h(px(18.)).flex_none().rounded_full().p(px(2.)).flex().cursor_pointer().bg(c(if on { GRN } else { 0x474d55 })).when(on, |d| d.justify_end())
        .child(div().size(px(14.)).rounded_full().bg(c(BG)))
}

impl Esu {
    pub fn settings(&mut self, cx: &mut Cx) -> AnyElement {
        let step = |label: &'static str, hint: &'static str, value: String, id: &'static str, f: fn(&mut Esu, bool), cx: &mut Cx| {
            setting(label, hint)
                .child(icon_button((id, 0usize), I::Minus, t("Giảm")).on_click(cx.listener(move |this, _, _, cx| { f(this, false); this.persist(cx); cx.notify() })))
                .child(div().w(px(80.)).flex().justify_center().child(value))
                .child(icon_button((id, 1usize), I::Plus, t("Tăng")).on_click(cx.listener(move |this, _, _, cx| { f(this, true); this.persist(cx); cx.notify() })))
        };
        fn mins(d: &mut Duration, up: bool, step: u64) {
            let s = d.as_secs() / 60;
            *d = Duration::from_secs(60 * if up { s + step } else { s.saturating_sub(step).max(step) }.min(24 * 60));
        }
        let p = self.policy;
        let run = |id: &'static str, text: String, cmd: Cmd, cx: &mut Cx| button(id, text, false).on_click(cx.listener(move |this, _, w, cx| this.run(cmd, w, cx)));
        let language = if self.language.is_empty() { t("Theo ngôn ngữ của máy").to_string() } else { self.languages().into_iter().find(|l| l.0 == self.language).map_or(self.language.clone(), |l| l.1) };
        let theme = if self.theme.is_empty() { THEMES[0].to_string() } else { self.theme.clone() };
        let tools: Vec<_> = self.projects.iter().flat_map(|p| p.missing.values().cloned()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let linked = self.desktop != Link::Off;
        let link_hint = match self.desktop {
            Link::Off => t("Cho Claude Desktop xem những dự án bạn chọn bên dưới. IDE sẽ thêm một mục vào file cấu hình của Claude Desktop và giữ bản sao lưu."),
            Link::On => t("Đã nối. Claude Desktop chỉ đọc được các dự án đang bật chia sẻ."),
            Link::Stale => t("Đang trỏ tới một bản Esu IDE ở chỗ khác. Nối lại để dùng bản này."),
        };
        let age = if self.cve.updated == 0 { t("chưa cập nhật lần nào").to_string() } else { ago(now() - self.cve.updated) };
        div().id("settings-page").size_full().overflow_y_scroll().p(px(20.)).child(title(t("Cài đặt")))
            .child(setting(t("Phiên bản"), t("Gửi kèm dòng này khi báo lỗi.")).child(run("set-about", crate::menus::version(), Cmd::About, cx)))
            .child(setting(t("Tự kiểm tra bản mới"), t("Lúc mở app và mỗi 6 giờ, hỏi trang phát hành trên GitHub. Chỉ cài khi bạn bấm."))
                .child(toggle("up-auto", t("Tự kiểm tra bản mới"), !self.updater.off).on_click(cx.listener(|this, _, _, cx| { this.updater.off = !this.updater.off; this.persist(cx); cx.notify() })))
                .child(run("up-check", if matches!(self.updater.step, crate::update::Step::Asking) { t("Đang kiểm tra…") } else { t("Kiểm tra ngay") }.into(), Cmd::Update, cx)))
            .child(setting(t("Ngôn ngữ"), t("Thêm ngôn ngữ khác bằng extension.")).child(run("set-lang", language, Cmd::Language, cx)))
            .child(setting(t("Bộ màu"), t("Thêm bộ màu khác bằng extension.")).child(run("set-theme", theme, Cmd::Theme, cx)))
            .child(setting(t("Mở tài liệu ở bản đọc"), t("Áp dụng cho Markdown, LaTeX, CSV, sổ Jupyter và các tài liệu có mã nguồn khác."))
                .child(toggle("read-first", t("Mở tài liệu ở bản đọc"), !self.source_first).on_click(cx.listener(|this, _, _, cx| { this.source_first = !this.source_first; this.persist(cx); cx.notify() }))))
            .when(crate::web::HERE, |d| d.child(setting(t("Mở link web trong app"), keys(t("Giữ ⌘ khi bấm để mở bằng trình duyệt ngoài. Đăng nhập trong app tách riêng với trình duyệt của bạn.")))
                .child(toggle("web-here", t("Mở link web trong app"), self.links_inside()).on_click(cx.listener(|this, _, _, cx| { this.links_here = Some(!this.links_inside()); this.persist(cx); cx.notify() })))))
            .child(step(t("Ngân sách RAM"), t("Vượt mức này, IDE tắt bớt tiến trình của dự án lâu không dùng."), bytes(p.budget), "set-ram", |e, up| { let g = e.policy.budget >> 30; e.policy.budget = (if up { g + 1 } else { g.saturating_sub(1).max(1) }.min(64)) << 30 }, cx))
            .child(step(t("Tắt language server sau"), t("Tính từ lúc dự án không còn hiện trên màn hình. Mở lại là chạy tiếp."), tr!("{} phút", p.cool_after.as_secs() / 60), "set-cool", |e, up| mins(&mut e.policy.cool_after, up, 5), cx))
            .child(step(t("Cho dự án ngủ sau"), t("Tab, con trỏ và nội dung chưa lưu được giữ trên đĩa."), tr!("{} phút", p.sleep_after.as_secs() / 60), "set-sleep", |e, up| mins(&mut e.policy.sleep_after, up, 10), cx))
            .child(part(t("Lỗ hổng bảo mật (CVE)")))
            .child(setting(t("Tự cập nhật dữ liệu CVE"), tr!("Lần gần nhất: {age}. Sau mỗi lần cập nhật, IDE quét lại mọi dự án và báo lỗ hổng mới."))
                .child(toggle("cve-auto", t("Tự cập nhật dữ liệu CVE"), self.cve.auto).on_click(cx.listener(|this, _, _, cx| { this.cve.auto = !this.cve.auto; this.persist(cx); cx.notify() })))
                .child(button("cve-now", if self.updating { t("Đang cập nhật…") } else { t("Cập nhật ngay") }, false).on_click(cx.listener(|this, _, w, cx| this.update_cves(false, w, cx)))))
            .when(self.cve.auto, |d| d.child(step(t("Cập nhật mỗi"), t("Chỉ tải phần đã đổi."), tr!("{} giờ", self.cve.hours), "cve-hours", |e, up| e.cve.hours = if up { e.cve.hours * 2 } else { e.cve.hours / 2 }.clamp(1, 48), cx)))
            .child(setting(t("Engine CVE"), match &self.market.offer {
                Some((r, o)) => tr!("Đang dùng {}. {} có bản {}.", self.market.engine, r.name, o.release.version),
                None if self.ext.registries().is_empty() => tr!("Đang dùng {}. Thêm marketplace để nhận bản engine mới mà không phải cập nhật IDE.", self.market.engine),
                None => tr!("Đang dùng {}, là bản mới nhất.", self.market.engine),
            }).when(self.market.offer.is_some(), |d| d.child(button("engine-up", t("Cập nhật engine"), true).on_click(cx.listener(|this, _, w, cx| this.install_engine(w, cx))))))
            .child(part("Claude Desktop"))
            .child(setting(t("Kết nối với Claude Desktop"), link_hint)
                .when(self.desktop == Link::Stale, |d| d.child(button("desk-fix", t("Nối lại"), true).on_click(cx.listener(|this, _, _, cx| this.link_desktop(true, cx)))))
                .child(button("desk-link", if linked { t("Ngắt") } else { t("Kết nối") }, !linked).on_click(cx.listener(move |this, _, _, cx| this.link_desktop(!linked, cx)))))
            .when(linked, |d| d.child(note(t("Bật cho dự án nào thì Claude Desktop đọc được mã nguồn, git và kết quả quét CVE của dự án đó. File chứa khoá hoặc mật khẩu như .env luôn bị chặn.")).px(px(0.)))
                .children(self.projects.iter().enumerate().map(|(i, p)| div().flex().items_center().gap(px(10.)).h(px(32.)).max_w(px(760.)).child(div().flex_1().min_w_0().flex().gap(px(8.)).items_center().child(div().flex_none().child(p.name.clone())).child(faint(p.root.display().to_string())))
                    .child(toggle(("share", i), tr!("Chia sẻ {}", p.name), p.saved.shared).on_click(cx.listener(move |this, _, _, cx| this.share(i, cx)))))))
            .child(part(t("Tài khoản Claude đã kết nối")))
            .when(self.profiles.is_empty(), |d| d.child(faint(t("Chưa kết nối tài khoản nào. Chọn một cách bên dưới để bắt đầu."))))
            .children(self.profiles.iter().enumerate().map(|(i, a)| {
                let (state, good) = self.sign_in_text(a);
                let used = self.projects.iter().filter(|p| p.profile.as_ref().is_some_and(|x| x.config_dir == a.config_dir)).count();
                let (one, two) = (a.clone(), a.clone());
                div().flex().items_center().gap(px(10.)).py(px(8.)).max_w(px(760.)).border_b_1().border_color(c(LINE)).child(dot(account_colour(i)))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                        .child(div().flex().gap(px(8.)).items_center().child(div().flex_none().child(a.name.clone())).child(faint(tr!("{used} dự án")).flex_none()).child(faint(a.config_dir.display().to_string())))
                        .child(div().text_size(px(12.)).text_color(c(if good { MUT } else { YEL })).truncate().child(state)))
                    .when(!good, |d| d.child(button(("acc-in", i), t("Đăng nhập"), false).on_click(cx.listener(move |this, _, w, cx| this.sign_in(&one, w, cx)))))
                    .child(button(("acc-off", i), t("Ngắt"), false).on_click(cx.listener(move |this, _, w, cx| this.disconnect_account(two.clone(), w, cx))))
            }))
            .child(div().py(px(10.)).flex().flex_wrap().gap(px(8.))
                .child(run("acc-new", t("Đăng nhập tài khoản mới…").into(), Cmd::NewAccount, cx))
                .child(run("acc-dir", t("Kết nối thư mục có sẵn…").into(), Cmd::AccountFolder, cx))
                .child(run("acc-find", t("Tìm trên máy này…").into(), Cmd::FindAccounts, cx))
                .when(!self.profiles.is_empty(), |d| d.child(button("acc-check", t("Kiểm tra đăng nhập"), false).on_click(cx.listener(|this, _, _, cx| { this.sign_ins.clear(); this.check_sign_in(cx); cx.notify() })))))
            .child(note(t("IDE không tự thêm tài khoản nào. Đăng nhập do Claude Code tự làm; IDE không đọc hay lưu token.")).px(px(0.)))
            .child(part(t("Tài khoản GitHub của từng dự án")))
            .children(self.projects.iter().enumerate().map(|(i, p)| {
                let ((name, bad), id) = (self.github_label(p), p.id);
                div().flex().items_center().gap(px(10.)).h(px(36.)).max_w(px(760.)).child(icon(I::Github, 14., if bad { YEL } else { MUT }))
                    .child(div().flex_1().min_w_0().flex().gap(px(8.)).items_center().child(div().flex_none().child(p.name.clone())).child(faint(p.root.display().to_string())))
                    .child(button(("hub", i), name, false).on_click(cx.listener(move |this, _, w, cx| this.pick_github(id, w, cx))))
            }))
            .child(div().py(px(10.)).flex().child(run("hub-new", t("Đăng nhập tài khoản GitHub khác…").into(), Cmd::GithubLogin, cx)))
            .child(note(tr!("Lựa chọn nằm ở {} trong dự án, chỉ trên máy này. Git trong terminal, Claude và các app khác cũng theo tài khoản đó. Token do GitHub CLI giữ; IDE không đọc hay lưu.", esu_core::github::CONFIG)).px(px(0.)))
            .when(self.hub.missing, |d| d.child(note(t("Cần GitHub CLI để dùng nhiều tài khoản GitHub. Cài từ https://cli.github.com rồi thử lại.")).px(px(0.))))
            .when(!tools.is_empty(), |d| d.child(part(t("Language server còn thiếu"))).children(tools.into_iter().map(|x| div().py(px(3.)).font_family(mono()).text_size(px(12.)).text_color(c(MUT)).child(message(&x)))))
            .into_any_element()
    }

    pub fn extensions_page(&mut self, cx: &mut Cx) -> AnyElement {
        let row = || div().flex().items_center().gap(px(12.)).py(px(10.)).border_b_1().border_color(c(LINE)).max_w(px(860.));
        let about = |name: String, detail: String, text: String| div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
            .child(div().flex().items_center().gap(px(8.)).child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(name)).child(faint(detail))).child(div().text_size(px(12.)).text_color(c(MUT)).truncate().child(text));
        let markets = self.ext.registries().to_vec();
        let installed = self.ext.loaded.iter().enumerate().map(|(i, l): (usize, &Loaded)| {
            let (m, on) = (&l.manifest, l.entry.enabled);
            let (id, id2) = (m.id.clone(), m.id.clone());
            let up = self.market.updates.iter().find_map(|u| match u { Update::Available { id, registry, release } if *id == m.id => Some((registry.clone(), release.version.clone())), _ => None });
            let give: Vec<_> = l.entry.granted.describe().iter().map(|x| message(x)).collect();
            let detail = match &l.error { Some(e) => message(e), None if give.is_empty() => m.description.clone(), None => tr!("{}  Quyền: {}", m.description, give.join("; ")) };
            row().child(about(m.name.clone(), format!("{} {}", m.id, m.version), detail))
                .children(up.map(|(r, v)| button(("ext-up", i), tr!("Cập nhật lên {v}"), true).on_click(cx.listener(move |this, _, w, cx| this.fetch_ext(r.clone(), id2.clone(), w, cx)))))
                .child(toggle(("ext-on", i), tr!("Bật {}", m.name), on).on_click({ let id = id.clone(); cx.listener(move |this, _, w, cx| this.enable_ext(&id, !on, w, cx)) }))
                .child(icon_button(("ext-rm", i), I::Trash, t("Gỡ")).on_click(cx.listener(move |this, _, w, cx| this.uninstall_ext(id.clone(), w, cx))))
        }).collect::<Vec<_>>();
        let found = self.market.items.iter().enumerate().map(|(i, (r, x))| {
            let (reg, id) = (r.clone(), x.id.clone());
            let have = self.ext.get(&x.id).is_some();
            let busy = self.market.busy.contains(&x.id);
            row().child(about(x.name.clone(), tr!("{} {}, {} lượt tải, {}", x.id, x.version, x.downloads, r.name), x.description.clone()))
                .child(if have { faint(t("Đã cài")).flex_none().into_any_element() } else {
                    button(("ext-get", i), if busy { t("Đang tải…") } else { t("Cài") }, false).on_click(cx.listener(move |this, _, w, cx| this.fetch_ext(reg.clone(), id.clone(), w, cx))).into_any_element()
                })
        }).collect::<Vec<_>>();
        let none = found.is_empty();
        div().id("ext-page").size_full().overflow_y_scroll().p(px(20.))
            .child(div().flex().items_center().gap(px(8.)).max_w(px(860.)).child(title("Extension").flex_1())
                .child(button("ext-file", t("Cài từ file…"), false).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::InstallExt, w, cx))))
                .child(button("ext-add", t("Thêm marketplace"), markets.is_empty()).on_click(cx.listener(|this, _, w, cx| this.run(Cmd::AddMarket, w, cx)))))
            .child(note(t("Extension chạy trong sandbox, chỉ làm được những việc bạn cho phép lúc cài. Không dùng được extension của VS Code.")).px(px(0.)))
            .child(part(t("Đã cài"))).when(installed.is_empty(), |d| d.child(faint(t("Chưa có extension nào.")))).children(installed)
            .child(part("Marketplace"))
            .children(markets.iter().enumerate().map(|(i, r)| { let url = r.url.clone(); div().flex().items_center().gap(px(8.)).h(px(28.)).max_w(px(860.)).child(icon(I::Store, 13., MUT)).child(div().flex_none().child(r.name.clone())).child(faint(r.url.clone()).flex_1())
                .child(icon_button(("mk-rm", i), I::X, t("Bỏ marketplace này")).on_click(cx.listener(move |this, _, w, cx| this.remove_market(&url, w, cx)))) }))
            .map(|d| if markets.is_empty() { d.child(faint(t("Chưa có marketplace nào. Thêm địa chỉ marketplace của bạn để tìm và cài extension."))) } else {
                d.child(div().py(px(8.)).max_w(px(420.)).child(Input::new(&self.ext_input)))
                    .children(self.market.errors.iter().map(|e| div().text_size(px(12.)).text_color(c(RED)).child(e.clone())))
                    .when(none, |d| d.child(faint(if self.market.loading { t("Đang tìm…") } else { t("Không có extension nào khớp.") }))).children(found)
            })
            .into_any_element()
    }

    pub fn report_page(&self, name: SharedString, text: SharedString, cx: &mut Cx) -> AnyElement {
        div().id("report-page").size_full().overflow_y_scroll().p(px(24.)).child(div().max_w(px(860.)).child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(name)).child(div().pt(px(12.)).child(TextView::markdown("report", text).selectable(true).on_link_click(crate::view::link(cx))))).into_any_element()
    }
}
