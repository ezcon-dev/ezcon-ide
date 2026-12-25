//! Tab Simulator: máy ảo iOS hoặc Android chạy ngay trong app, chỗ tải phần còn thiếu,
//! nơi xem Claude tự chạy thử và chỗ dọn dẹp sau khi dùng.
use crate::app::Esu;
use crate::i18n::{message, t, tr};
use crate::ui::*;
use esu_sim::setup::{self, Plan, Progress, Runtime};
use esu_sim::{App as Installed, Device, Hands, Key, Kind, Live, Phase, android, project};
use gpui_kit::assets::IconName as I;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

const STEPS: usize = 60;

enum State {
    /// Chọn máy ảo, hoặc tải phần còn thiếu.
    Choose,
    Starting(Device),
    On(Arc<Live>),
}

/// Những gì máy này có, đọc ở nền.
#[derive(Clone, Default)]
struct Have {
    devices: Vec<Device>,
    ios: Option<setup::Ios>,
    /// Bản iOS và các kiểu iPhone, iPad để tạo máy mới.
    models: Vec<(String, String)>,
    runtime: String,
    images: Vec<(String, u32)>,
    android: bool,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Verdict {
    Pass,
    Fail,
    Skip,
}

struct Flow {
    name: String,
    verdict: Verdict,
    steps: Vec<String>,
    note: String,
}

struct Clean {
    /// Dung lượng theo mã máy ảo.
    sizes: HashMap<String, u64>,
    sdk: Option<u64>,
    runtimes: Vec<Runtime>,
}

pub struct Sim {
    esu: WeakEntity<Esu>,
    root: PathBuf,
    dir: PathBuf,
    state: State,
    have: Option<Have>,
    /// Máy Claude hoặc dự án muốn, để bật ngay khi đọc xong danh sách.
    want: Option<Option<Kind>>,
    /// Khung hình đang hiện, đã thu về đúng cỡ trên màn hình.
    picture: Option<(Arc<RenderImage>, (u32, u32))>,
    /// Cỡ đã dùng cho lần thu nhỏ gần nhất.
    fitted: (u32, u32),
    area: Rc<Cell<Bounds<Pixels>>>,
    shown: bool,
    /// Đang giữ ngón tay; `true` là hai ngón.
    down: Option<bool>,
    /// Đôi tay của người dùng trên máy đang mở.
    hands: Option<Hands>,
    turns: usize,
    dark: bool,
    steps: VecDeque<(String, Instant)>,
    mark: Option<((f64, f64), usize)>,
    summary: String,
    flows: Vec<Flow>,
    apps: Vec<Installed>,
    goal: Entity<InputState>,
    plan: Option<Result<Plan, String>>,
    agreed: bool,
    load: Option<(Kind, Arc<Progress>)>,
    clean: Option<Option<Clean>>,
    busy: Option<String>,
    note: Option<(String, bool)>,
    pub focus: FocusHandle,
    _keep: Vec<Subscription>,
}

/// Việc Claude vừa làm, bằng lời.
fn told(verb: &str, what: &str) -> String {
    match verb {
        "install" => tr!("Cài {what}"),
        "launch" | "url" => tr!("Mở {what}"),
        "stop" => tr!("Đóng {what}"),
        "uninstall" => tr!("Gỡ {what}"),
        "tap" => tr!("Chạm {what}"),
        "double_tap" => tr!("Chạm hai lần {what}"),
        "long_press" => tr!("Giữ {what}"),
        "swipe" => t("Vuốt màn hình").into(),
        "type" => t("Gõ chữ").into(),
        "key" => tr!("Bấm phím {what}"),
        "rotate" => t("Xoay máy").into(),
        "pinch_out" => t("Phóng to").into(),
        "pinch_in" => t("Thu nhỏ").into(),
        _ => what.into(),
    }
}

/// Vài kiểu máy tiêu biểu trong cả danh sách dài của Apple: đời iPhone mới nhất và một iPad.
fn typical(all: &[(String, String)]) -> Vec<(String, String)> {
    let age = |n: &str| n.strip_prefix("iPhone ").and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u32>().ok());
    let newest = all.iter().filter_map(|m| age(&m.1)).max();
    let mut v: Vec<_> = all.iter().filter(|m| newest.is_some() && age(&m.1) == newest).cloned().collect();
    v.sort_by_key(|m| m.1.len());
    // iPad gọi theo chip, vd. `iPad Pro 11-inch (M5)`.
    let chip = |n: &str| n.split_once("(M").and_then(|x| x.1.split(')').next()?.parse::<u32>().ok()).unwrap_or(0);
    v.extend(all.iter().rev().filter(|m| m.1.starts_with("iPad")).max_by_key(|m| chip(&m.1)).cloned());
    v
}

impl Have {
    fn read(dir: &std::path::Path) -> Self {
        let sdk = android::sdk(dir);
        #[allow(unused_mut)]
        let mut h = Self { devices: esu_sim::list(dir), ios: Some(setup::ios()), android: sdk.ready(), images: if sdk.ready() { sdk.images() } else { vec![] }, ..Self::default() };
        #[cfg(target_os = "macos")]
        if h.ios == Some(setup::Ios::Ready) && let Some(r) = esu_sim::ios::runtimes().ok().and_then(|r| r.into_iter().next()) {
            h.models = typical(&esu_sim::ios::models(&r.0).unwrap_or_default());
            h.runtime = r.0;
        }
        h
    }
}

impl Sim {
    pub fn new(esu: WeakEntity<Esu>, root: PathBuf, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let goal = cx.new(|cx| InputState::new(window, cx).placeholder(t("Luồng cần thử (không bắt buộc)")));
        let keep = vec![cx.subscribe_in(&goal, window, |this, _, e: &InputEvent, window, cx| if let InputEvent::PressEnter { .. } = e { this.ask_claude(window, cx) })];
        let mut this = Self {
            esu, root, dir, state: State::Choose, have: None, want: None, picture: None, fitted: (0, 0), area: Rc::default(), shown: false, down: None, hands: None, turns: 0, dark: false,
            steps: VecDeque::new(), mark: None, summary: String::new(), flows: vec![], apps: vec![], goal, plan: None, agreed: false, load: None, clean: None, busy: None, note: None,
            focus: cx.focus_handle(), _keep: keep,
        };
        this.reload(window, cx);
        this
    }

    pub fn name(&self) -> String {
        match &self.state { State::On(l) => l.device.name.clone(), State::Starting(d) => d.name.clone(), State::Choose => "Simulator".into() }
    }

    pub fn show(&mut self, on: bool, cx: &mut Context<Self>) {
        if on && !self.shown {
            // Hình có thể đã đổi trong lúc tab bị che.
            cx.spawn(async move |this, cx| { let _ = this.update(cx, |_, cx| cx.notify()); }).detach();
        }
        self.shown = on;
    }

    pub fn device(&self) -> Option<Device> {
        match &self.state { State::On(l) => Some(l.device.clone()), State::Starting(d) => Some(d.clone()), State::Choose => None }
    }

    fn live(&self) -> Option<&Arc<Live>> {
        if let State::On(l) = &self.state { Some(l) } else { None }
    }

    fn changed(&self, cx: &mut Context<Self>) {
        cx.notify();
        let esu = self.esu.clone();
        cx.defer(move |cx| { let _ = esu.update(cx, |_, cx| cx.notify()); });
    }

