//! Menu chuột phải và phím tắt của Explorer: một bộ cho cả macOS, Linux và Windows.
use crate::app::*;
use crate::i18n::{t, tr};
use crate::project::*;
use crate::ui::ago;
use crate::view::name_of;
use esu_core::{files, git, os};
use gpui_kit::component::menu::{PopupMenu, PopupMenuItem};
use gpui_kit::*;
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    Beside, With, Reveal, Terminal, Compare, CompareWith, Timeline, Chat, Cut, Copy, Paste, CopyPath, CopyRelative,
    Rename, Delete, NewFile, NewFolder, Up, Down, Left, Right, Open,
}

#[derive(Clone, PartialEq, Debug, Action)]
#[action(namespace = esu, no_json)]
pub struct OnFile(pub Act);

/// Cách mở trong bảng "Mở bằng…".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum With {
    Here,
    System,
    Choose,
}

/// Phím giống VS Code trên từng hệ. Chỉ có tác dụng khi đang đứng ở Explorer.
pub fn keys() -> Vec<KeyBinding> {
    let mac = cfg!(target_os = "macos");
    let k = |on_mac: &'static str, other: &'static str, a: Act| KeyBinding::new(if mac { on_mac } else { other }, OnFile(a), Some("Explorer"));
    vec![
        k("ctrl-enter", "ctrl-enter", Act::Beside),
        k("cmd-alt-r", "shift-alt-r", Act::Reveal),
        k("cmd-x", "ctrl-x", Act::Cut),
        k("cmd-c", "ctrl-c", Act::Copy),
        k("cmd-v", "ctrl-v", Act::Paste),
        k("cmd-alt-c", "shift-alt-c", Act::CopyPath),
        k("cmd-alt-shift-c", "ctrl-shift-alt-c", Act::CopyRelative),
        k("enter", "f2", Act::Rename),
        k("cmd-backspace", "delete", Act::Delete),
        k("cmd-down", "enter", Act::Open),
        k("up", "up", Act::Up),
        k("down", "down", Act::Down),
        k("left", "left", Act::Left),
        k("right", "right", Act::Right),
    ]
}

/// Tên một file hoặc thư mục, không phải đường dẫn.
fn plain_name(name: &str) -> bool {
    let mut c = Path::new(name).components();
    matches!((c.next(), c.next()), (Some(Component::Normal(n)), None) if n == name)
}

impl Esu {
    /// File hoặc thư mục đang chọn trong Explorer; bấm vào chỗ trống là thư mục dự án.
    fn target(&self) -> Option<PathBuf> {
        let p = self.cur()?;
        Some(self.tree_pick.clone().filter(|x| x.starts_with(&p.root)).unwrap_or_else(|| p.root.clone()))
    }

    /// Thứ sẽ được dán. Chép thứ khác sau đó, trong app hay ngoài app, thì lần chép file cũ hết hiệu lực.
    fn paste_sources(&self, cx: &App) -> Vec<(PathBuf, bool)> {
        let Some(item) = cx.read_from_clipboard() else { return vec![] };
        for e in item.entries() {
            if let ClipboardEntry::ExternalPaths(p) = e {
                return p.paths().iter().map(|p| (p.clone(), false)).collect();
            }
        }
        self.file_clip.iter().filter(|c| item.text().is_some_and(|t| t == c.0.to_string_lossy())).cloned().collect()
    }

