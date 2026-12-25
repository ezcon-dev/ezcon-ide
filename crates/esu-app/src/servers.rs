//! Trang MCP: trình duyệt cho Claude, và các MCP server của Claude Code.
use crate::app::*;
use crate::i18n::{t, tr};
use crate::pages::{part, setting, title, toggle};
use crate::project::Page;
use crate::ui::*;
use crate::view::faint;
use esu_core::servers::{self, KNOWN};
use gpui_kit::assets::IconName as I;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::time::Duration;

type Cx<'a> = Context<'a, Esu>;

/// Một MCP server theo lời Claude Code. Chỉ giữ phần để hiện, không giữ khoá trong header hay biến môi trường.
#[derive(Clone, PartialEq)]
pub struct Server {
    name: String,
    status: String,
    scope: String,
    place: String,
    error: String,
    tools: usize,
    web: bool,
}

/// Ô nhập để thêm server.
pub struct Form {
    pub name: Entity<InputState>,
    pub what: Entity<InputState>,
    pub extra: Entity<TextareaState>,
    pub scope: usize,
    pub busy: bool,
}

impl Form {
    pub fn new(window: &mut Window, cx: &mut Context<Esu>) -> Self {
        Self {
            name: cx.new(|cx| InputState::new(window, cx).placeholder(t("Tên, vd. sentry"))),
            what: cx.new(|cx| InputState::new(window, cx).placeholder(t("https://… hoặc lệnh, vd. npx -y ten-goi. Dán được cả đoạn JSON trong tài liệu"))),
            extra: cx.new(|cx| TextareaState::new(window, cx).placeholder(t("Không bắt buộc. Mỗi dòng một mục: Authorization: Bearer … cho địa chỉ web, hoặc KHOÁ=giá trị cho lệnh")).auto_grow(2, 6)),
            scope: 0,
            busy: false,
        }
    }
}

fn read(v: &Value) -> Vec<Server> {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    v["mcpServers"].as_array().into_iter().flatten().filter(|x| x["name"] != "esu-ide").map(|x| Server {
        name: s(&x["name"]), status: s(&x["status"]), scope: s(&x["scope"]), error: s(&x["error"]).chars().take(300).collect(),
        // Địa chỉ có thể kèm khoá sau dấu hỏi, nên chỉ hiện tên máy chủ.
        place: if x["config"]["url"].is_string() { s(&x["urlHost"]) } else { servers::runs(&x["config"]).unwrap_or_default().chars().take(160).collect() },
        tools: x["tools"].as_array().map_or(0, Vec::len), web: x["config"]["url"].is_string(),
    }).collect()
}

impl Esu {
    pub fn ask_servers(&mut self, cx: &mut Context<Self>) {
        if self.cur().is_some_and(|p| p.profile.is_some()) && self.claude.is_some() { self.control("mcp", json!({"subtype": "mcp_status"}), cx) }
    }

