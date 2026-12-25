//! Khung Git: thay đổi, nhánh, graph và chi tiết một commit.
use crate::app::*;
use crate::file_icon::file_icon;
use crate::i18n::{t, tr};
use crate::project::*;
use crate::ui::*;
use crate::view::{Cx, change_colour, dir_of, faint, name_of, row};
use esu_core::git::{self, RefKind};
use esu_core::tasks;
use gpui_kit::assets::IconName as I;
use gpui_kit::component::input::Textarea;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Số commit đọc mỗi lần.
pub const PAGE: usize = 300;
const LANES: [u32; 7] = [ACC, BLUE, GRN, YEL, 0xcf9cf0, 0x7fd6e0, RED];
const ROW: f32 = 24.;
const LANE: f32 = 12.;

fn lane(colour: u16) -> Hsla {
    tint(LANES[colour as usize % LANES.len()])
}

/// Phần hình của một dòng trong graph.
fn graph_cell(node: git::Node, columns: u16, head: bool) -> impl IntoElement {
    canvas(|_, _, _| (), move |b, _, window, _| {
        let at = |(x, y): (u16, u8)| point(b.origin.x + px(LANE * (x as f32 + 0.5)), b.origin.y + b.size.height * (y as f32 / 2.));
        for l in &node.lines {
            let (from, to) = (at(l.from), at(l.to));
            if from.x == to.x {
                window.paint_quad(fill(Bounds::new(point(from.x - px(1.), from.y), size(px(2.), to.y - from.y)), lane(l.colour)));
                continue;
            }
            let mut p = PathBuilder::stroke(px(2.));
            let bend = (to.y - from.y) * 0.6;
            p.move_to(from);
            p.cubic_bezier_to(to, point(from.x, from.y + bend), point(to.x, to.y - bend));
            if let Ok(p) = p.build() {
                window.paint_path(p, lane(l.colour));
            }
        }
        let dot = |r: f32, k: Hsla, window: &mut Window| {
            let m = at((node.column, 1));
            window.paint_quad(fill(Bounds::new(point(m.x - px(r), m.y - px(r)), size(px(2. * r), px(2. * r))), k).corner_radii(px(r)));
        };
        dot(if head { 5.5 } else { 4. }, lane(node.colour), window);
        if head {
            dot(3., c(BG), window);
        }
    })
    .w(px(LANE * columns as f32)).h_full().flex_none()
}

fn badge(r: &git::Ref) -> Div {
    let (i, k) = match r.kind {
        RefKind::Local => (I::GitBranch, if r.head { GRN } else { BLUE }),
        RefKind::Remote => (I::Cloud, MUT),
        RefKind::Tag => (I::Tag, YEL),
    };
    div().flex_none().max_w(px(150.)).h(px(17.)).px(px(5.)).flex().items_center().gap(px(3.)).rounded(px(4.)).bg(c(k).opacity(0.16)).text_color(c(k)).text_size(px(11.))
        .child(icon(i, 10., k)).child(div().min_w_0().truncate().child(r.name.clone()))
}

fn sync(up: u32, down: u32) -> String {
    if up + down > 0 { format!("↑{up} ↓{down}") } else { String::new() }
}

impl Esu {
    /// Graph đang hiện ở đâu đó, nên cần đọc lịch sử khi làm mới.
    pub fn wants_history(&self) -> bool {
        (self.side_open && self.side == Side::Git) || self.cur().is_some_and(|p| matches!(p.tabs.get(p.main_ix()), Some(Tab::Page(Page::Graph))))
    }

    /// Mở graph và chi tiết của một commit.
    pub fn show_commit(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.page(Page::Graph, window, cx);
        let Some(p) = self.cur_mut() else { return };
        if let Some(i) = p.history.as_ref().and_then(|h| h.commits.iter().position(|c| c.id == id)) {
            self.graph_scroll.iter().for_each(|s| s.scroll_to_item(i, ScrollStrategy::Nearest));
        }
        let p = self.cur_mut().unwrap();
        p.commit = Some((id.clone(), None));
        let (root, project) = (p.repo_root(), p.id);
        self.background(project, cx, move || (git::detail(&root, &id).map_err(|e| format!("{e:#}")), id), |this, ix, (r, id), _| {
            if let Some(c) = this.projects[ix].commit.as_mut().filter(|c| c.0 == id) {
                c.1 = Some(r);
            }
        });
        cx.notify();
    }