    pub fn file_menu(&self, menu: PopupMenu, cx: &App) -> PopupMenu {
        let (Some(path), Some(p)) = (self.target(), self.cur()) else { return menu };
        let (dir, root) = (path.is_dir(), path == p.root);
        let item = |name: SharedString, a: Act| PopupMenuItem::new(name).action(Box::new(OnFile(a)));
        let mut m = menu.min_w(px(270.)).action_context(self.tree_focus.clone());
        let reveal = if cfg!(target_os = "macos") { t("Hiện trong Finder") } else if cfg!(windows) { t("Hiện trong File Explorer") } else { t("Hiện trong trình quản lý file") };
        if dir {
            m = m.item(item(t("Tạo file mới…").into(), Act::NewFile)).item(item(t("Tạo thư mục mới…").into(), Act::NewFolder)).separator();
        } else {
            m = m.item(item(t("Mở bên cạnh").into(), Act::Beside)).item(item(t("Mở bằng…").into(), Act::With));
        }
        m = m.item(item(reveal.into(), Act::Reveal)).item(item(t("Mở trong terminal").into(), Act::Terminal)).separator();
        if !dir {
            m = m.item(item(t("Chọn để so sánh").into(), Act::Compare));
            if let Some(a) = self.compare.as_ref().filter(|a| **a != path && a.is_file()) {
                m = m.item(item(tr!("So sánh với {}", name_of(a)).into(), Act::CompareWith));
            }
            m = m.separator().item(item(t("Xem lịch sử file").into(), Act::Timeline)).separator();
        }
        if !root {
            m = m.item(item(t("Claude Code: Thêm vào khung chat").into(), Act::Chat)).separator()
                .item(item(t("Cắt").into(), Act::Cut)).item(item(t("Chép").into(), Act::Copy));
        }
        if dir {
            m = m.item(item(t("Dán").into(), Act::Paste).disabled(self.paste_sources(cx).is_empty()));
        }
        m = m.separator().item(item(t("Chép đường dẫn").into(), Act::CopyPath)).item(item(t("Chép đường dẫn tương đối").into(), Act::CopyRelative));
        if !root {
            m = m.separator().item(item(t("Đổi tên…").into(), Act::Rename)).item(item(t("Xoá").into(), Act::Delete));
        }
        m
    }