    fn say(&mut self, text: impl Into<String>, bad: bool, cx: &mut Context<Self>) {
        self.note = Some((message(&text.into()), bad));
        cx.notify();
    }

    /// Làm một việc ở nền rồi quay lại giao diện.
    fn work<T: Send + 'static>(&self, job: impl FnOnce() -> T + Send + 'static, window: &mut Window, cx: &mut Context<Self>, done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static) {
        let job = cx.background_executor().spawn(async move { job() });
        cx.spawn_in(window, async move |this, cx| {
            let v = job.await;
            let _ = this.update_in(cx, |this, window, cx| done(this, v, window, cx));
        }).detach();
    }

    fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.dir.clone();
        self.work(move || Have::read(&dir), window, cx, |this, h, window, cx| {
            let need_plan = !h.android && setup::ANDROID && this.plan.is_none();
            this.have = Some(h);
            if need_plan { this.fetch_plan(window, cx) }
            if let Some(k) = this.want.take() { this.pick(k, window, cx) }
            cx.notify();
        });
    }

    fn fetch_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.dir.clone();
        self.work(move || setup::plan(&dir).map_err(|e| format!("{e:#}")), window, cx, |this, p, _, cx| { this.plan = Some(p); cx.notify() });
    }

    /// Claude nhờ mở máy ảo. Trả về trạng thái để nó biết còn phải đợi hay phải báo người dùng.
    pub fn wanted(&mut self, open: bool, kind: Option<Kind>, window: &mut Window, cx: &mut Context<Self>) -> Value {
        let other = kind.is_some() && self.device().is_some_and(|d| Some(d.kind) != kind);
        if open && (matches!(self.state, State::Choose) || other && matches!(self.state, State::On(_))) {
            self.note = None;
            if self.have.is_some() { self.pick(kind, window, cx) } else { self.want = Some(kind) }
        }
        match &self.state {
            State::On(l) => json!({"state": "ready", "device": l.device, "turn": l.turn()}),
            State::Starting(_) => json!({"state": "starting"}),
            State::Choose if self.have.is_none() || self.want.is_some() || self.busy.is_some() => json!({"state": "starting"}),
            State::Choose => {
                let why = match &self.note { Some((s, true)) => s.clone(), _ => "Máy này chưa có simulator phù hợp. Tab Simulator trong Esu IDE đang hiện chỗ để tải: hãy nhờ người dùng bấm tải ở đó rồi gọi lại.".into() };
                json!({"state": "missing", "note": why})
            }
        }
    }

    /// Claude tự mở thì chỉ dùng máy do Esu tạo, chưa có thì tạo. Máy riêng của người dùng phải do họ chọn.
    fn pick(&mut self, kind: Option<Kind>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = &self.have else { return };
        let ready = |k: Kind| if k == Kind::Ios { !h.models.is_empty() } else { !h.images.is_empty() };
        let kind = kind.or_else(|| project::likes(&self.root)).filter(|k| ready(*k)).or(kind).unwrap_or(if ready(Kind::Ios) { Kind::Ios } else { Kind::Android });
        if let Some(d) = h.devices.iter().find(|d| d.ours && d.kind == kind).cloned() { return self.start(d, window, cx) }
        if !ready(kind) { return cx.notify() }
        self.make(kind, 0, window, cx);
    }

    fn make(&mut self, kind: Kind, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = self.have.clone() else { return };
        let dir = self.dir.clone();
        self.busy = Some(t("Đang tạo máy ảo").into());
        self.work(move || -> anyhow::Result<Device> {
            match kind {
                #[cfg(target_os = "macos")]
                Kind::Ios => {
                    let id = esu_sim::ios::create(h.models.get(i).ok_or_else(|| anyhow::anyhow!("Chưa có simulator iOS"))?, &h.runtime)?;
                    esu_sim::list(&dir).into_iter().find(|d| d.id == id).ok_or_else(|| anyhow::anyhow!("Không tạo được máy ảo"))
                }
                #[cfg(not(target_os = "macos"))]
                Kind::Ios => Err(anyhow::anyhow!("Simulator iOS chỉ chạy được trên macOS")),
                Kind::Android => android::create(&dir, h.images.get(i).ok_or_else(|| anyhow::anyhow!("Chưa có emulator Android"))?),
            }
        }, window, cx, |this, r, window, cx| {
            this.busy = None;
            match r { Ok(d) => this.start(d, window, cx), Err(e) => this.say(format!("{e:#}"), true, cx) }
        });
        cx.notify();
    }

    fn start(&mut self, d: Device, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window);
        (self.state, self.note, self.clean) = (State::Starting(d.clone()), None, None);
        let (dir, id, was_on) = (self.dir.clone(), d.id.clone(), d.on);
        let (tx, rx) = async_channel::bounded::<()>(1);
        self.work(move || -> anyhow::Result<Live> {
            esu_sim::start(&dir, &d)?;
            let l = Live::connect(&dir, &Device { on: true, ..d }, Some(Box::new(move || { let _ = tx.try_send(()); })))?;
            l.warm();
            Ok(l)
        }, window, cx, move |this, r, window, cx| {
            // Người dùng có thể đã chọn máy khác trong lúc đợi.
            if !matches!(&this.state, State::Starting(d) if d.id == id) { return }
            match r {
                Ok(l) => {
                    let l = Arc::new(l);
                    this.hands = Some(Hands::new(l.clone()));
                    this.state = State::On(l);
                    // Máy người dùng tự bật từ trước thì không phải việc của Esu khi thoát.
                    if !was_on && let Some(d) = this.device() { let _ = this.esu.update(cx, |e, _| { e.sims.insert(id.clone(), d); }); }
                    this.watch(rx, window, cx);
                    this.list_apps(window, cx);
                }
                Err(e) => { this.state = State::Choose; this.say(format!("{e:#}"), true, cx); this.reload(window, cx) }
            }
            this.changed(cx);
        });
        self.changed(cx);
    }

    /// Đưa từng khung hình mới lên màn hình. Chỉ chạy khi tab đang hiện; việc nặng nằm ở luồng nền.
    fn watch(&mut self, rx: async_channel::Receiver<()>, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            let mut all = true;
            loop {
                let Ok(Some(l)) = this.update(cx, |this, _| this.live().cloned()) else { return };
                let Ok((shown, fit)) = this.update_in(cx, |this, window, _| { this.fitted = this.fit(window); (this.shown, this.fitted) }) else { return };
                if shown {
                    let old = std::mem::replace(&mut all, false);
                    let l2 = l.clone();
                    if let Some(f) = cx.background_executor().spawn(async move { l2.fitted(old, fit) }).await {
                        let ok = this.update_in(cx, |this, window, cx| if this.live().is_some_and(|x| Arc::ptr_eq(x, &l)) { this.put(Some(f), window); cx.notify() });
                        if ok.is_err() { return }
                    }
                }
                drop(l);
                if rx.recv().await.is_err() { return }
            }
        }).detach();
    }

    /// Số điểm ảnh thật mà khung hình được vẽ lên.
    fn fit(&self, window: &Window) -> (u32, u32) {
        let (b, k) = (self.area.get().size, window.scale_factor());
        let n = |v: Pixels| (f32::from(v) * k).round() as u32;
        if b.width < px(20.) { (u32::MAX, u32::MAX) } else { (n(b.width), n(b.height)) }
    }

    fn put(&mut self, f: Option<(Vec<u8>, (u32, u32))>, window: &mut Window) {
        let new = f.and_then(|(b, size)| Some((Arc::new(RenderImage::new(vec![image::Frame::new(image::RgbaImage::from_raw(size.0, size.1, b)?)])), size)));
        if let Some((old, _)) = std::mem::replace(&mut self.picture, new) { let _ = window.drop_image(old); }
    }

    /// Lấy lại cả khung ngay, vd. khi cỡ hoặc chiều vừa đổi.
    fn pull(&mut self, window: &mut Window) {
        let Some(l) = self.live().cloned() else { return };
        let fit = self.fit(window);
        self.fitted = fit;
        if let Some(f) = l.fitted(true, fit) { self.put(Some(f), window) }
    }

    /// Rời khỏi máy đang xem, máy vẫn chạy.
    fn leave(&mut self, window: &mut Window) {
        self.put(None, window);
        (self.down, self.hands, self.mark) = (None, None, None);
        self.apps.clear();
        self.state = State::Choose;
    }

    fn choose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window);
        (self.clean, self.note) = (None, None);
        self.reload(window, cx);
        self.changed(cx);
    }

    fn list_apps(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = self.live().cloned() else { return };
        self.work(move || l.apps().unwrap_or_default(), window, cx, |this, v, _, cx| { this.apps = v; cx.notify() });
    }

    // ---- Thao tác của người dùng ----

    fn place(&self, p: Point<Pixels>) -> (f64, f64) {
        let b = self.area.get();
        let k = |a: Pixels, from: Pixels, len: Pixels| (f64::from(f32::from(a - from)) / f64::from(f32::from(len).max(1.))).clamp(0.001, 0.999);
        (k(p.x, b.origin.x, b.size.width), k(p.y, b.origin.y, b.size.height))
    }

    fn fingers(&self, p: Point<Pixels>, two: bool) -> Vec<(f64, f64)> {
        let a = self.place(p);
        // Hai ngón đối xứng qua giữa màn hình, như trong Simulator của Apple.
        if two { vec![a, (1. - a.0, 1. - a.1)] } else { vec![a] }
    }

    fn press(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some(h) = &self.hands else { return };
        let two = e.modifiers.alt;
        h.touch(Phase::Down, self.fingers(e.position, two));
        self.down = Some(two);
    }

    fn drag(&mut self, e: &MouseMoveEvent) {
        let (Some(two), Some(h)) = (self.down, &self.hands) else { return };
        if e.pressed_button != Some(MouseButton::Left) { return self.lift(e.position) }
        h.touch(Phase::Move, self.fingers(e.position, two));
    }

    fn lift(&mut self, at: Point<Pixels>) {
        if let (Some(two), Some(h)) = (self.down.take(), &self.hands) { h.touch(Phase::Up, self.fingers(at, two)) }
    }

    /// Lăn chuột thành một cú kéo của ngón tay.
    fn scroll(&mut self, e: &ScrollEvent, cx: &mut Context<Self>) {
        let (Some(h), b, d) = (&self.hands, self.area.get(), e.delta.pixel_delta(px(40.))) else { return };
        let part = |a: Pixels, len: Pixels| f64::from(f32::from(a) / f32::from(len).max(1.));
        h.wheel(self.place(e.position), (part(d.x, b.size.width), part(d.y, b.size.height)));
        cx.stop_propagation();
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        // Phím gõ vào ô nhập của bảng bên cũng nổi lên tới đây.
        if self.hands.is_none() || !self.focus.is_focused(window) { return }
        let m = k.modifiers;
        if m.secondary(cx) && k.key == "v" {
            let Some(s) = cx.read_from_clipboard().and_then(|c| c.text()) else { return };
            self.run_live(move |l| l.type_text(&s), window, cx);
            return cx.stop_propagation();
        }
        if m.platform || m.control { return }
        let special = match k.key.as_str() {
            "enter" => Some(Key::Enter), "backspace" => Some(Key::Delete), "tab" => Some(Key::Tab), "escape" => Some(Key::Escape),
            "left" => Some(Key::Left), "right" => Some(Key::Right), "up" => Some(Key::Up), "down" => Some(Key::Down), _ => None,
        };
        let text = k.key_char.clone().filter(|s| !s.is_empty()).or_else(|| (k.key == "space").then(|| " ".into()));
        match (special, text) {
            (Some(k), _) => self.run_live(move |l| l.key(k), window, cx),
            (None, Some(s)) => self.run_live(move |l| { let mut c = s.chars(); match (c.next(), c.next()) { (Some(a), None) => l.letter(a), _ => l.type_text(&s) } }, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Gửi lệnh tới máy ảo ở nền; chỉ nói ra khi hỏng.
    fn run_live(&mut self, f: impl FnOnce(&Live) -> anyhow::Result<()> + Send + 'static, window: &mut Window, cx: &mut Context<Self>) {
        let Some(h) = &self.hands else { return };
        let (tx, rx) = async_channel::bounded(1);
        h.run(move |l| { let _ = tx.try_send(f(l)); });
        cx.spawn_in(window, async move |this, cx| if let Ok(Err(e)) = rx.recv().await { let _ = this.update(cx, |this, cx| this.say(format!("{e:#}"), true, cx)); }).detach();
    }

    fn do_live(&mut self, f: impl FnOnce(&Live) -> anyhow::Result<()> + Send + 'static, window: &mut Window, cx: &mut Context<Self>) {
        self.note = None;
        self.run_live(f, window, cx);
        window.focus(&self.focus, cx);
    }

    fn turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = self.live().cloned() else { return };
        self.work(move || l.rotate(), window, cx, |this, r, window, cx| {
            if let Err(e) = r { this.say(format!("{e:#}"), true, cx) }
            this.pull(window);
            cx.notify();
        });
    }

    /// Lưu ảnh màn hình vào thư mục Tải về.
    fn shoot(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = self.live().cloned() else { return };
        self.work(move || -> anyhow::Result<PathBuf> {
            let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
            let to = esu_core::os::home().join("Downloads").join(format!("Simulator-{secs}.png"));
            l.picture(u32::MAX)?.save(&to)?;
            Ok(to)
        }, window, cx, |this, r, _, cx| match r {
            Ok(p) => { cx.reveal_path(&p); this.say(tr!("Đã lưu ảnh vào {}", p.display()), false, cx) }
            Err(e) => this.say(format!("{e:#}"), true, cx),
        });
    }

    pub fn install(&mut self, file: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = self.live().cloned() else { return };
        self.busy = Some(tr!("Đang cài {}", file.file_name().unwrap_or_default().to_string_lossy()));
        self.note = None;
        self.work(move || { let id = l.install(&file)?; l.launch(&id)?; anyhow::Ok(id) }, window, cx, |this, r, window, cx| {
            this.busy = None;
            match r { Ok(id) => this.say(tr!("Đã cài và mở {id}"), false, cx), Err(e) => this.say(format!("{e:#}"), true, cx) }
            this.list_apps(window, cx);
        });
        cx.notify();
    }

    fn choose_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let me = cx.weak_entity();
        // Gói .app của iOS là một thư mục.
        let o = PathPromptOptions { files: true, directories: true, multiple: false, prompt: Some(t("Cài").into()) };
        let _ = self.esu.update(cx, |e, cx| e.choose_paths(o, window, cx, move |_, paths, window, cx| {
            if let Some(p) = paths.into_iter().next() { let _ = me.update(cx, |this, cx| this.install(p, window, cx)); }
        }));
    }

    /// Build và chạy dự án lên máy ảo đang mở, trong terminal.
    fn run_project(&mut self, command: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = self.live() else { return };
        let sdk = android::sdk(&self.dir);
        let line = if l.device.kind == Kind::Android && sdk.ours { let r = sdk.root.display().to_string(); if cfg!(windows) { format!("$env:ANDROID_HOME={}; {command}", esu_core::tasks::quote(&r)) } else { format!("ANDROID_HOME={} {command}", esu_core::tasks::quote(&r)) } } else { command };
        let (esu, root) = (self.esu.clone(), self.root.clone());
        window.defer(cx, move |window, cx| { let _ = esu.update(cx, |e, cx| e.terminal_in(&root, Some(&line), t("Chạy app"), window, cx)); });
    }

    // ---- Claude ----

    fn ask_claude(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = self.live() else { return };
        let goal = self.goal.read(cx).value().trim().to_string();
        let what = if goal.is_empty() { t("Đọc mã nguồn để biết app có những luồng chính nào (vd. đăng nhập, tạo mới, tìm kiếm, thanh toán), rồi thử lần lượt từng luồng.").to_string() } else { tr!("Các luồng cần thử: {goal}") };
        let text = tr!("Hãy chạy thử app của dự án này trên simulator đang mở trong Esu IDE ({}, {}, mã {}).\n\n1. Gọi simulator_open. Nếu app chưa có trong máy thì build bản cho simulator rồi cài bằng simulator_app.\n2. {}\n3. Tự thao tác bằng simulator_act, xem kết quả sau mỗi bước. App văng hoặc sai thì xem simulator_log. Chỉ dùng dữ liệu thử; không đăng nhập tài khoản thật, không thanh toán thật.\n4. Chưa sửa mã. Thử xong gọi simulator_report với kết quả từng luồng, rồi tóm tắt lỗi tìm thấy và chỗ nghi ngờ trong mã.", l.device.name, l.device.os, l.serial(), what);
        (self.flows, self.summary) = (vec![], String::new());
        self.steps.clear();
        let esu = self.esu.clone();
        window.defer(cx, move |_, cx| { let _ = esu.update(cx, |e, cx| e.ask(text, cx)); });
        cx.notify();
    }

    pub fn step(&mut self, v: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let what: String = v["what"].as_str().unwrap_or("").chars().take(80).collect();
        self.steps.push_back((told(v["verb"].as_str().unwrap_or(""), &what), Instant::now()));
        if self.steps.len() > STEPS { self.steps.pop_front(); }
        if v["verb"] == "rotate" && let (Some(l), Some(n)) = (self.live().cloned(), v["turn"].as_u64()) { l.set_turn(n as u8); self.pull(window) }
        if let (Some(x), Some(y)) = (v["at"][0].as_f64(), v["at"][1].as_f64()) {
            self.turns += 1;
            let turn = self.turns;
            self.mark = Some(((x.clamp(0., 1.), y.clamp(0., 1.)), turn));
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(900)).await;
                let _ = this.update(cx, |this, cx| if this.mark.is_some_and(|m| m.1 == turn) { this.mark = None; cx.notify() });
            }).detach();
        }
        if matches!(v["verb"].as_str(), Some("install" | "uninstall" | "launch")) { self.list_apps(window, cx) }
        cx.notify();
    }

    pub fn reported(&mut self, v: &Value, cx: &mut Context<Self>) {
        let s = |v: &Value, most: usize| v.as_str().unwrap_or("").chars().take(most).collect::<String>();
        self.summary = s(&v["summary"], 1000);
        self.flows = v["flows"].as_array().into_iter().flatten().take(100).map(|f| Flow {
            name: s(&f["name"], 200), verdict: match f["result"].as_str() { Some("pass") => Verdict::Pass, Some("fail") => Verdict::Fail, _ => Verdict::Skip },
            steps: f["steps"].as_array().into_iter().flatten().take(50).map(|x| s(x, 300)).collect(), note: s(&f["note"], 1000),
        }).collect();
        cx.notify();
    }

    // ---- Tải ----

    fn download(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let p = Arc::new(Progress::default());
        self.load = Some((kind, p.clone()));
        self.note = None;
        let (dir, plan) = (self.dir.clone(), self.plan.clone().and_then(Result::ok));
        self.work(move || -> anyhow::Result<()> {
            match (kind, plan) {
                #[cfg(target_os = "macos")]
                (Kind::Ios, _) => setup::runtime(&p),
                (Kind::Android, Some(plan)) => setup::install(&dir, &plan, &p),
                _ => Err(anyhow::anyhow!("Chưa biết phải tải gì")),
            }
        }, window, cx, |this, r, window, cx| {
            this.load = None;
            if let Err(e) = r { this.say(format!("{e:#}"), true, cx) }
            this.plan = None;
            this.reload(window, cx);
        });
        // Vẽ lại đều đặn để thanh tiến độ chạy.
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            if !this.update(cx, |this, cx| { cx.notify(); this.load.is_some() }).unwrap_or(false) { return }
        }).detach();
        cx.notify();
    }

    // ---- Dọn dẹp ----

    pub fn tidy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = self.dir.clone();
        self.clean = Some(None);
        self.work(move || {
            let have = Have::read(&dir);
            let sizes = have.devices.iter().filter(|d| d.ours || d.on).map(|d| (d.id.clone(), esu_sim::size(&dir, d))).collect();
            #[cfg(target_os = "macos")]
            let runtimes = setup::runtimes();
            #[cfg(not(target_os = "macos"))]
            let runtimes = vec![];
            (have, Clean { sizes, sdk: setup::own_sdk(&dir).map(|s| s.1), runtimes })
        }, window, cx, |this, (have, clean), _, cx| {
            this.have = Some(have);
            if this.clean.is_some() { this.clean = Some(Some(clean)) }
            cx.notify();
        });
        cx.notify();
    }

    /// Hỏi lại rồi làm một việc dọn dẹp.
    fn sweep(&mut self, title: String, detail: String, yes: &'static str, devices: Vec<Device>, job: impl FnOnce(&std::path::Path) -> anyhow::Result<()> + Send + 'static, window: &mut Window, cx: &mut Context<Self>) {
        let r = window.prompt(PromptLevel::Warning, &title, Some(&detail), &[t("Huỷ"), yes], cx);
        cx.spawn_in(window, async move |this, cx| {
            if !matches!(r.await, Ok(1)) { return }
            let _ = this.update_in(cx, |this, window, cx| {
                if this.device().is_some_and(|d| devices.iter().any(|x| x.id == d.id)) { this.leave(window) }
                let _ = this.esu.update(cx, |e, _| for d in &devices { e.sims.remove(&d.id); });
                this.busy = Some(t("Đang dọn dẹp").into());
                let dir = this.dir.clone();
                this.work(move || job(&dir), window, cx, |this, r, window, cx| {
                    this.busy = None;
                    match r { Ok(()) => this.say(t("Đã dọn xong"), false, cx), Err(e) => this.say(format!("{e:#}"), true, cx) }
                    this.tidy(window, cx);
                });
                this.changed(cx);
            });
        }).detach();
    }

    fn sweep_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ours: Vec<_> = self.have.iter().flat_map(|h| &h.devices).filter(|d| d.ours).cloned().collect();
        let (names, kit) = (ours.iter().map(|d| format!("• {} ({})", d.name, d.os)).collect::<Vec<_>>().join("\n"), matches!(&self.clean, Some(Some(c)) if c.sdk.is_some()));
        let detail = tr!("Xoá hẳn các máy ảo do Esu tạo, cùng app và dữ liệu bên trong:\n{names}\n\nMáy ảo bạn tự tạo không bị đụng tới.");
        let detail = if kit { format!("{detail}\n{}", t("Bộ công cụ Android do Esu tải về cũng bị xoá.")) } else { detail };
        let all = ours.clone();
        self.sweep(t("Dọn hết những gì Esu đã tạo?").into(), detail, t("Xoá hết"), ours, move |dir| {
            for d in &all { esu_sim::delete(dir, d)? }
            setup::remove_sdk(dir)
        }, window, cx);
    }
}

