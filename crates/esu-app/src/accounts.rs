//! Kết nối tài khoản Claude bằng tay. IDE không tự thêm tài khoản nào, và chỉ biết
//! đường dẫn thư mục cấu hình; đăng nhập, đăng xuất đều do Claude Code làm.
use crate::app::*;
use crate::i18n::{t, tr};
use esu_core::account::{self, Profile, SignIn};
use esu_core::memory;
use esu_core::tasks::quote;
use gpui_kit::*;
use std::path::PathBuf;

fn home() -> PathBuf {
    esu_core::os::home()
}

impl Esu {
    pub fn connect_account(&mut self, p: Profile, cx: &mut Context<Self>) {
        if self.profiles.iter().any(|x| x.config_dir == p.config_dir) {
            return self.say(t("Tài khoản này đã kết nối rồi"), false, cx);
        }
        self.say(tr!("Đã kết nối {}", p.name), false, cx);
        self.profiles.push(p);
        self.persist(cx);
        self.check_sign_in(cx);
    }

    /// Tạo thư mục cấu hình mới rồi mở đăng nhập của Claude Code trong terminal.
    pub fn new_account(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        match account::create(&home(), name) {
            Ok(p) => {
                self.connect_account(p.clone(), cx);
                self.sign_in(&p, window, cx);
            }
            Err(e) => self.say(format!("{e:#}"), true, cx),
        }
    }

    pub fn sign_in(&mut self, p: &Profile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(claude) = self.claude.clone() else { return self.say(t("Chưa cài Claude Code"), true, cx) };
        if self.cur().is_none() {
            return self.say(t("Hãy thêm một dự án trước, vì terminal đăng nhập mở trong dự án"), true, cx);
        }
        let c = format!("CLAUDE_CONFIG_DIR={} {} auth login", quote(&p.config_dir.display().to_string()), quote(&claude.display().to_string()));
        self.terminal(Some(&c), &tr!("Đăng nhập {}", p.name), window, cx);
    }