    pub fn on_file(&mut self, a: Act, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(path), Some(p)) = (self.target(), self.cur()) else { return };
        let root = path == p.root;
        let dir = path.is_dir();
        let folder = if dir { path.clone() } else { path.parent().unwrap_or(&p.root).to_path_buf() };
        let rel = p.rel(&path).to_path_buf();
        match a {
            Act::Up | Act::Down | Act::Left | Act::Right => return self.walk_tree(a, cx),
            Act::Open if dir => self.toggle_dir(path, cx),
            Act::Open => self.open(&path, None, None, window, cx),
            Act::Beside if !dir => self.open_beside(&path, window, cx),
            Act::With if !dir => {
                let mut all = vec![("Esu IDE".into(), "".into(), Pick::OpenWith(path.clone(), With::Here)), (t("App mặc định của máy").into(), "".into(), Pick::OpenWith(path.clone(), With::System))];
                if cfg!(any(target_os = "macos", windows)) {
                    all.push((t("Chọn app khác…").into(), "".into(), Pick::OpenWith(path.clone(), With::Choose)));
                }
                self.pick(Mode::Pick, &tr!("Mở {} bằng", name_of(&path)), all, window, cx);
            }
            Act::Reveal => cx.reveal_path(&path),
            Act::Terminal => self.terminal_in(&folder, None, &name_of(&folder), window, cx),
            Act::Compare if !dir => {
                self.say(tr!("Đã chọn {}. Bấm chuột phải vào file thứ hai để so sánh.", name_of(&path)), false, cx);
                self.compare = Some(path);
            }
            Act::CompareWith if !dir => self.compare_with(path, cx),
            Act::Timeline if !dir => self.timeline(path, window, cx),
            Act::Chat if !root => self.attach_files(&[path], window, cx),
            Act::Cut | Act::Copy if !root => {
                cx.write_to_clipboard(ClipboardItem::new_string(path.to_string_lossy().into_owned()));
                self.file_clip = Some((path, a == Act::Cut));
            }
            Act::Paste => self.paste_files(folder, window, cx),
            Act::CopyPath => cx.write_to_clipboard(ClipboardItem::new_string(path.to_string_lossy().into_owned())),
            Act::CopyRelative => cx.write_to_clipboard(ClipboardItem::new_string(if root { ".".into() } else { rel.to_string_lossy().into_owned() })),
            Act::Rename if !root => {
                self.pick(Mode::RenameFile, t("Tên mới"), vec![], window, cx);
                self.prefill(name_of(&path), window, cx);
            }
            Act::Delete if !root => self.trash_path(path, window, cx),
            Act::NewFile | Act::NewFolder => {
                let (mode, hint) = if a == Act::NewFile { (Mode::NewFile, t("Đường dẫn file mới, vd. src/a.rs")) } else { (Mode::NewFolder, t("Đường dẫn thư mục mới, vd. src/lib")) };
                let inside = p.rel(&folder).to_string_lossy().into_owned();
                self.pick(mode, hint, vec![], window, cx);
                if !inside.is_empty() { self.prefill(format!("{inside}{}", std::path::MAIN_SEPARATOR), window, cx) }
            }
            _ => {}
        }
        cx.notify();
    }

    pub(crate) fn prefill(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_input.update(cx, |i, cx| {
            i.set_value("", window, cx);
            // Chèn để con trỏ đứng ở cuối.
            i.insert(text, window, cx);
        });
    }

    fn walk_tree(&mut self, a: Act, cx: &mut Context<Self>) {
        let pick = self.tree_pick.clone();
        let Some(p) = self.cur_mut() else { return };
        let at = p.rows.iter().position(|r| Some(&r.path) == pick.as_ref());
        let open = at.is_some_and(|i| p.expanded.contains(&p.rows[i].path));
        let to = match (a, at) {
            (_, None) => 0,
            (Act::Up, Some(i)) => i.saturating_sub(1),
            (Act::Down, Some(i)) => i + 1,
            (Act::Right, Some(i)) if open => i + 1,
            (Act::Right, Some(i)) | (Act::Left, Some(i)) if p.rows[i].is_dir && (a == Act::Right || open) => {
                let path = p.rows[i].path.clone();
                return self.toggle_dir(path, cx);
            }
            // Về thư mục chứa nó.
            (Act::Left, Some(i)) => (0..i).rev().find(|j| p.rows[*j].depth < p.rows[i].depth).unwrap_or(i),
            (_, Some(i)) => i,
        }.min(p.rows.len().saturating_sub(1));
        self.tree_pick = p.rows.get(to).map(|r| r.path.clone());
        self.tree_scroll.scroll_to_item(to, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Mở file ở khung bên phải, khung chính giữ tab đang xem.
    fn open_beside(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(before) = self.cur().map(Project::main_ix) else { return };
        self.open(path, None, None, window, cx);
        let Some(p) = self.cur_mut() else { return };
        if p.tabs.get(p.tab).and_then(Tab::path) != Some(path) { return }
        p.left = before;
        p.split = Some(path.into());
        if p.split_ix().is_none() {
            p.split = None;
            self.say(t("Mở thêm một file khác để xem hai bên cạnh nhau"), false, cx);
        }
        cx.notify();
    }

    pub fn open_with(&mut self, path: &Path, how: With, window: &mut Window, cx: &mut Context<Self>) {
        match how {
            With::Here => self.open(path, None, None, window, cx),
            With::System => cx.open_with_system(path),
            With::Choose if cfg!(target_os = "macos") => {
                let path = path.to_path_buf();
                let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(t("Mở bằng app này").into()) };
                self.choose_paths(options, window, cx, move |this, apps, _, cx| {
                    let Some(app) = apps.first() else { return };
                    if let Err(e) = os::open_with(Some(app), &path) { this.say(e.to_string(), true, cx) }
                });
            }
            With::Choose => if let Err(e) = os::open_with(None, path) { self.say(e.to_string(), true, cx) },
        }
    }

    fn compare_with(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(old) = self.compare.clone() else { return };
        let Some(id) = self.cur().map(|p| p.id) else { return };
        let (a, b) = (old.clone(), path.clone());
        self.background(id, cx, move || git::compare_files(&a, &b), move |this, ix, r, cx| match r {
            Ok(h) if h.is_empty() => this.say(tr!("{} và {} giống hệt nhau, hoặc là file nhị phân", name_of(&old), name_of(&path)), false, cx),
            Ok(hunks) if ix == this.active => this.open_diff(DiffTab { repo: PathBuf::new(), path, staged: false, commit: None, against: Some(old), hunks }, cx),
            Ok(_) => {}
            Err(e) => this.say(format!("{e:#}"), true, cx),
        });
    }

    /// Mọi commit đã sửa file này; chọn một commit để xem nó đổi gì.
    fn timeline(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.cur() else { return };
        let rel = p.rel(&path);
        let Some(repo) = p.repo_of(rel) else { return self.say(t("File này không nằm trong kho git nào"), true, cx) };
        let (id, dir, file) = (p.id, repo.dir.clone(), rel.strip_prefix(&repo.dir).unwrap_or(rel).to_path_buf());
        let changed = repo.status.files.iter().any(|f| f.path == file && f.unstaged());
        let root = p.root.join(&dir);
        let inside = file.clone();
        let job = cx.background_executor().spawn(async move { git::file_log(&root, &inside, 500) });
        cx.spawn_in(window, async move |this, cx| {
            let r = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.cur().is_none_or(|p| p.id != id) { return }
                let log = match r { Ok(l) => l, Err(e) => return this.say(format!("Git: {e:#}"), true, cx) };
                let mut all: Vec<(SharedString, SharedString, Pick)> = vec![];
                if changed { all.push((t("Thay đổi chưa commit").into(), "".into(), Pick::Diff(dir.clone(), file.clone(), None))) }
                let now = now();
                all.extend(log.into_iter().map(|(c, f)| (c.subject.into(), format!("{} · {}", c.author, ago(now - c.time)).into(), Pick::Diff(dir.clone(), f, Some((c.id, c.parents.into_iter().next()))))));
                if all.is_empty() { return this.say(tr!("{} chưa có commit nào", name_of(&file)), false, cx) }
                this.pick(Mode::Pick, &tr!("Lịch sử của {}", name_of(&file)), all, window, cx);
            });
        }).detach();
    }

    fn paste_files(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let all = self.paste_sources(cx);
        let Some(id) = self.cur().map(|p| p.id) else { return };
        if let [(from, true)] = &all[..] {
            let to = dir.join(from.file_name().unwrap_or_default());
            if *from != to && self.relocate(from, &to, window, cx) { self.file_clip = None }
            return;
        }
        // Chép thư mục lớn có thể lâu, nên làm ở luồng nền.
        let work = move || all.iter().map(|(from, _)| files::copy_into(from, &dir)).collect::<Vec<_>>();
        self.background(id, cx, work, |this, ix, done, cx| {
            for r in done {
                match r {
                    Ok(p) => this.tree_pick = Some(p),
                    Err(e) => this.say(format!("{e:#}"), true, cx),
                }
            }
            this.reveal_pick(ix);
        });
    }

    pub fn create_folder(&mut self, name: &str, cx: &mut Context<Self>) {
        let ix = self.active;
        let Some(p) = self.cur() else { return };
        if name.is_empty() || !Path::new(name).components().all(|c| matches!(c, Component::Normal(_))) {
            return self.say(t("Thư mục mới phải nằm trong dự án"), true, cx);
        }
        let path = p.root.join(name);
        if path.exists() { return self.say(tr!("Đã có {name}"), true, cx) }
        if let Err(e) = std::fs::create_dir_all(&path) { return self.say(tr!("Không tạo được {name}: {e}"), true, cx) }
        self.tree_pick = Some(path);
        self.reveal_pick(ix);
        cx.notify();
    }

    /// Nạp lại cây và mở các thư mục cha để thấy mục đang chọn.
    fn reveal_pick(&mut self, ix: usize) {
        let pick = self.tree_pick.clone();
        let p = &mut self.projects[ix];
        for a in pick.iter().flat_map(|x| x.ancestors().skip(1)).take_while(|a| *a != p.root && a.starts_with(&p.root)) {
            p.expanded.insert(a.into());
        }
        p.index = None;
        p.list();
        if let Some(i) = p.rows.iter().position(|r| Some(&r.path) == pick.as_ref()) { self.tree_scroll.scroll_to_item(i, ScrollStrategy::Nearest) }
    }

    pub fn rename_file(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.target() else { return };
        if !plain_name(name) { return self.say(t("Tên không hợp lệ"), true, cx) }
        let to = from.with_file_name(name);
        if from != to { self.relocate(&from, &to, window, cx); }
        window.focus(&self.tree_focus, cx);
    }

    /// Đổi tên hoặc chuyển chỗ trên đĩa, rồi đưa các tab đang mở theo, kể cả phần chưa lưu.
    fn relocate(&mut self, from: &Path, to: &Path, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let ix = self.active;
        // Đánh dấu file vừa bị nơi khác sửa trước khi đường dẫn cũ biến mất.
        self.check_disk(ix, window, cx);
        if let Err(e) = files::rename(from, to) {
            self.say(tr!("Không chuyển được {}: {}", name_of(from), format!("{e:#}")), true, cx);
            return false;
        }
        let new = |p: &Path| p.strip_prefix(from).ok().map(|r| if r.as_os_str().is_empty() { to.to_path_buf() } else { to.join(r) });
        let p = &mut self.projects[ix];
        p.expanded = std::mem::take(&mut p.expanded).into_iter().map(|d| new(&d).unwrap_or(d)).collect::<BTreeSet<_>>();
        p.breakpoints = std::mem::take(&mut p.breakpoints).into_iter().map(|(f, b)| (new(&f).unwrap_or(f), b)).collect();
        p.diagnostics.retain(|f, _| !f.starts_with(from));
        p.split = p.split.take().map(|s| new(&s).unwrap_or(s));
        let (tab, left) = (p.tab, p.left);
        for i in 0..p.tabs.len() {
            let (path, at, draft, conflict, view) = match &mut self.projects[ix].tabs[i] {
                Tab::Doc(d) => { if let Some(n) = new(&d.path) { d.path = n.clone(); d.reader.update(cx, |r, _| r.path = n) } continue }
                Tab::Image(x) => { if let Some(n) = new(&x.path) { x.path = n } continue }
                Tab::File(f) => {
                    let Some(n) = new(&f.path) else { continue };
                    let (e, dirty) = (f.editor.read(cx), f.dirty);
                    let at = e.cursor_position();
                    (n, (at.line, at.character), dirty.then(|| e.value().to_string()), f.conflict, f.view)
                }
                _ => continue,
            };
            // Mở lại ở đường dẫn mới để language server và tô màu theo đúng tên mới.
            let old = self.projects[ix].tabs.remove(i);
            let n = self.projects[ix].tabs.len();
            self.open(&path, Some(at), draft, window, cx);
            let p = &mut self.projects[ix];
            let opened = if p.tabs.len() > n { p.tabs.pop() } else { None };
            // Không mở lại được thì giữ tab cũ, để không mất nội dung.
            p.tabs.insert(i, opened.unwrap_or(old));
            if let Tab::File(f) = &mut p.tabs[i] { f.conflict |= conflict }
            self.set_view(&path, view, cx);
        }
        let p = &mut self.projects[ix];
        (p.tab, p.left) = (tab, left);
        self.tree_pick = Some(to.into());
        self.reveal_pick(ix);
        self.refresh_git(cx);
        self.persist(cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::plain_name;

    #[test]
    fn new_names_stay_in_their_folder() {
        assert!(["a.rs", ".env", "tên có dấu.txt"].iter().all(|n| plain_name(n)));
        assert!(["", ".", "..", "a/b", "../a", "/a", "a/"].iter().all(|n| !plain_name(n)));
    }
}