// ---- Vẽ ----

type Cx<'a> = Context<'a, Sim>;

fn card() -> Div {
    div().p(px(14.)).flex().flex_col().gap(px(10.)).rounded(px(8.)).border_1().border_color(c(LINE)).bg(c(SIDE))
}

fn kind_icon(k: Kind) -> I {
    if k == Kind::Ios { I::Smartphone } else { I::TabletSmartphone }
}

impl Sim {
    fn bar(&self, cx: &mut Cx) -> impl IntoElement {
        let bar = div().h(px(34.)).flex_none().flex().items_center().gap(px(4.)).px(px(8.)).border_b_1().border_color(c(LINE));
        let title = match &self.state {
            State::On(l) => format!("{} · {}", l.device.name, l.device.os),
            State::Starting(d) => tr!("Đang bật {}", d.name),
            State::Choose if self.clean.is_some() => t("Dọn dẹp simulator").into(),
            State::Choose => t("Chọn simulator").into(),
        };
        let on = self.live().is_some();
        let android = self.device().is_some_and(|d| d.kind == Kind::Android);
        bar.when(!matches!(self.state, State::Choose) || self.clean.is_some(), |d| d.child(icon_button("sim-list", I::ArrowLeft, t("Chọn simulator khác")).on_click(cx.listener(|this, _, w, cx| this.choose(w, cx)))))
            .child(div().flex_1().min_w_0().px(px(4.)).text_size(px(12.)).truncate().child(title))
            .when(on, |d| d
                .when(android, |d| d.child(icon_button("sim-back", I::Undo2, t("Quay lại")).on_click(cx.listener(|this, _, w, cx| this.do_live(|l| l.key(Key::Back), w, cx)))))
                .child(icon_button("sim-home", I::House, t("Màn hình chính")).on_click(cx.listener(|this, _, w, cx| this.do_live(|l| l.key(Key::Home), w, cx))))
                .when(android, |d| d.child(icon_button("sim-recent", I::LayoutGrid, t("App gần đây")).on_click(cx.listener(|this, _, w, cx| this.do_live(|l| l.key(Key::Recents), w, cx)))))
                .child(icon_button("sim-turn", I::RotateCw, t("Xoay máy")).on_click(cx.listener(|this, _, w, cx| this.turn(w, cx))))
                .child(icon_button("sim-dark", I::Moon, t("Đổi nền sáng/tối")).on_click(cx.listener(|this, _, w, cx| { this.dark = !this.dark; let on = this.dark; this.do_live(move |l| l.dark(on), w, cx) })))
                .child(icon_button("sim-shot", I::Camera, t("Lưu ảnh màn hình")).on_click(cx.listener(|this, _, w, cx| this.shoot(w, cx)))))
            .when(self.clean.is_none(), |d| d.child(icon_button("sim-clean", I::Trash, t("Dọn dẹp")).on_click(cx.listener(|this, _, w, cx| { this.leave(w); this.tidy(w, cx); this.changed(cx) }))))
    }

