//! Tài khoản GitHub của từng dự án. Đăng nhập, đăng xuất và token đều do GitHub CLI giữ.
use crate::app::*;
use crate::i18n::{t, tr};
use esu_core::github::{self, Account};
use gpui_kit::*;
use std::path::PathBuf;

/// Những gì đã hỏi được từ GitHub CLI.
#[derive(Default)]
pub struct Hub {
    asked: bool,
    pub missing: bool,
    pub accounts: Vec<Account>,
}

impl Esu {
    /// Hỏi `gh` một lần khi có dự án dùng git; các lần sau là khi người dùng mở danh sách.
    pub fn first_github(&mut self, cx: &mut Context<Self>) {
        if !std::mem::replace(&mut self.hub.asked, true) { self.load_github(cx) }
    }

    pub fn load_github(&mut self, cx: &mut Context<Self>) {
        let work = cx.background_executor().spawn(async { github::gh().map(|g| github::accounts(&g)) });
        cx.spawn(async move |this, cx| {
            let r = work.await;
            let _ = this.update(cx, |this, cx| {
                this.hub.missing = r.is_none();
                match r {
                    Some(Ok(all)) => this.hub.accounts = all,
                    Some(Err(e)) => this.say(format!("{e:#}"), true, cx),
                    None => this.hub.accounts.clear(),
                }
                // Danh sách đang mở thì thay bằng bản mới.
                if let Some(id) = this.palette.as_ref().and_then(|p| p.all.iter().find_map(|x| if let Pick::Github(id, _) = x.2 { Some(id) } else { None })) {
                    let all = this.github_list(id);
                    if let Some(p) = &mut this.palette { p.all = all }
                    this.filter(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn github_list(&self, id: u64) -> Vec<(SharedString, SharedString, Pick)> {
        let Some(p) = self.projects.iter().find(|p| p.id == id) else { return vec![] };
        let now = p.github.as_ref().ok().and_then(|a| a.as_deref());
        let mut all: Vec<_> = self.hub.accounts.iter().map(|a| {
            let about = [(now == Some(&a.login), t("đang dùng")), (a.active, t("mặc định của máy")), (!a.works, t("cần đăng nhập lại"))];
            let about: Vec<_> = about.iter().filter(|x| x.0).map(|x| x.1).collect();
            (a.login.clone().into(), about.join(", ").into(), Pick::Github(id, Some(a.login.clone())))
        }).collect();
        all.push((t("Theo mặc định của máy").into(), if now.is_none() { t("đang dùng") } else { "" }.into(), Pick::Github(id, None)));
        all.push((t("Đăng nhập tài khoản GitHub khác…").into(), "".into(), Pick::Command(Cmd::GithubLogin)));
        let file = p.root.join(github::CONFIG);
        if file.is_file() { all.push((t("Mở file cấu hình").into(), github::CONFIG.into(), Pick::File(file))) }
        all
    }

    pub fn pick_github(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.projects.iter().find(|p| p.id == id).map(|p| p.name.clone()) else { return };
        if github::gh().is_none() { return self.no_gh(cx) }
        let all = self.github_list(id);
        self.pick(Mode::Pick, &tr!("Tài khoản GitHub cho {name}"), all, window, cx);
        self.load_github(cx);
    }

    fn no_gh(&mut self, cx: &mut Context<Self>) {
        self.hub.missing = true;
        self.say(t("Cần GitHub CLI để dùng nhiều tài khoản GitHub. Cài từ https://cli.github.com rồi thử lại."), true, cx);
    }

    pub fn use_github(&mut self, id: u64, account: Option<String>, cx: &mut Context<Self>) {
        let Some(p) = self.projects.iter().find(|p| p.id == id) else { return };
        let (root, name, state) = (p.root.clone(), p.name.clone(), self.store.dir().to_path_buf());
        // Biến môi trường của tiến trình đang chạy không đổi được từ ngoài.
        let old = !p.terms.is_empty() || p.chats().any(|c| c.agent.is_some());
        self.say(tr!("Đang đặt tài khoản GitHub cho {name}…"), false, cx);
        let who = account.clone();
        let work = move || {
            let dirs: Vec<PathBuf> = esu_core::git::scan(&root).into_iter().map(|r| r.dir).collect();
            let bad = github::choose(&root, &dirs, &state, account.as_deref()).map_err(|e| format!("{e:#}"))?;
            Ok::<_, String>((dirs.len(), bad))
        };
        self.background(id, cx, work, move |this, ix, r, cx| {
            let (n, bad) = match r { Ok(x) => x, Err(e) => return this.say(e, true, cx) };
            this.projects[ix].github = Ok(who.clone());
            let mut text = match &who {
                Some(a) if bad.is_empty() => tr!("{name} dùng tài khoản GitHub {a} cho {n} kho"),
                Some(a) => tr!("{name} đã chuyển sang {a}, nhưng tài khoản này không vào được: {}", bad.join(", ")),
                None => tr!("{name} dùng tài khoản GitHub mặc định của máy"),
            };
            if old { text += &format!(". {}", t("Terminal và Claude đang mở cần mở lại để lệnh gh đổi theo.")) }
            this.say(text, !bad.is_empty(), cx);
        });
    }

    /// Mở đăng nhập của `gh` trong terminal, xong thì trả lại tài khoản mặc định cũ của máy.
    pub fn github_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(gh) = github::gh() else { return self.no_gh(cx) };
        let Some(root) = self.cur().map(|p| p.root.clone()) else { return self.say(t("Hãy thêm một dự án trước, vì terminal đăng nhập mở trong dự án"), true, cx) };
        let before = self.hub.accounts.iter().find(|a| a.active).map(|a| a.login.clone());
        let line = github::login_line(&gh, before.as_deref());
        // Không kèm biến môi trường của dự án: đăng nhập là việc của cả máy.
        self.open_terminal(&root, Some(&line), t("Đăng nhập GitHub"), vec![], window, cx);
    }

    /// Tên tài khoản để hiện, và có gì cần chú ý không.
    pub fn github_label(&self, p: &crate::project::Project) -> (String, bool) {
        match &p.github {
            Err(_) => (t("Tài khoản GitHub chưa áp dụng được").into(), true),
            Ok(Some(a)) => {
                let gone = !self.hub.accounts.is_empty() && !self.hub.accounts.iter().any(|x| x.login.eq_ignore_ascii_case(a) && x.works);
                (if gone { tr!("{a} (cần đăng nhập)") } else { a.clone() }, gone)
            }
            Ok(None) => (match self.hub.accounts.iter().find(|a| a.active) { Some(a) => tr!("Theo máy ({})", a.login), None => t("Theo mặc định của máy").into() }, false),
        }
    }
}