    pub fn new_branch(&mut self, from: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.cur().is_none_or(|p| p.git.is_none()) {
            return self.say(t("Thư mục này chưa phải kho git."), true, cx);
        }
        self.branch_from = from;
        self.pick(Mode::NewBranch, t("Tên nhánh mới, vd. feature/dang-nhap"), vec![], window, cx);
    }

    fn delete_branch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let r = window.prompt(PromptLevel::Warning, &tr!("Xoá nhánh {name}?"), Some(t("Chỉ xoá nhánh trên máy này. Git từ chối nếu nhánh còn commit chưa gộp.")), &[t("Huỷ"), t("Xoá nhánh")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if r.await == Ok(1) {
                let _ = this.update(cx, |this, cx| this.git(cx, move |root| git::delete_branch(root, &name)));
            }
        })
        .detach();
    }

    fn merge_branch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let into = self.cur().and_then(|p| p.git.as_ref()).map_or(String::new(), |g| g.branch.clone());
        let r = window.prompt(PromptLevel::Info, &tr!("Gộp {name} vào {into}?"), Some(t("Kết quả hiện trong terminal. Nếu có xung đột, các file đó hiện dấu ! trong danh sách thay đổi.")), &[t("Huỷ"), t("Gộp")], cx);
        cx.spawn_in(window, async move |this, cx| {
            if r.await == Ok(1) {
                let _ = this.update_in(cx, |this, window, cx| { let c = this.git_line(&format!("merge --no-edit {}", tasks::quote(&name))); this.terminal(Some(&c), "git merge", window, cx) });
            }
        })
        .detach();
    }

    /// Lệnh git cho terminal, chạy trong kho đang chọn dù terminal mở ở thư mục dự án.
    fn git_line(&self, args: &str) -> String {
        match self.cur().map(|p| &p.repo).filter(|r| !r.as_os_str().is_empty()) {
            Some(r) => format!("git -C {} {args}", tasks::quote(&r.display().to_string())),
            None => format!("git {args}"),
        }
    }

    /// Danh sách kho khi dự án có nhiều kho, hoặc kho duy nhất nằm ở thư mục con.
    fn repo_list(&self, cx: &mut Cx) -> Option<AnyElement> {
        let p = self.cur()?;
        if p.repos.len() < 2 && p.repo.as_os_str().is_empty() { return None }
        let n = p.repos.len();
        let list = uniform_list("repos", n, cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
            let Some(p) = this.cur() else { return vec![] };
            range.filter_map(|i| {
                let r = p.repos.get(i)?;
                let (dir, s) = (r.dir.clone(), &r.status);
                let name = if dir.as_os_str().is_empty() { p.name.clone() } else { dir.display().to_string() };
                let on = r.dir == p.repo;
                Some(row(("repo", i), on).role(Role::ListBoxOption).aria_label(name.clone()).on_click(cx.listener(move |this, _, _, cx| this.select_repo(dir.clone(), cx)))
                    .child(icon(I::FolderGit2, 14., if on { ACC } else { MUT })).child(div().flex_1().min_w_0().truncate().when(on, |d| d.font_weight(FontWeight::SEMIBOLD)).child(name))
                    .child(faint(format!("{} {}", s.branch, sync(s.ahead, s.behind)).trim().to_string()).flex_none().max_w(px(110.)))
                    .when(!s.files.is_empty(), |d| d.child(div().flex_none().px(px(5.)).rounded(px(7.)).bg(c(0x3a4048)).text_size(px(10.)).child(s.files.len().to_string()))))
            }).collect()
        })).track_scroll(&self.repo_scroll).size_full();
        Some(div().flex_none().flex().flex_col().pb(px(8.)).child(note(tr!("KHO ({n})")).py(px(2.)).font_weight(FontWeight::SEMIBOLD).text_size(px(11.)))
            .child(div().h(px(ROW * (n as f32).min(8.))).child(list)).into_any_element())
    }

    /// Tài khoản GitHub của dự án; bấm để đổi.
    fn github_chip(&self, cx: &mut Cx) -> AnyElement {
        let p = self.cur().unwrap();
        let ((name, bad), id) = (self.github_label(p), p.id);
        let tip = match &p.github { Err(e) => crate::i18n::message(e), _ => t("Tài khoản GitHub cho mọi kho trong dự án này").into() };
        row("github", false).flex_none().mb(px(6.)).role(Role::Button).aria_label(tr!("Tài khoản GitHub: {name}")).tooltip(move |w, cx| component::tooltip::Tooltip::new(tip.clone()).build(w, cx))
            .on_click(cx.listener(move |this, _, w, cx| this.pick_github(id, w, cx)))
            .child(icon(I::Github, 14., if bad { YEL } else { MUT })).child(div().flex_1().min_w_0().truncate().when(bad, |d| d.text_color(c(YEL))).child(name)).child(icon(I::ChevronDown, 12., MUT)).into_any_element()
    }

    pub fn git_side(&mut self, cx: &mut Cx) -> AnyElement {
        let p = self.cur().unwrap();
        let Some(g) = p.git.clone() else {
            return div().child(heading("SOURCE CONTROL")).child(note(t("Thư mục này chưa phải kho git.")))
                .child(div().px(px(14.)).child(button("git-init", t("Khởi tạo kho git"), false).on_click(cx.listener(|this, _, w, cx| this.terminal(Some("git init -b main"), "git init", w, cx))))).into_any_element();
        };
        let history = p.history.clone().unwrap_or_default();
        let run = |id: &'static str, i: I, label: &'static str, command: &'static str, cx: &mut Cx| icon_button(id, i, label).on_click(cx.listener(move |this, _, w, cx| { let c = this.git_line(command); this.terminal(Some(&c), &format!("git {command}"), w, cx) }));
        let head = div().flex_none().flex().items_center().justify_between().pr(px(8.)).child(heading("SOURCE CONTROL")).child(div().flex()
            .child(run("git-fetch", I::CloudDownload, "Fetch", "fetch --all", cx))
            .child(run("git-pull", I::ArrowDownToLine, "Pull", "pull --ff-only", cx))
            .child(run("git-push", I::ArrowUpFromLine, "Push", "push", cx)));
        let fold = |id: &'static str, i: usize, label: String, open: bool, cx: &mut Cx| {
            div().h(px(28.)).flex_none().flex().items_center().pr(px(8.)).border_t_1().border_color(c(LINE))
                .child(div().id(id).role(Role::Button).aria_label(label.clone()).flex_1().min_w_0().h_full().pl(px(8.)).flex().items_center().gap(px(4.)).cursor_pointer().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(c(MUT)).hover(|s| s.text_color(c(INK)))
                    .on_click(cx.listener(move |this, _, _, cx| { this.git_open[i] = !this.git_open[i]; cx.notify() }))
                    .child(icon(if open { I::ChevronDown } else { I::ChevronRight }, 12., MUT)).child(label))
        };
        let [branches_open, graph_open] = self.git_open;
        let locals = history.refs.iter().filter(|r| r.kind == RefKind::Local).count();
        let state = format!("{}{}", g.branch, if g.files.is_empty() { t(", không có thay đổi") } else { "" });
        div().size_full().flex().flex_col().overflow_hidden().child(head).children(self.repo_list(cx)).child(self.github_chip(cx))
            .child(div().flex_none().px(px(12.)).flex().flex_col().gap(px(6.)).child(Textarea::new(&self.commit_input))
                .child(button("commit", tr!("Commit vào {}", if p.repo.as_os_str().is_empty() { g.branch.clone() } else { format!("{}: {}", name_of(&p.repo), g.branch) }), true).on_click(cx.listener(|this, _, w, cx| this.commit(w, cx)))))
            .child(note(format!("{state}  {}", sync(g.ahead, g.behind))).flex_none())
            .when(!g.files.is_empty(), |d| d.child(self.changes(&g, cx)))
            .child(fold("fold-branches", 0, tr!("NHÁNH ({locals})"), branches_open, cx)
                .child(icon_button("branch-new", I::GitBranchPlus, t("Tạo nhánh mới")).on_click(cx.listener(|this, _, w, cx| this.new_branch(None, w, cx)))))
            .when(branches_open, |d| d.child(self.branches(&history, cx)))
            .child(fold("fold-graph", 1, "GRAPH".into(), graph_open, cx)
                .child(icon_button("graph-open", I::Maximize2, t("Mở graph trong tab lớn")).on_click(cx.listener(|this, _, w, cx| this.page(Page::Graph, w, cx)))))
            .when(graph_open, |d| d.child(div().flex_1().min_h(px(96.)).child(self.graph(&history, None, cx))))
            .into_any_element()
    }

    fn changes(&self, g: &git::Status, cx: &mut Cx) -> AnyElement {
        let staged: Vec<_> = g.files.iter().filter(|f| f.staged()).cloned().collect();
        let work: Vec<_> = g.files.iter().filter(|f| f.unstaged()).cloned().collect();
        let mut rows: Vec<(bool, Option<git::Change>)> = vec![];
        for (s, v) in [(true, &staged), (false, &work)] {
            if !v.is_empty() {
                rows.push((s, None));
                rows.extend(v.iter().map(|x| (s, Some(x.clone()))));
            }
        }
        let (n, counts) = (rows.len(), (staged.len(), work.len()));
        let list = uniform_list("changes", n, cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
            range.map(|i| {
                let (s, f) = &rows[i];
                let s = *s;
                let Some(f) = f else {
                    let label = if s { tr!("Đã stage ({})", counts.0) } else { tr!("Thay đổi ({})", counts.1) };
                    return row(("change", i), false).cursor_default().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child(div().flex_1().child(label))
                        .child(icon_button(("stage-all", i), if s { I::Minus } else { I::Plus }, if s { t("Bỏ stage tất cả") } else { t("Stage tất cả") })
                            .on_click(cx.listener(move |this, _, _, cx| this.git(cx, move |r| if s { git::unstage(r, Path::new(".")) } else { git::stage(r, Path::new(".")) }))));
                };
                let (path, path2) = (f.path.clone(), f.path.clone());
                let (m, k) = change_colour(&git::Change { work: if s { '.' } else { f.work }, ..f.clone() });
                row(("change", i), false).pl(px(18.))
                    .on_click(cx.listener(move |this, _, _, cx| this.show_diff(path.clone(), s, None, cx)))
                    .child(file_icon(&f.path, 14.)).child(div().flex_none().max_w(px(150.)).truncate().child(name_of(&f.path))).child(faint(dir_of(&f.path)).flex_1())
                    .child(icon_button(("stage", i), if s { I::Minus } else { I::Plus }, if s { t("Bỏ stage") } else { "Stage" }).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let p = path2.clone();
                        this.git(cx, move |r| if s { git::unstage(r, &p) } else { git::stage(r, &p) });
                    })))
                    .child(div().w(px(12.)).text_size(px(11.)).text_color(c(k)).child(m.to_string()))
            }).collect()
        })).size_full();
        // Khung còn lại nhường cho graph; danh sách ngắn thì chỉ chiếm vừa đủ.
        let height = px(ROW * n as f32);
        if self.git_open[1] { div().h(height.min(px(ROW * 10.))).min_h(px(ROW * 2.)).child(list).into_any_element() } else { div().flex_1().min_h_0().child(list).into_any_element() }
    }

    fn branches(&self, h: &Arc<git::History>, cx: &mut Cx) -> AnyElement {
        let mut rows: Vec<Option<usize>> = vec![];
        for kind in [RefKind::Local, RefKind::Remote] {
            let v: Vec<_> = (0..h.refs.len()).filter(|i| h.refs[*i].kind == kind).map(Some).collect();
            if kind == RefKind::Remote && !v.is_empty() {
                rows.push(None);
            }
            rows.extend(v);
        }
        let n = rows.len();
        if n == 0 {
            return note(t("Chưa có nhánh nào. Nhánh hiện ra sau commit đầu tiên.")).flex_none().into_any_element();
        }
        let h = h.clone();
        div().h(px(ROW * (n as f32).min(7.))).min_h(px(ROW * (n as f32).min(3.))).child(uniform_list("branches", n, cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
            range.map(|i| {
                let Some(r) = rows[i].map(|x| &h.refs[x]) else {
                    return row(("branch", i), false).cursor_default().text_size(px(11.)).text_color(c(MUT)).child(t("Trên remote"));
                };
                let (kind, local) = (r.kind, r.kind == RefKind::Local);
                let group = SharedString::from(format!("branch-{i}"));
                let act = |id: &'static str, ic: I, label: &'static str| icon_button((id, i), ic, label).size(px(20.));
                let name = |r: &git::Ref| r.name.clone();
                let (id, go, merge, delete, twice) = (r.commit.clone(), name(r), name(r), name(r), name(r));
                let head = r.head;
                let more = if r.gone { t("remote đã xoá").to_string() } else { sync(r.ahead, r.behind) };
                row(("branch", i), false).relative().group(group.clone()).role(Role::Button).aria_label(r.name.clone())
                    // Bấm để xem trong graph, bấm đúp để chuyển sang.
                    .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| if e.click_count() > 1 {
                        let n = twice.clone();
                        if !head { this.git(cx, move |root| git::switch(root, &n, kind)) }
                    } else {
                        this.show_commit(id.clone(), w, cx);
                    }))
                    .child(icon(if head { I::Check } else if local { I::GitBranch } else { I::Cloud }, 13., if head { GRN } else { MUT }))
                    .child(div().flex_1().min_w_0().truncate().when(head, |d| d.font_weight(FontWeight::SEMIBOLD)).child(r.name.clone()))
                    .child(faint(more).flex_none())
                    .when(!head, |d| d.child(div().absolute().right(px(6.)).top_0().h_full().pl(px(6.)).flex().items_center().bg(c(HOVER)).invisible().group_hover(group, |s| s.visible())
                        .child(act("b-go", I::ArrowRightLeft, t("Chuyển sang nhánh này")).on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); let n = go.clone(); this.git(cx, move |root| git::switch(root, &n, kind)) })))
                        .child(act("b-merge", I::GitMerge, t("Gộp vào nhánh hiện tại")).on_click(cx.listener(move |this, _, w, cx| { cx.stop_propagation(); this.merge_branch(merge.clone(), w, cx) })))
                        .when(local, |d| d.child(act("b-del", I::Trash, t("Xoá nhánh")).on_click(cx.listener(move |this, _, w, cx| { cx.stop_propagation(); this.delete_branch(delete.clone(), w, cx) }))))))
            }).collect()
        })).size_full()).into_any_element()
    }

    /// Danh sách commit kèm graph. `width`: bề rộng khi nằm trong tab; đủ rộng thì thêm tác giả, thời gian và mã commit.
    fn graph(&self, h: &Arc<git::History>, width: Option<f32>, cx: &mut Cx) -> AnyElement {
        if h.commits.is_empty() {
            return note(if self.cur().is_some_and(|p| p.history.is_some()) { t("Chưa có commit nào.") } else { t("Đang đọc lịch sử…") }).into_any_element();
        }
        let wide = width.is_some();
        let (dates, authors) = (width.is_some_and(|w| w >= 480.), width.is_some_and(|w| w >= 680.));
        let columns = h.nodes.iter().map(git::Node::width).max().unwrap_or(1).min(if wide { 24 } else { 7 });
        let (n, h) = (h.commits.len() + usize::from(h.more), h.clone());
        uniform_list(if wide { "graph-wide" } else { "graph" }, n, cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
            let picked = this.cur().and_then(|p| p.commit.as_ref()).map(|c| c.0.clone());
            let now = now();
            range.map(|i| {
                let id = (if wide { "gw" } else { "g" }, i);
                let Some(k) = h.commits.get(i) else {
                    return row(id, false).justify_center().text_color(c(BLUE)).child(t("Tải thêm commit cũ hơn")).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(p) = this.cur_mut() { p.history_limit += PAGE }
                        this.refresh_git(cx);
                    }));
                };
                let refs: Vec<_> = h.refs.iter().filter(|r| r.commit == k.id).collect();
                let hidden = refs.len().saturating_sub(if authors { 4 } else { 1 });
                let head = h.head.as_deref() == Some(&*k.id);
                let commit = k.id.clone();
                let tip = SharedString::from(format!("{}\n{} · {} · {}", k.subject, k.author, ago(now - k.time), &k.id[..8.min(k.id.len())]));
                // Nét của graph phải chạm mép dòng, nên không có khoảng đệm dọc.
                row(id, picked.as_deref() == Some(&*k.id)).pl(px(6.)).role(Role::ListBoxOption).aria_label(k.subject.clone())
                    .when(!authors, |d| d.tooltip(move |w, cx| component::tooltip::Tooltip::new(tip.clone()).build(w, cx)))
                    .on_click(cx.listener(move |this, _, w, cx| this.show_commit(commit.clone(), w, cx)))
                    .child(div().h_full().flex_none().overflow_hidden().child(graph_cell(h.nodes[i].clone(), columns, head)))
                    .children(refs.iter().take(refs.len() - hidden).map(|r| badge(r).when(!wide, |d| d.max_w(px(90.)))))
                    .when(hidden > 0, |d| d.child(faint(format!("+{hidden}")).flex_none()))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).when(head, |d| d.font_weight(FontWeight::SEMIBOLD)).child(k.subject.clone()))
                    .when(authors, |d| d.child(faint(k.author.clone()).w(px(110.)).flex_none()))
                    .when(dates, |d| d.child(faint(ago(now - k.time)).w(px(90.)).flex_none()))
                    .when(authors, |d| d.child(faint(k.id[..8.min(k.id.len())].to_string()).font_family(mono()).flex_none()))
            }).collect()
        })).track_scroll(&self.graph_scroll[usize::from(wide)]).size_full().into_any_element()
    }

    /// `width`: bề rộng vùng editor. Hẹp thì chi tiết commit nằm dưới và bớt cột.
    pub fn graph_page(&mut self, width: f32, cx: &mut Cx) -> AnyElement {
        let p = self.cur().unwrap();
        if p.git.is_none() {
            return note(t("Thư mục này chưa phải kho git.")).pt(px(20.)).into_any_element();
        }
        let h = p.history.clone().unwrap_or_default();
        let beside = width >= 900.;
        let detail = self.commit_detail(beside, cx);
        let list = if beside && detail.is_some() { width - 300. } else { width };
        div().size_full().flex().when(!beside, |d| d.flex_col())
            .child(div().flex_1().min_w_0().min_h_0().py(px(6.)).child(self.graph(&h, Some(list), cx)))
            .children(detail)
            .into_any_element()
    }

    fn commit_detail(&self, beside: bool, cx: &mut Cx) -> Option<AnyElement> {
        let (id, d) = self.cur()?.commit.as_ref()?;
        let pane = div().id("commit-detail").flex_none().flex().flex_col().bg(c(SIDE)).border_color(c(LINE)).map(|d| if beside { d.w(px(300.)).h_full().border_l_1() } else { d.w_full().h(relative(0.45)).border_t_1() });
        let d = match d {
            None => return Some(pane.child(note(t("Đang đọc commit…"))).into_any_element()),
            Some(Err(e)) => return Some(pane.child(note(e.clone())).into_any_element()),
            Some(Ok(d)) => d,
        };
        let (subject, body) = d.message.split_once('\n').unwrap_or((&d.message, ""));
        let (copy, from, scan) = (id.clone(), id.clone(), id.clone());
        let files: Vec<(char, PathBuf)> = d.files.clone();
        let what = (id.clone(), d.parent.clone());
        let n = files.len();
        Some(pane
            .child(div().id("commit-text").flex_none().max_h(relative(0.5)).overflow_y_scroll().p(px(14.)).flex().flex_col().gap(px(6.))
                .child(div().flex().items_start().gap(px(6.)).child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).child(subject.to_string()))
                    .child(icon_button("commit-close", I::X, t("Đóng")).on_click(cx.listener(|this, _, _, cx| { if let Some(p) = this.cur_mut() { p.commit = None } cx.notify() }))))
                .when(!body.trim().is_empty(), |d| d.child(div().text_size(px(12.)).line_height(px(18.)).text_color(c(MUT)).child(body.trim().to_string())))
                .child(faint(format!("{} <{}>", d.author, d.email))).child(faint(ago(now() - d.time)))
                .child(div().flex().items_center().gap(px(4.)).child(faint(id[..12.min(id.len())].to_string()).font_family(mono()))
                    .child(icon_button("commit-copy", I::Copy, t("Sao chép mã commit")).on_click(cx.listener(move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                        this.say(t("Đã sao chép mã commit"), false, cx);
                    }))))
                .child(button("commit-branch", t("Tạo nhánh từ đây"), false).on_click(cx.listener(move |this, _, w, cx| this.new_branch(Some(from.clone()), w, cx))))
                .child(button("commit-malware", t("Tìm mã độc trong commit này"), false).on_click(cx.listener(move |this, _, w, cx| {
                    let Some(repo) = this.cur().map(|p| p.repo.clone()) else { return };
                    this.scan_malware(esu_core::malware::Scope::Commit(repo, scan.clone()), w, cx);
                }))))
            .child(heading(tr!("FILE THAY ĐỔI ({n})")).border_t_1().border_color(c(LINE)))
            .child(uniform_list("commit-files", n, cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                range.map(|i| {
                    let (m, f) = &files[i];
                    let k = match m { 'A' => GRN, 'D' => RED, _ => YEL };
                    let (path, what) = (f.clone(), what.clone());
                    row(("cf", i), false).on_click(cx.listener(move |this, _, _, cx| this.show_diff(path.clone(), false, Some(what.clone()), cx)))
                        .child(file_icon(f, 14.)).child(div().flex_none().max_w(px(160.)).truncate().child(name_of(f))).child(faint(dir_of(f)).flex_1())
                        .child(div().w(px(12.)).text_size(px(11.)).text_color(c(k)).child(m.to_string()))
                }).collect()
            })).flex_1().min_h_0())
            .into_any_element())
    }
}