    fn screen(&self, cx: &mut Cx) -> AnyElement {
        let Some((image, (w, h))) = self.picture.clone() else {
            return div().flex_1().flex().items_center().justify_center().text_color(c(MUT)).child(t("Đang chờ hình")).into_any_element();
        };
        let (area, mark, me) = (self.area.clone(), self.mark, cx.weak_entity());
        let ratio = w as f32 / h as f32;
        // Vẽ vừa khung, giữ đúng tỉ lệ. Khung máy là viền quanh hình.
        let paint = canvas(move |b, window, _| {
            let edge = px(10.);
            let (bw, bh) = (f32::from(b.size.width - edge * 2.).max(1.), f32::from(b.size.height - edge * 2.).max(1.));
            let (pw, ph) = if bw / bh > ratio { (bh * ratio, bh) } else { (bw, bw / ratio) };
            let at = Bounds { origin: point(b.origin.x + (b.size.width - px(pw)) / 2., b.origin.y + (b.size.height - px(ph)) / 2.), size: size(px(pw), px(ph)) };
            if area.replace(at).size != at.size { window.on_next_frame(move |_, cx| { let _ = me.update(cx, |_, cx| cx.notify()); }) }
            at
        }, move |_, at, window, _| {
            window.paint_quad(fill(at.dilate(px(7.)), c(0x474d55)).corner_radii(px(14.)));
            window.paint_quad(fill(at.dilate(px(5.)), rgb(0x000000)).corner_radii(px(12.)));
            if let Err(e) = window.paint_image(at, at, Corners::all(px(8.)), image.clone(), 0, false) { log::warn!("simulator: {e:#}") }
            if let Some(((x, y), _)) = mark {
                let p = point(at.origin.x + at.size.width * x as f32, at.origin.y + at.size.height * y as f32);
                for (r, o) in [(18., 0.25), (9., 0.75)] { window.paint_quad(fill(Bounds { origin: point(p.x - px(r), p.y - px(r)), size: size(px(r * 2.), px(r * 2.)) }, c(ACC).opacity(o)).corner_radii(px(r))) }
            }
        }).size_full();
        div().id("sim-screen").role(Role::Image).aria_label(t("Màn hình simulator")).flex_1().min_w(px(290.)).h_full().p(px(6.)).cursor_default()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, w, cx| if this.area.get().contains(&e.position) { this.press(e, w, cx) }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, _| this.drag(e)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, _| this.lift(e.position)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, _| this.lift(e.position)))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| if this.area.get().contains(&e.position) { this.scroll(e, cx) }))
            .on_drop(cx.listener(|this, p: &ExternalPaths, w, cx| if let Some(f) = p.paths().first() { this.install(f.clone(), w, cx) }))
            .child(paint).into_any_element()
    }

    fn panel(&self, cx: &mut Cx) -> impl IntoElement {
        let Some(l) = self.live() else { return div().into_any_element() };
        let part = |s: &'static str| div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(c(MUT)).child(s);
        let run = project::command(&self.root, l.device.kind, l.serial());
        let apps = self.apps.iter().enumerate().map(|(i, a)| {
            let (open, id) = (a.id.clone(), a.id.clone());
            let gone = a.name.clone();
            div().flex().items_center().gap(px(4.)).text_size(px(12.))
                .child(div().flex_1().min_w_0().truncate().child(a.name.clone()))
                .child(icon_button(("sim-open", i), I::Play, t("Mở app")).on_click(cx.listener(move |this, _, w, cx| { let id = open.clone(); this.do_live(move |l| l.launch(&id), w, cx) })))
                .child(icon_button(("sim-gone", i), I::Trash, t("Gỡ app và dữ liệu")).on_click(cx.listener(move |this, _, w, cx| {
                    let (id, Some(l)) = (id.clone(), this.live().cloned()) else { return };
                    let r = w.prompt(PromptLevel::Warning, &tr!("Gỡ {gone}?"), Some(t("Dữ liệu của app trong máy ảo này cũng bị xoá.")), &[t("Huỷ"), t("Gỡ")], cx);
                    cx.spawn_in(w, async move |this, cx| if matches!(r.await, Ok(1)) {
                        let _ = this.update_in(cx, |this, w, cx| this.work(move || l.uninstall(&id), w, cx, |this, r, w, cx| { if let Err(e) = r { this.say(format!("{e:#}"), true, cx) } this.list_apps(w, cx) }));
                    }).detach();
                })))
        }).collect::<Vec<_>>();
        let flows = self.flows.iter().enumerate().map(|(i, f)| {
            let (i2, colour, word) = match f.verdict { Verdict::Pass => (I::CircleCheck, GRN, t("Đạt")), Verdict::Fail => (I::CircleX, RED, t("Lỗi")), Verdict::Skip => (I::CircleDot, YEL, t("Chưa thử được")) };
            div().id(("flow", i)).flex().flex_col().gap(px(4.)).p(px(8.)).rounded(px(6.)).border_1().border_color(c(LINE)).text_size(px(12.))
                .child(div().flex().items_center().gap(px(6.)).child(icon(i2, 14., colour)).child(div().flex_1().min_w_0().child(f.name.clone())).child(div().flex_none().text_color(c(colour)).child(word)))
                .children(f.steps.iter().enumerate().map(|(n, s)| div().pl(px(20.)).text_color(c(MUT)).child(format!("{}. {s}", n + 1))))
                .when(!f.note.is_empty(), |d| d.child(div().pl(px(20.)).child(f.note.clone())))
        }).collect::<Vec<_>>();
        let busy = self.busy.is_some();
        div().id("sim-panel").w(px(280.)).min_w(px(180.)).flex_shrink(1.).h_full().overflow_y_scroll().border_l_1().border_color(c(LINE)).p(px(12.)).flex().flex_col().gap(px(10.))
            .child(part(t("Claude chạy thử")))
            .child(div().rounded(px(5.)).border_1().border_color(c(LINE)).child(Input::new(&self.goal).appearance(false).text_size(px(12.))))
            .child(button("sim-ask", t("Nhờ Claude chạy thử"), true).on_click(cx.listener(|this, _, w, cx| this.ask_claude(w, cx))))
            .when(!self.steps.is_empty() && self.flows.is_empty(), |d| d.child(div().flex().flex_col().gap(px(3.)).text_size(px(12.)).text_color(c(MUT)).children(self.steps.iter().rev().take(12).rev().enumerate().map(|(i, s)| div().when(i + 1 == self.steps.len().min(12), |d| d.text_color(c(INK))).truncate().child(s.0.clone())))))
            .when(!self.flows.is_empty(), |d| {
                let n = |v| self.flows.iter().filter(|f| f.verdict == v).count();
                d.child(part(t("Kết quả"))).child(div().text_size(px(12.)).child(tr!("{} đạt, {} lỗi, {} chưa thử được", n(Verdict::Pass), n(Verdict::Fail), n(Verdict::Skip))))
                    .when(!self.summary.is_empty(), |d| d.child(div().text_size(px(12.)).text_color(c(MUT)).child(self.summary.clone()))).children(flows)
                    .child(button("sim-tidy", t("Dọn dẹp sau khi thử"), false).on_click(cx.listener(|this, _, w, cx| { this.leave(w); this.tidy(w, cx); this.changed(cx) })))
            })
            .child(div().h(px(1.)).flex_none().bg(c(LINE)))
            .child(part(t("App trong máy")))
            .when(apps.is_empty(), |d| d.child(div().text_size(px(12.)).line_height(px(18.)).text_color(c(MUT)).child(if l.device.kind == Kind::Ios { t("Chưa cài app nào. Kéo thư mục .app thả vào màn hình để cài.") } else { t("Chưa cài app nào. Kéo file .apk thả vào màn hình để cài.") })))
            .children(apps)
            .child(div().flex().flex_wrap().gap(px(6.))
                .children(run.map(|s| button("sim-run", t("Build và chạy dự án"), false).on_click(cx.listener(move |this, _, w, cx| this.run_project(s.clone(), w, cx)))))
                .when(!busy, |d| d.child(button("sim-install", t("Cài app từ file"), false).on_click(cx.listener(|this, _, w, cx| this.choose_app(w, cx))))))
            .into_any_element()
    }

    fn loading(&self, kind: Kind, cx: &mut Cx) -> Option<impl IntoElement + use<>> {
        let (k, p) = self.load.as_ref()?;
        if *k != kind { return None }
        let (part, step) = (p.part(), p.step.lock().unwrap().clone());
        let (done, all) = (p.done.load(Relaxed), p.total.load(Relaxed));
        let text = if kind == Kind::Ios { format!("{step} · {:.0}%", part * 100.) } else { tr!("{step} · {} trong {}", bytes(done), bytes(all)) };
        Some(div().flex().flex_col().gap(px(8.))
            .child(div().text_size(px(12.)).child(text))
            .child(div().h(px(6.)).rounded_full().bg(c(DEEP)).child(div().h_full().w(relative(part.max(0.01))).rounded_full().bg(c(ACC))))
            .child(div().flex().child(button("sim-stop", t("Dừng tải"), false).on_click(cx.listener(|this, _, _, _| if let Some((_, p)) = &this.load { p.stop.store(true, Relaxed) })))))
    }

    fn missing_ios(&self, h: &Have, cx: &mut Cx) -> Option<AnyElement> {
        use setup::Ios::*;
        let say = |s: &'static str| div().text_size(px(12.)).line_height(px(18.)).text_color(c(MUT)).child(s);
        let title = |s: &'static str| div().font_weight(FontWeight::SEMIBOLD).child(s);
        if let Some(l) = self.loading(Kind::Ios, cx) { return Some(card().child(title(t("Đang tải simulator iOS từ Apple"))).child(l).into_any_element()) }
        Some(match h.ios? {
            Ready | Never => return None,
            Xcode => card().child(title(t("iOS cần Xcode"))).child(say(t("Apple chỉ phát hành simulator cùng Xcode, và Xcode chỉ cài được từ App Store. Cài xong thì quay lại đây.")))
                .child(div().flex().gap(px(8.)).child(button("sim-xcode", t("Mở App Store"), true).on_click(|_, _, cx| cx.open_url("macappstore://apps.apple.com/app/id497799835")))
                    .child(button("sim-again", t("Kiểm tra lại"), false).on_click(cx.listener(|this, _, w, cx| this.reload(w, cx))))).into_any_element(),
            Setup => card().child(title(t("Xcode chưa thiết lập xong"))).child(say(t("Bạn cần đọc và đồng ý giấy phép của Apple, rồi để Xcode cài phần còn lại. Terminal sẽ hỏi mật khẩu máy.")))
                .child(div().flex().gap(px(8.)).child(button("sim-license", t("Thiết lập trong terminal"), true).on_click(cx.listener(|this, _, w, cx| {
                    let esu = this.esu.clone();
                    w.defer(cx, move |w, cx| { let _ = esu.update(cx, |e, cx| e.terminal(Some("sudo xcodebuild -license && sudo xcodebuild -runFirstLaunch"), "Xcode", w, cx)); });
                }))).child(button("sim-again", t("Kiểm tra lại"), false).on_click(cx.listener(|this, _, w, cx| this.reload(w, cx))))).into_any_element(),
            Runtime => card().child(title(t("Chưa có simulator iOS"))).child(say(t("Xcode đã có, còn thiếu bản iOS để chạy. Xcode tải bản mới nhất thẳng từ Apple, khoảng 8 GB.")))
                .child(div().flex().child(button("sim-get-ios", t("Tải simulator iOS"), true).on_click(cx.listener(|this, _, w, cx| this.download(Kind::Ios, w, cx))))).into_any_element(),
        })
    }

    fn missing_android(&self, h: &Have, cx: &mut Cx) -> Option<AnyElement> {
        let say = |s: String| div().text_size(px(12.)).line_height(px(18.)).text_color(c(MUT)).child(s);
        let title = |s: &'static str| div().font_weight(FontWeight::SEMIBOLD).child(s);
        if let Some(l) = self.loading(Kind::Android, cx) { return Some(card().child(title(t("Đang tải emulator Android từ Google"))).child(l).into_any_element()) }
        if h.android { return None }
        if !setup::ANDROID { return Some(card().child(title("Android")).child(say(t("Google không có emulator Android cho Linux trên chip ARM").into())).into_any_element()) }
        Some(match &self.plan {
            None => card().child(title(t("Chưa có emulator Android"))).child(say(t("Đang hỏi Google bản mới nhất").into())).into_any_element(),
            Some(Err(e)) => card().child(title(t("Chưa có emulator Android"))).child(say(message(e))).child(div().flex().child(button("sim-plan", t("Thử lại"), false).on_click(cx.listener(|this, _, w, cx| { this.plan = None; this.fetch_plan(w, cx); cx.notify() })))).into_any_element(),
            Some(Ok(p)) => {
                let agreed = self.agreed;
                card().child(title(t("Chưa có emulator Android")))
                    .child(say(tr!("Tải thẳng từ Google, tổng {}, cần khoảng {} trống khi dùng. Mọi thứ nằm trong thư mục riêng của Esu nên xoá được sạch.", bytes(p.size()), bytes(p.room()))))
                    .children(p.parts.iter().map(|x| div().flex().text_size(px(12.)).child(div().flex_1().child(x.name.clone())).child(div().text_color(c(MUT)).child(bytes(x.size)))))
                    .child(div().text_size(px(12.)).child(t("Giấy phép của Google")))
                    .child(div().id("sim-terms").h(px(150.)).overflow_y_scroll().p(px(8.)).rounded(px(5.)).bg(c(DEEP)).text_size(px(11.)).line_height(px(16.)).text_color(c(MUT)).child(p.license.clone()))
                    .child(div().id("sim-agree").role(Role::CheckBox).flex().items_center().gap(px(8.)).cursor_pointer().text_size(px(12.))
                        .child(icon(if agreed { I::SquareCheck } else { I::Square }, 16., if agreed { ACC } else { MUT })).child(t("Tôi đã đọc và đồng ý với giấy phép này"))
                        .on_click(cx.listener(|this, _, _, cx| { this.agreed = !this.agreed; cx.notify() })))
                    .child(div().flex().child(button("sim-get-android", t("Tải emulator Android"), agreed).when(!agreed, |d| d.opacity(0.5)).on_click(cx.listener(|this, _, w, cx| if this.agreed { this.download(Kind::Android, w, cx) })))).into_any_element()
            }
        })
    }

    fn chooser(&self, cx: &mut Cx) -> AnyElement {
        let page = div().id("sim-choose").flex_1().overflow_y_scroll().p(px(24.));
        let Some(h) = &self.have else { return page.child(div().text_color(c(MUT)).child(t("Đang xem máy này có simulator nào"))).into_any_element() };
        let part = |s: &'static str| div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(c(MUT)).child(s);
        let rows = h.devices.iter().enumerate().map(|(i, d)| {
            let d2 = d.clone();
            div().id(("sim-device", i)).role(Role::Button).aria_label(d.name.clone()).flex().items_center().gap(px(10.)).px(px(12.)).py(px(8.)).rounded(px(6.)).border_1().border_color(c(LINE)).cursor_pointer().hover(|s| s.bg(c(HOVER)))
                .child(icon(kind_icon(d.kind), 16., MUT)).child(div().flex_1().min_w_0().truncate().child(d.name.clone()))
                .child(div().text_size(px(12.)).text_color(c(MUT)).child(d.os.clone()))
                .child(div().w(px(110.)).text_size(px(12.)).text_color(c(if d.on { GRN } else { MUT })).child(if d.on { t("Đang bật") } else if d.ours { t("Do Esu tạo") } else { t("Có sẵn") }))
                .on_click(cx.listener(move |this, _, w, cx| if this.busy.is_none() { this.start(d2.clone(), w, cx) }))
        }).collect::<Vec<_>>();
        let new: Vec<_> = h.models.iter().enumerate().map(|(i, m)| (Kind::Ios, i, m.1.clone())).chain(h.images.iter().take(3).enumerate().map(|(i, m)| (Kind::Android, i, format!("Android {}", android::release(m.1))))).collect();
        page.child(div().max_w(px(640.)).mx_auto().flex().flex_col().gap(px(12.))
            .when(!rows.is_empty(), |d| d.child(part(t("Simulator có trên máy"))).children(rows))
            .when(!new.is_empty(), |d| d.child(part(t("Tạo máy mới"))).child(div().flex().flex_wrap().gap(px(8.)).children(new.into_iter().enumerate().map(|(n, (k, i, name))| button(("sim-new", n), name, false).on_click(cx.listener(move |this, _, w, cx| if this.busy.is_none() { this.make(k, i, w, cx) }))))))
            .children(self.missing_ios(h, cx)).children(self.missing_android(h, cx))).into_any_element()
    }

    fn cleaner(&self, cx: &mut Cx) -> AnyElement {
        let page = div().id("sim-cleaner").flex_1().overflow_y_scroll().p(px(24.));
        let (Some(Some(k)), Some(h)) = (&self.clean, &self.have) else { return page.child(div().text_color(c(MUT)).child(t("Đang tính dung lượng"))).into_any_element() };
        let part = |s: &'static str| div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(c(MUT)).child(s);
        let row = || div().flex().items_center().gap(px(8.)).px(px(12.)).py(px(8.)).rounded(px(6.)).border_1().border_color(c(LINE));
        let mine: Vec<_> = h.devices.iter().filter(|d| d.ours || d.on).enumerate().map(|(i, d)| {
            let size = k.sizes.get(&d.id).copied().unwrap_or(0);
            let (a, b, z) = (d.clone(), d.clone(), d.clone());
            row().child(icon(kind_icon(d.kind), 16., MUT))
                .child(div().flex_1().min_w_0().child(div().truncate().child(d.name.clone())).child(div().text_size(px(12.)).text_color(c(MUT)).child(format!("{} · {}", d.os, bytes(size)))))
                .when(d.on, |r| r.child(button(("sim-off", i), t("Tắt máy"), false).on_click(cx.listener(move |this, _, w, cx| {
                    let (d, dir) = (a.clone(), this.dir.clone());
                    let _ = this.esu.update(cx, |e, _| { e.sims.remove(&d.id); });
                    this.busy = Some(tr!("Đang tắt {}", d.name));
                    this.work(move || esu_sim::stop(&dir, &d), w, cx, |this, r, w, cx| { this.busy = None; if let Err(e) = r { this.say(format!("{e:#}"), true, cx) } this.tidy(w, cx) });
                    cx.notify();
                }))))
                .when(d.ours, |r| r
                    .child(button(("sim-wipe", i), t("Xoá dữ liệu"), false).on_click(cx.listener(move |this, _, w, cx| { let d = b.clone(); this.sweep(tr!("Xoá dữ liệu trong {}?", d.name), t("Mọi app và dữ liệu trong máy ảo này bị xoá, máy trở lại như mới.").into(), t("Xoá dữ liệu"), vec![d.clone()], move |dir| esu_sim::erase(dir, &d), w, cx) })))
                    .child(button(("sim-del", i), t("Xoá máy"), false).on_click(cx.listener(move |this, _, w, cx| { let d = z.clone(); this.sweep(tr!("Xoá hẳn {}?", d.name), tr!("Giải phóng {}. Cần lại thì tạo máy mới.", bytes(size)), t("Xoá máy"), vec![d.clone()], move |dir| esu_sim::delete(dir, &d), w, cx) }))))
        }).collect();
        let sdk = k.sdk.map(|n| {
            let ours: Vec<_> = h.devices.iter().filter(|d| d.ours && d.kind == Kind::Android).cloned().collect();
            row().child(icon(I::Download, 16., MUT)).child(div().flex_1().min_w_0().child(t("Bộ công cụ Android do Esu tải")).child(div().text_size(px(12.)).text_color(c(MUT)).child(bytes(n))))
                .child(button("sim-del-sdk", t("Xoá"), false).on_click(cx.listener(move |this, _, w, cx| { let (ours, all) = (ours.clone(), ours.clone()); this.sweep(t("Xoá bộ công cụ Android do Esu tải?").into(), tr!("Giải phóng {}. Các máy ảo Android do Esu tạo cũng bị xoá vì không chạy được nếu thiếu nó.", bytes(n)), t("Xoá"), ours, move |dir| { for d in &all { esu_sim::delete(dir, d)? } setup::remove_sdk(dir) }, w, cx) })))
        });
        #[cfg(target_os = "macos")]
        let runtimes: Vec<_> = k.runtimes.iter().enumerate().map(|(i, r)| {
            let (r2, name, n) = (r.id.clone(), r.name.clone(), r.size);
            row().child(icon(I::Download, 16., MUT)).child(div().flex_1().min_w_0().child(r.name.clone()).child(div().text_size(px(12.)).text_color(c(MUT)).child(tr!("{} · dùng chung với Xcode", bytes(r.size)))))
                .child(button(("sim-del-rt", i), t("Gỡ"), false).on_click(cx.listener(move |this, _, w, cx| { let id = r2.clone(); this.sweep(tr!("Gỡ {name}?"), tr!("Giải phóng {}. Xcode cũng dùng bản này: mọi simulator chạy {name}, kể cả máy bạn tự tạo, sẽ không bật được cho tới khi tải lại.", bytes(n)), t("Gỡ"), vec![], move |_| setup::remove_runtime(&id), w, cx) })))
        }).collect();
        #[cfg(not(target_os = "macos"))]
        let runtimes: Vec<Div> = { let _ = &k.runtimes; vec![] };
        let any = h.devices.iter().any(|d| d.ours) || k.sdk.is_some();
        let total: u64 = h.devices.iter().filter(|d| d.ours).filter_map(|d| k.sizes.get(&d.id)).sum::<u64>() + k.sdk.unwrap_or(0);
        page.child(div().max_w(px(640.)).mx_auto().flex().flex_col().gap(px(12.))
            .when(any, |d| d.child(card().child(tr!("Esu đang chiếm {} cho simulator", bytes(total))).child(div().flex().child(button("sim-all", t("Dọn hết những gì Esu đã tạo"), true).on_click(cx.listener(|this, _, w, cx| this.sweep_all(w, cx)))))))
            .when(!mine.is_empty(), |d| d.child(part(t("Máy ảo"))).children(mine))
            .when(sdk.is_some() || !runtimes.is_empty(), |d| d.child(part(t("Phần đã tải về"))))
            .children(sdk).children(runtimes)
            .when(!any, |d| d.child(div().text_size(px(12.)).text_color(c(MUT)).child(t("Không còn gì do Esu tạo. Máy ảo bạn tự tạo vẫn nguyên."))))).into_any_element()
    }
}