    pub fn choose_account_dir(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some(t("Kết nối").into()) };
        self.choose_paths(options, window, cx, |this, v, _, cx| match account::from_folder(&v[0]) {
            Ok(p) => this.connect_account(p, cx),
            Err(e) => this.say(format!("{e:#}"), true, cx),
        });
    }

    /// Chỉ tìm khi người dùng bấm, và chỉ kết nối cái được chọn.
    pub fn find_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let all: Vec<_> = account::discover(&home()).into_iter().filter(|p| !self.profiles.iter().any(|x| x.config_dir == p.config_dir))
            .map(|p| (p.name.clone().into(), p.config_dir.display().to_string().into(), Pick::Connect(p))).collect();
        if all.is_empty() {
            return self.say(t("Không thấy tài khoản nào khác trên máy"), false, cx);
        }
        self.pick(Mode::Pick, t("Chọn tài khoản để kết nối"), all, window, cx);
    }

    /// Chỉ gỡ khỏi IDE: thư mục cấu hình, lịch sử và đăng nhập vẫn còn nguyên.
    pub fn disconnect_account(&mut self, p: Profile, window: &mut Window, cx: &mut Context<Self>) {
        let used: Vec<_> = self.projects.iter().filter(|x| x.profile.as_ref().is_some_and(|a| a.config_dir == p.config_dir)).map(|x| x.name.clone()).collect();
        let mut text = t("Chỉ gỡ khỏi Esu IDE. Thư mục cấu hình, lịch sử và đăng nhập của Claude Code vẫn còn nguyên.").to_string();
        if !used.is_empty() {
            text += &format!("\n\n{}", tr!("Các dự án sau sẽ không còn tài khoản, phiên đang chạy bị dừng: {}", used.join(", ")));
        }
        let a = window.prompt(PromptLevel::Warning, &tr!("Ngắt kết nối {}?", p.name), Some(&text), &[t("Huỷ"), t("Ngắt")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if a.await != Ok(1) { return }
            let _ = this.update(cx, |this, cx| {
                for x in this.projects.iter_mut().filter(|x| x.profile.as_ref().is_some_and(|a| a.config_dir == p.config_dir)) {
                    x.profile = None;
                    let old = (std::mem::take(&mut x.chat), x.drop_others());
                    let gone: Vec<_> = old.1.into_iter().chain([old.0]).filter_map(|c| c.agent).collect();
                    cx.background_executor().spawn(async move { drop(gone) }).detach();
                }
                this.profiles.retain(|x| x.config_dir != p.config_dir);
                this.sign_ins.remove(&p.config_dir);
                this.persist(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Vừa đổi tài khoản của dự án đang mở: tài khoản cũ có ghi nhớ mà tài khoản mới chưa có thì hỏi có mang theo không.
    pub fn offer_memory(&mut self, a: Profile, b: Profile, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, name, root)) = self.cur().map(|p| (p.id, p.name.clone(), p.root.clone())) else { return };
        let work = cx.background_executor().spawn({ let (a, b) = (a.clone(), b.clone()); async move { memory::offer(&a, &b, &root) } });
        cx.spawn_in(window, async move |this, cx| {
            let Some(o) = work.await else { return };
            let mut text = tr!("{} có {} ghi nhớ của Claude về dự án này mà {} chưa có.", a.name, o.fresh + o.clash, b.name);
            if o.clash > 0 { text += &format!(" {}", tr!("{} ghi nhớ trong đó trùng tên nhưng khác nội dung, sẽ giữ cả hai bản.", o.clash)) }
            text += &format!("\n\n{}", tr!("Chép sang: cả hai tài khoản đều có. Ghi nhớ sẵn có của {} không bị ghi đè.", b.name));
            text += &if o.linked { format!("\n{}", tr!("Không chuyển hẳn được, vì thư mục ghi nhớ của {} đang dùng chung với nơi khác.", a.name)) } else { format!("\n{}", tr!("Chuyển hẳn: chép xong thì xoá khỏi {}.", a.name)) };
            let answers = [t("Để nguyên"), t("Chép sang"), t("Chuyển hẳn")];
            let answers = &answers[..if o.linked { 2 } else { 3 }];
            let Ok(r) = this.update_in(cx, |_, window, cx| window.prompt(PromptLevel::Info, &tr!("Mang ghi nhớ của {} sang {}?", name, b.name), Some(&text), answers, cx)) else { return };
            let leave = match r.await { Ok(1) => true, Ok(2) => false, _ => return };
            let who = a.name.clone();
            let r = cx.background_executor().spawn(async move { o.run(&who, leave) }).await;
            let _ = this.update(cx, |this, cx| {
                // Claude chỉ đọc ghi nhớ lúc bắt đầu phiên, nên phiên còn trống thì cho chạy lại.
                if let Some(p) = this.by_id(id).filter(|p| p.chat.blank()) && let Some(old) = p.chat.agent.take() {
                    cx.background_executor().spawn(async move { drop(old) }).detach();
                }
                match r {
                    Ok(n) => this.say(tr!("Đã mang {n} ghi nhớ sang {}", b.name), false, cx),
                    Err(e) => this.say(tr!("Chưa mang xong ghi nhớ, không có gì bị mất: {}", format!("{e:#}")), true, cx),
                }
            });
        })
        .detach();
    }

    /// Hỏi Claude Code xem từng tài khoản đã đăng nhập chưa.
    pub fn check_sign_in(&mut self, cx: &mut Context<Self>) {
        let Some(claude) = self.claude.clone() else { return };
        for p in &self.profiles {
            let (claude, dir) = (claude.clone(), p.config_dir.clone());
            let work = cx.background_executor().spawn({ let dir = dir.clone(); async move { account::sign_in(&claude, &dir) } });
            cx.spawn(async move |this, cx| {
                let r = work.await;
                let _ = this.update(cx, |this, cx| {
                    this.sign_ins.insert(dir, r);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub fn sign_in_text(&self, p: &Profile) -> (String, bool) {
        match self.sign_ins.get(&p.config_dir) {
            None if self.claude.is_none() => (t("Chưa cài Claude Code").into(), false),
            None => (t("Đang kiểm tra…").into(), true),
            Some(SignIn::Yes(who)) if who.is_empty() => (t("Đã đăng nhập").into(), true),
            Some(SignIn::Yes(who)) => (tr!("Đã đăng nhập: {who}"), true),
            Some(SignIn::No) => (t("Chưa đăng nhập").into(), false),
            Some(SignIn::Unknown) => (t("Không kiểm tra được").into(), false),
        }
    }
}