    pub fn on_servers(&mut self, ix: usize, v: &Value, cx: &mut Context<Self>) {
        let p = &mut self.projects[ix];
        let all = read(v);
        // Phiên vừa bật thì nhiều server còn đang nối: hỏi lại tới khi xong.
        let wait = all.iter().any(|s| s.status == "pending") || v["connectorsPending"] == true || p.servers_seen.is_none();
        p.servers_seen = Some(all);
        cx.notify();
        if !wait || ix != self.active || !p.on_page(&Page::Mcp) { return }
        let id = p.id;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let _ = this.update(cx, |this, cx| if this.cur().is_some_and(|p| p.id == id && p.on_page(&Page::Mcp)) { this.ask_servers(cx) });
        })
        .detach();
    }

    /// Claude Code chỉ đọc cấu hình lúc bật. Phiên nào đang rảnh thì cho bật lại, hội thoại giữ nguyên.
    pub fn refresh_claude(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(p) = self.by_id(id) else { return };
        let busy = p.chats().any(|c| c.working());
        let old: Vec<_> = p.chats_mut().filter(|c| !c.working()).filter_map(|c| c.agent.take()).collect();
        p.servers_seen = None;
        cx.background_executor().spawn(async move { drop(old) }).detach();
        if busy { self.say(t("Claude đang làm việc nên thay đổi có tác dụng ở phiên sau."), false, cx) }
        cx.notify();
    }

    fn set_claude(&mut self, f: impl FnOnce(&mut esu_core::store::ClaudeOptions), cx: &mut Context<Self>) {
        let Some(p) = self.cur_mut() else { return };
        f(&mut p.saved.claude);
        let id = p.id;
        self.persist(cx);
        self.refresh_claude(id, cx);
        self.ask_servers(cx);
    }

    fn add_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let f = &self.server_form;
        if f.busy { return }
        let (name, what, extra) = (f.name.read(cx).value().to_string(), f.what.read(cx).value().to_string(), f.extra.read(cx).value().to_string());
        let all = match servers::read(&name, &what, &extra) { Ok(v) => v, Err(e) => return self.say(format!("{e:#}"), true, cx) };
        let runs: Vec<_> = all.iter().filter_map(|(_, v)| servers::runs(v)).collect();
        if runs.is_empty() { return self.save_servers(all, window, cx) }
        let text = format!("{}\n\n{}", runs.join("\n"), t("Chương trình này chạy trên máy bạn với quyền của bạn, mỗi khi Claude bật. Chỉ thêm khi bạn tin nơi làm ra nó."));
        let a = window.prompt(PromptLevel::Warning, t("Cho MCP server chạy lệnh này?"), Some(&text), &[t("Huỷ"), t("Thêm")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if a.await == Ok(1) { let _ = this.update_in(cx, |this, window, cx| this.save_servers(all, window, cx)); }
        })
        .detach();
    }

    fn save_servers(&mut self, all: Vec<(String, Value)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((bin, a, root, id)) = self.claude_home(cx) else { return };
        self.server_form.busy = true;
        let scope = servers::SCOPES[self.server_form.scope];
        cx.notify();
        let work = cx.background_executor().spawn(async move { all.iter().try_for_each(|(n, v)| servers::add(&bin, &a, &root, scope, n, v)).map(|()| all.iter().map(|x| x.0.clone()).collect::<Vec<_>>().join(", ")) });
        cx.spawn_in(window, async move |this, cx| {
            let r = work.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.server_form.busy = false;
                match r {
                    Ok(n) => {
                        this.say(tr!("Đã thêm {n}"), false, cx);
                        for i in [this.server_form.name.clone(), this.server_form.what.clone()] { i.update(cx, |i, cx| i.set_value("", window, cx)) }
                        this.server_form.extra.clone().update(cx, |i, cx| i.set_value("", window, cx));
                    }
                    Err(e) => this.say(format!("{e:#}"), true, cx),
                }
                this.refresh_claude(id, cx);
                this.ask_servers(cx);
            });
        })
        .detach();
    }

    fn claude_home(&mut self, cx: &mut Context<Self>) -> Option<(std::path::PathBuf, esu_core::account::Profile, std::path::PathBuf, u64)> {
        let found = self.cur().and_then(|p| Some((self.claude.clone()?, p.profile.clone()?, p.root.clone(), p.id)));
        if found.is_none() { self.say(t("Hãy chọn tài khoản Claude cho dự án này trước"), true, cx) }
        found
    }

    fn remove_server(&mut self, s: Server, window: &mut Window, cx: &mut Context<Self>) {
        let Some((bin, a, root, id)) = self.claude_home(cx) else { return };
        let r = window.prompt(PromptLevel::Warning, &tr!("Gỡ {}?", s.name), Some(if s.scope == "project" { t("Server này nằm trong file .mcp.json của dự án, nên cả nhóm dùng chung file đó cũng mất.") } else { t("Cấu hình của server bị xoá khỏi Claude Code. Muốn dùng lại thì phải thêm lại.") }), &[t("Huỷ"), t("Gỡ")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if r.await != Ok(1) { return }
            let r = cx.background_executor().spawn(async move { servers::remove(&bin, &a, &root, &s.scope, &s.name) }).await;
            let _ = this.update(cx, |this, cx| {
                if let Err(e) = r { this.say(format!("{e:#}"), true, cx) }
                this.refresh_claude(id, cx);
                this.ask_servers(cx);
            });
        })
        .detach();
    }

    fn server_row(&self, i: usize, s: &Server, cx: &mut Cx) -> Div {
        let (colour, state) = match s.status.as_str() {
            "connected" => (GRN, tr!("đã nối, {} công cụ", s.tools)),
            "failed" => (RED, if s.error.is_empty() { t("không nối được").into() } else { s.error.clone() }),
            "needs-auth" => (YEL, t("cần đăng nhập").into()),
            "disabled" => (MUT, t("đang tắt").into()),
            _ => (BLUE, t("đang nối…").into()),
        };
        let scope = match s.scope.as_str() { "local" => t("dự án này"), "user" => t("mọi dự án"), "project" => t("cả nhóm"), "claudeai" => "claude.ai", _ => "" };
        let set = |sub: &'static str, on: Option<bool>, name: String| { let mut v = json!({"subtype": sub, "serverName": name}); if let Some(on) = on { v["enabled"] = json!(on) } v };
        let (on, name) = (s.status != "disabled", s.name.clone());
        div().flex().items_center().gap(px(10.)).py(px(8.)).max_w(px(860.)).border_b_1().border_color(c(LINE))
            .child(div().size(px(8.)).flex_none().rounded_full().bg(c(colour)))
            .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                .child(div().flex().items_center().gap(px(8.)).child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(s.name.clone())).child(faint(scope).flex_none()).child(faint(s.place.clone())))
                .child(div().text_size(px(12.)).text_color(c(MUT)).child(state)))
            .when(s.status == "needs-auth" && s.web, |d| d.child(button(("mcp-in", i), t("Đăng nhập"), true).on_click(cx.listener({ let n = name.clone(); move |this, _, w, cx| {
                let Some((_, a, ..)) = this.claude_home(cx) else { return };
                let line = this.claude_line(&a, &format!("mcp login {}", esu_core::tasks::quote(&n)));
                this.terminal(Some(&line), &tr!("Đăng nhập {n}"), w, cx);
            } }))))
            .when(s.status == "failed", |d| d.child(button(("mcp-again", i), t("Nối lại"), false).on_click(cx.listener({ let n = name.clone(); move |this, _, _, cx| this.control("mcp-set", set("mcp_reconnect", None, n.clone()), cx) }))))
            .child(toggle(("mcp-on", i), tr!("Bật {}", s.name), on).on_click(cx.listener(move |this, _, _, cx| this.control("mcp-set", set("mcp_toggle", Some(!on), name.clone()), cx))))
            .when(servers::SCOPES.contains(&s.scope.as_str()), |d| d.child(icon_button(("mcp-rm", i), I::Trash, t("Gỡ")).on_click(cx.listener({ let s = s.clone(); move |this, _, w, cx| this.remove_server(s.clone(), w, cx) }))))
    }

    pub fn mcp_page(&mut self, cx: &mut Cx) -> AnyElement {
        let Some(p) = self.cur() else { return div().into_any_element() };
        let set = p.saved.claude.clone();
        let list = p.servers_seen.clone();
        let have = |n: &str| list.iter().flatten().any(|s| s.name == n);
        let rows: Vec<_> = list.iter().flatten().enumerate().map(|(i, s)| self.server_row(i, s, cx)).collect();
        let known: Vec<_> = KNOWN.iter().enumerate().filter(|(_, k)| !have(k.0)).map(|(i, (n, what, about))| {
            div().flex().items_center().gap(px(10.)).py(px(6.)).max_w(px(860.)).child(div().w(px(130.)).flex_none().child(*n)).child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(c(MUT)).child(t(about)))
                .child(button(("mcp-known", i), t("Chọn"), false).on_click(cx.listener(move |this, _, w, cx| {
                    for (input, v) in [(this.server_form.name.clone(), *n), (this.server_form.what.clone(), *what)] { input.update(cx, |i, cx| i.set_value(v, w, cx)) }
                    this.server_form.what.clone().update(cx, |i, cx| i.focus(w, cx));
                })))
        }).collect();
        let form = &self.server_form;
        let scopes = [(t("Dự án này"), t("Chỉ bạn, chỉ trong dự án này.")), (t("Mọi dự án"), t("Mọi dự án dùng tài khoản Claude này.")), (t("Cả nhóm"), t("Ghi vào .mcp.json của dự án để đưa lên git. Đừng để khoá ở đây."))];
        let pick = scopes.iter().enumerate().map(|(i, s)| button(("mcp-scope", i), s.0, false).when(form.scope == i, |d| d.border_color(c(ACC)).text_color(c(ACC))).on_click(cx.listener(move |this, _, _, cx| { this.server_form.scope = i; cx.notify() }))).collect::<Vec<_>>();
        let field = |label: &'static str, input: AnyElement| div().flex().items_start().gap(px(10.)).py(px(4.)).max_w(px(860.)).child(div().w(px(130.)).pt(px(6.)).flex_none().text_color(c(MUT)).child(label)).child(div().flex_1().min_w_0().child(input));
        div().id("mcp-page").size_full().overflow_y_scroll().p(px(20.))
            .child(title("MCP"))
            .child(note(t("Công cụ thêm cho Claude trong dự án này. Claude Code giữ cấu hình, khoá và đăng nhập; IDE không lưu gì.")).px(px(0.)))
            .child(part(t("Trình duyệt cho Claude")))
            .when(crate::web::HERE, |d| d.child(setting(t("Trình duyệt trong app"), t("Claude mở trang trong một tab, bấm, gõ, chụp ảnh và đọc lỗi console để tự chạy thử. Trang trên máy này dùng được ngay, trang khác thì hỏi bạn trước."))
                .child(toggle("br-in", t("Trình duyệt trong app"), !set.no_browser).on_click(cx.listener(|this, _, _, cx| this.set_claude(|s| s.no_browser = !s.no_browser, cx))))))
            .children(set.sites.iter().enumerate().map(|(i, s)| { let site = s.clone(); div().flex().items_center().gap(px(8.)).h(px(28.)).max_w(px(760.)).child(icon(I::Globe, 13., MUT)).child(div().flex_1().min_w_0().truncate().child(s.clone())).child(faint(t("luôn cho phép")).flex_none())
                .child(icon_button(("br-site", i), I::X, t("Hỏi lại khi Claude dùng trang này")).on_click(cx.listener(move |this, _, _, cx| { if let Some(p) = this.cur_mut() { p.saved.claude.sites.retain(|x| *x != site) } this.persist(cx); cx.notify() }))) }))
            .child(setting(t("Chrome của bạn"), t("Claude dùng Chrome với các tài khoản bạn đã đăng nhập, và hỏi trước ở trang mới. Cần tiện ích Claude in Chrome và gói Claude trả phí. Tốn thêm ngữ cảnh ở mỗi phiên."))
                .child(button("br-get", t("Lấy tiện ích"), false).on_click(|_, _, cx| cx.open_url("https://chromewebstore.google.com/detail/claude/fcoeoabgfenejglbffodgkkbkcdhcgfn")))
                .child(toggle("br-chrome", t("Chrome của bạn"), set.chrome).on_click(cx.listener(|this, _, _, cx| this.set_claude(|s| s.chrome = !s.chrome, cx)))))
            .child(div().flex().items_center().max_w(px(860.)).child(part(t("MCP server")).flex_1()).child(icon_button("mcp-reload", I::RefreshCw, t("Xem lại")).on_click(cx.listener(|this, _, _, cx| this.ask_servers(cx)))))
            .child(match &list {
                None => faint(if self.cur().is_some_and(|p| p.profile.is_none()) { t("Hãy chọn tài khoản Claude cho dự án này trước") } else { t("Đang hỏi Claude Code…") }),
                Some(v) if v.is_empty() => faint(t("Chưa có MCP server nào")),
                _ => div(),
            })
            .children(rows)
            .child(part(t("Thêm MCP server")))
            .child(field(t("Tên"), Input::new(&form.name).into_any_element()))
            .child(field(t("Địa chỉ hoặc lệnh"), Input::new(&form.what).into_any_element()))
            .child(field(t("Khoá, nếu cần"), Textarea::new(&form.extra).into_any_element()))
            .child(field(t("Dùng cho"), div().flex().flex_col().gap(px(4.)).child(div().flex().gap(px(6.)).children(pick)).child(div().text_size(px(12.)).text_color(c(MUT)).child(scopes[form.scope].1)).into_any_element()))
            .child(div().flex().py(px(8.)).child(button("mcp-add", if form.busy { t("Đang thêm…") } else { t("Thêm") }, true).on_click(cx.listener(|this, _, w, cx| this.add_server(w, cx)))))
            .when(!known.is_empty(), |d| d.child(part(t("Hay dùng"))).children(known))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn hides_keys_from_the_page() {
        let v = serde_json::json!({"mcpServers": [
            {"name": "esu-ide", "status": "connected"},
            {"name": "a", "status": "connected", "scope": "user", "urlHost": "x.vn", "tools": [1, 2], "config": {"type": "http", "url": "https://x.vn/mcp?key=bi-mat", "headers": {"K": "bi-mat"}}},
            {"name": "b", "status": "failed", "error": "hỏng", "config": {"command": "npx", "args": ["y"], "env": {"K": "bi-mat"}}},
        ]});
        let all = super::read(&v);
        assert_eq!(all.iter().map(|s| (s.name.as_str(), s.place.as_str(), s.tools)).collect::<Vec<_>>(), [("a", "x.vn", 2), ("b", "npx y", 0)]);
    }
}