impl Render for Sim {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Cửa sổ vừa đổi cỡ thì thu nhỏ lại từ khung gốc, không kéo giãn khung cũ.
        if self.shown && self.live().is_some() && (self.picture.is_none() || self.fitted != self.fit(window)) { self.pull(window) }
        let note = self.busy.clone().map(|s| (s, false)).or(self.note.clone()).map(|(s, bad)| {
            div().flex_none().flex().items_center().gap(px(10.)).px(px(14.)).py(px(6.)).border_b_1().border_color(c(LINE)).text_size(px(12.)).text_color(c(if bad { RED } else { MUT }))
                .child(div().flex_1().min_w_0().child(s))
                .when(self.busy.is_none(), |d| d.child(icon_button("sim-hush", I::X, t("Đóng")).on_click(cx.listener(|this, _, _, cx| { this.note = None; cx.notify() }))))
        });
        let body = match &self.state {
            _ if self.clean.is_some() => self.cleaner(cx),
            State::Choose => self.chooser(cx),
            State::Starting(d) => div().flex_1().flex().flex_col().items_center().justify_center().gap(px(10.)).child(wave(ACC)).child(tr!("Đang bật {}", d.name)).child(div().text_size(px(12.)).text_color(c(MUT)).child(t("Lần đầu có thể mất một phút"))).into_any_element(),
            State::On(_) => div().flex_1().min_h_0().flex().child(self.screen(cx)).child(self.panel(cx)).into_any_element(),
        };
        div().id("simulator").track_focus(&self.focus).key_context("Simulator").on_key_down(cx.listener(Self::key)).size_full().flex().flex_col().child(self.bar(cx)).children(note).child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::typical;

    #[test]
    fn offers_the_newest_phones() {
        let m = |s: &str| (s.to_string(), s.to_string());
        let all = ["iPhone 16", "iPhone 17 Pro Max", "iPhone 17", "iPhone SE", "iPad Pro (12.9-inch)", "iPad Pro 11-inch (M5)", "iPad mini"].map(m);
        assert_eq!(typical(&all).into_iter().map(|m| m.1).collect::<Vec<_>>(), ["iPhone 17", "iPhone 17 Pro Max", "iPad Pro 11-inch (M5)"]);
        assert!(typical(&[]).is_empty());
    }
}
