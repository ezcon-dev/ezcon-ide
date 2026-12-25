//! Công cụ để Claude tự dùng simulator. Chạy trong tiến trình MCP riêng, và chỉ đụng tới máy ảo
//! người dùng đang mở trong tab Simulator của đúng dự án đó.
use crate::{Device, Key, Kind, Live, Node, Phase};
use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use esu_core::mcp::{Extra, ask_ide};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Cạnh dài của ảnh gửi cho Claude. Mọi toạ độ Claude dùng đều theo ảnh này.
const LONG: u32 = 1000;
/// Số phần tử tối đa trong một danh sách.
const MOST: usize = 150;

#[derive(Default)]
pub struct Tools {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    live: Option<Live>,
    nodes: Vec<Node>,
    /// Số khung hình lúc đọc `nodes`: chưa có khung mới thì danh sách còn đúng.
    at: u32,
    seen: Option<Instant>,
    /// App Claude mở gần nhất, để báo khi nó văng.
    app: Option<String>,
}

struct Turn<'a> {
    dir: &'a Path,
    root: &'a Path,
    s: MutexGuard<'a, State>,
}

/// Kích thước ảnh gửi đi.
fn view(l: &Live) -> (f64, f64) {
    let mut size = (1u32, 1u32);
    l.frame(true, &mut |s| size = s.size);
    let k = (f64::from(LONG) / f64::from(size.0.max(size.1))).min(1.);
    ((f64::from(size.0) * k).round(), (f64::from(size.1) * k).round())
}

fn lines(nodes: &[Node], (w, h): (f64, f64)) -> String {
    let mut out: Vec<String> = nodes.iter().take(MOST).enumerate().map(|(i, n)| {
        let cut = |s: &str| s.chars().filter(|c| !matches!(c, '\u{200e}' | '\u{200f}')).take(120).collect::<String>().replace('\n', " ");
        let (x, y) = n.center();
        let mut l = format!("{} {} \"{}\"", i + 1, n.role, cut(&n.label));
        if !n.value.is_empty() { l += &format!(" = \"{}\"", cut(&n.value)) }
        if !n.id.is_empty() && n.id != n.label { l += &format!(" #{}", n.id.chars().take(60).collect::<String>()) }
        l += &format!(" ({:.0},{:.0})", x * w, y * h);
        if !n.enabled { l += " [không bấm được]" }
        l
    }).collect();
    if nodes.len() > MOST { out.push(format!("… còn {} phần tử", nodes.len() - MOST)) }
    out.join("\n")
}

/// Tìm phần tử theo số trong danh sách, chữ hiển thị hoặc mã.
fn find(nodes: &[Node], want: &str) -> Result<usize> {
    let want = want.trim();
    if let Ok(n) = want.trim_start_matches('#').parse::<usize>() && (1..=nodes.len()).contains(&n) { return Ok(n - 1) }
    let low = want.to_lowercase();
    let id = low.trim_start_matches('#');
    let pick = |f: &dyn Fn(&Node) -> bool| nodes.iter().enumerate().filter(|(_, n)| f(n)).map(|(i, _)| i).collect::<Vec<_>>();
    let mut hits = pick(&|n| n.label.to_lowercase() == low || !n.id.is_empty() && n.id.to_lowercase() == id);
    if hits.is_empty() { hits = pick(&|n| n.label.to_lowercase().contains(&low) || n.value.to_lowercase().contains(&low)) }
    // Chữ nằm trong nút thường hiện hai lần: nút và nhãn của nó.
    let press = |i: &usize| ["Button", "Cell", "Link", "TextField", "SecureTextField", "EditText", "Switch", "CheckBox", "Tab"].iter().any(|r| nodes[*i].role.contains(r));
    if hits.len() > 1 && hits.iter().filter(|i| press(i)).count() == 1 { hits.retain(press) }
    match hits[..] {
        [] => bail!("Không thấy \"{want}\" trên màn hình. Gọi simulator_screen để xem lại."),
        [i] => Ok(i),
        // Các khung lồng nhau ở cùng một chỗ là cùng một nút.
        _ if hits.iter().all(|i| { let (a, b) = (nodes[*i].center(), nodes[hits[0]].center()); (a.0 - b.0).abs() < 0.03 && (a.1 - b.1).abs() < 0.02 }) => Ok(hits[0]),
        _ => bail!("Có {} phần tử khớp \"{want}\": số {}. Hãy dùng số.", hits.len(), hits.iter().take(8).map(|i| (i + 1).to_string()).collect::<Vec<_>>().join(", ")),
    }
}

impl Turn<'_> {
    fn ask(&self, mut v: Value) -> Result<Value> {
        v["root"] = json!(self.root);
        ask_ide(self.dir, &v)
    }

    /// Hiện việc Claude đang làm trong tab Simulator. IDE bận thì bỏ qua.
    fn step(&self, verb: &str, what: &str, at: Option<(f64, f64)>) {
        let turn = self.s.live.as_ref().map(Live::turn);
        let _ = self.ask(json!({"op": "sim_step", "verb": verb, "what": what, "at": at, "turn": turn}));
    }

    /// Nối vào máy ảo đang mở trong tab của dự án.
    fn ready(&mut self) -> Result<()> {
        let v = self.ask(json!({"op": "sim"}))?;
        let d: Device = serde_json::from_value(v["device"].clone()).ok().filter(|_| v["state"] == "ready").context("Chưa có simulator nào đang mở. Gọi simulator_open trước.")?;
        if self.s.live.as_ref().is_none_or(|l| l.device.id != d.id) {
            self.s.live = Some(Live::connect(self.dir, &d, None)?);
            (self.s.nodes, self.s.app) = (vec![], None);
        }
        self.live().set_turn(v["turn"].as_u64().unwrap_or(0) as u8);
        Ok(())
    }

    fn live(&self) -> &Live {
        self.s.live.as_ref().expect("đã gọi ready")
    }

    fn read(&mut self) -> Result<()> {
        let at = self.live().frames();
        self.s.nodes = self.live().nodes()?;
        (self.s.at, self.s.seen) = (at, Some(Instant::now()));
        Ok(())
    }

    /// Danh sách phần tử trên màn hình sau khi nó đứng yên.
    fn look(&mut self) -> String {
        // Android tự đợi màn hình yên khi đọc giao diện, và con trỏ nhấp nháy khiến nó không bao giờ yên hẳn.
        let (quiet, most) = if self.live().device.kind == Kind::Ios { (350, 4000) } else { (150, 1200) };
        self.live().settle(Duration::from_millis(quiet), Duration::from_millis(most));
        let mut out = String::new();
        if let Some(app) = self.s.app.clone() && self.live().running(&app).is_ok_and(|on| !on) {
            out = format!("CHÚ Ý: {app} không còn chạy, có thể vừa văng. Dùng simulator_log để xem lý do.\n");
            self.s.app = None;
        }
        let (w, h) = view(self.live());
        match self.read() {
            Ok(()) => out += &format!("Màn hình {w:.0}×{h:.0}:\n{}", lines(&self.s.nodes, (w, h))),
            Err(e) => { out += &format!("{e:#}"); self.s.nodes.clear() }
        }
        out
    }

    fn picture(&self) -> Result<Value> {
        let img = self.live().picture(LONG)?;
        let mut b = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, 82).encode_image(&img)?;
        Ok(json!({"type": "image", "mimeType": "image/jpeg", "data": base64::engine::general_purpose::STANDARD.encode(b)}))
    }

    /// Điểm cần chạm và tên để kể lại: từ `target`, hoặc từ `x`, `y` theo ảnh.
    fn aim(&mut self, a: &Value, target: &str, x: &str, y: &str) -> Result<((f64, f64), String)> {
        if let Some(t) = a[target].as_str().map(str::to_string).or_else(|| a[target].as_u64().map(|n| n.to_string())).filter(|s| !s.trim().is_empty()) {
            // Tìm theo chữ thì xem lại màn hình trước, vì nó có thể vừa đổi.
            let at = self.live().frames();
            // Android đọc một lần mất hai giây: danh sách vừa xem xong mà có đúng phần tử đó thì dùng luôn.
            let fresh = at == self.s.at || self.live().device.kind == Kind::Android && self.s.seen.is_some_and(|t| t.elapsed() < Duration::from_secs(8)) && find(&self.s.nodes, &t).is_ok();
            if self.s.nodes.is_empty() || !fresh && t.trim().parse::<usize>().is_err() { self.read()? }
            let i = find(&self.s.nodes, &t)?;
            let n = self.s.nodes[i].clone();
            let name = [&n.label, &n.id, &n.role].into_iter().find(|s| !s.is_empty()).cloned().unwrap_or_default();
            let name = format!("“{}”", name.chars().take(60).collect::<String>());
            let p = self.live().reach(&self.s.nodes, i).with_context(|| format!("{name} đang bị che (thanh điều hướng, bàn phím hoặc bảng nổi). Cuộn cho nó ra giữa màn hình hoặc đóng thứ đang che rồi thử lại."))?;
            return Ok((p, name));
        }
        let (w, h) = view(self.live());
        let (px, py) = (a[x].as_f64().with_context(|| format!("Thiếu {target}, hoặc {x} và {y}"))?, a[y].as_f64().with_context(|| format!("Thiếu {y}"))?);
        ensure!((0. ..=w).contains(&px) && (0. ..=h).contains(&py), "Điểm ({px}, {py}) nằm ngoài màn hình {w:.0}×{h:.0}");
        Ok(((px / w, py / h), format!("({px:.0}, {py:.0})")))
    }

    fn open(&mut self, a: &Value) -> Result<String> {
        let end = Instant::now() + Duration::from_secs(360);
        let mut first = true;
        loop {
            let v = self.ask(json!({"op": "sim", "open": first, "want": a["platform"]}))?;
            first = false;
            match v["state"].as_str() {
                Some("ready") => break,
                Some("starting") if Instant::now() < end => std::thread::sleep(Duration::from_millis(700)),
                Some("starting") => bail!("Simulator bật quá lâu. Xem tab Simulator trong Esu IDE."),
                _ => bail!("{}", v["note"].as_str().unwrap_or("Chưa mở được simulator")),
            }
        }
        self.ready()?;
        let d = self.live().device.clone();
        let look = self.look();
        Ok(format!("Đang mở {} ({}), mã {}.\n{look}", d.name, d.os, if d.kind == Kind::Ios { d.id } else { "dùng adb devices để xem".into() }))
    }

    fn app(&mut self, a: &Value) -> Result<String> {
        self.ready()?;
        let id = || a["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let last = self.s.app.clone();
        let need = || id().or(last).context("Thiếu id của app");
        Ok(match a["action"].as_str().unwrap_or("") {
            "install" => {
                let p = PathBuf::from(a["path"].as_str().context("Thiếu path")?);
                let p = if p.is_absolute() { p } else { self.root.join(p) };
                self.step("install", &p.file_name().unwrap_or_default().to_string_lossy(), None);
                let id = self.live().install(&p)?;
                format!("Đã cài {id}. Mở bằng action launch.")
            }
            "launch" => {
                let id = need()?;
                self.step("launch", &id, None);
                self.live().launch(&id)?;
                self.s.app = Some(id.clone());
                std::thread::sleep(Duration::from_millis(600));
                format!("Đã mở {id}.\n{}", self.look())
            }
            "stop" => { let id = need()?; self.step("stop", &id, None); self.live().terminate(&id)?; self.s.app = None; format!("Đã đóng {id}") }
            "uninstall" => { let id = id().context("Thiếu id của app")?; self.step("uninstall", &id, None); self.live().uninstall(&id)?; self.s.app = None; format!("Đã gỡ {id} và dữ liệu của nó") }
            "list" => { let all = self.live().apps()?; if all.is_empty() { "Chưa cài app nào".into() } else { all.iter().map(|a| format!("{} ({})", a.id, a.name)).collect::<Vec<_>>().join("\n") } }
            "open_url" => {
                let url = a["url"].as_str().context("Thiếu url")?;
                self.step("url", url, None);
                self.live().open_url(url)?;
                std::thread::sleep(Duration::from_millis(800));
                format!("Đã mở {url}.\n{}", self.look())
            }
            x => bail!("Không có action \"{x}\""),
        })
    }

    fn act(&mut self, a: &Value) -> Result<String> {
        self.ready()?;
        let tap = Duration::from_millis(60);
        let done = match a["action"].as_str().unwrap_or("") {
            "tap" => { let (p, n) = self.aim(a, "target", "x", "y")?; self.step("tap", &n, Some(p)); self.live().tap(p, tap); format!("Đã chạm {n}.") }
            "double_tap" => { let (p, n) = self.aim(a, "target", "x", "y")?; self.step("double_tap", &n, Some(p)); self.live().tap(p, tap); std::thread::sleep(Duration::from_millis(90)); self.live().tap(p, tap); format!("Đã chạm hai lần {n}.") }
            "long_press" => { let (p, n) = self.aim(a, "target", "x", "y")?; self.step("long_press", &n, Some(p)); self.live().tap(p, Duration::from_millis(900)); format!("Đã giữ {n}.") }
            "swipe" => {
                let way = a["direction"].as_str().unwrap_or("");
                let (from, to) = if way.is_empty() { (self.aim(a, "from", "x", "y")?.0, self.aim(a, "to", "to_x", "to_y")?.0) } else {
                    // Vuốt trong một phần tử, hoặc giữa màn hình. Hướng là hướng ngón tay đi.
                    let (cx, cy) = if a["target"].is_null() { (0.5, 0.5) } else { self.aim(a, "target", "x", "y")?.0 };
                    let k = |v: f64| v.clamp(0.04, 0.96);
                    match way {
                        "up" => ((cx, k(cy + 0.22)), (cx, k(cy - 0.25))), "down" => ((cx, k(cy - 0.22)), (cx, k(cy + 0.25))),
                        "left" => ((k(cx + 0.38), cy), (k(cx - 0.4), cy)), "right" => ((k(cx - 0.38), cy), (k(cx + 0.4), cy)),
                        x => bail!("direction phải là up, down, left hoặc right, không phải \"{x}\""),
                    }
                };
                self.step("swipe", way, Some(from));
                self.live().swipe(from, to, Duration::from_millis(280));
                "Đã vuốt.".into()
            }
            "type" => {
                let text = a["text"].as_str().context("Thiếu text")?;
                if !a["target"].is_null() || !a["x"].is_null() {
                    let (p, _) = self.aim(a, "target", "x", "y")?;
                    self.live().tap(p, tap);
                    // Đợi bàn phím hiện lên.
                    self.live().settle(Duration::from_millis(300), Duration::from_secs(3));
                    if a["append"] != true { self.live().clear()?; std::thread::sleep(Duration::from_millis(80)) }
                }
                // Không kể lại nội dung: có thể là mật khẩu.
                self.step("type", "", None);
                self.live().type_text(text)?;
                if a["submit"] == true { std::thread::sleep(Duration::from_millis(400)); self.live().key(Key::Enter)? }
                "Đã gõ.".into()
            }
            "key" => {
                let name = a["key"].as_str().unwrap_or("");
                let k = match name { "home" => Key::Home, "back" => Key::Back, "recents" => Key::Recents, "lock" => Key::Lock, "enter" => Key::Enter, "delete" => Key::Delete, "tab" => Key::Tab, "escape" => Key::Escape, "left" => Key::Left, "right" => Key::Right, "up" => Key::Up, "down" => Key::Down, x => bail!("Không có phím \"{x}\"") };
                self.step("key", name, None);
                self.live().key(k)?;
                format!("Đã bấm phím {name}.")
            }
            "rotate" => { self.live().rotate()?; self.step("rotate", "", None); std::thread::sleep(Duration::from_millis(600)); "Đã xoay máy.".into() }
            "pinch_out" | "pinch_in" => {
                let ((cx, cy), n) = if a["target"].is_null() && a["x"].is_null() { ((0.5, 0.45), "giữa màn hình".into()) } else { self.aim(a, "target", "x", "y")? };
                let out = a["action"] == "pinch_out";
                self.step(if out { "pinch_out" } else { "pinch_in" }, "", Some((cx, cy)));
                for i in 0..=12 {
                    let k = f64::from(if out { i } else { 12 - i }) / 12. * 0.2 + 0.04;
                    let p = [(cx, (cy - k).max(0.02)), (cx, (cy + k).min(0.98))];
                    self.live().touch(if i == 0 { Phase::Down } else { Phase::Move }, &p);
                    std::thread::sleep(Duration::from_millis(22));
                    if i == 12 { self.live().touch(Phase::Up, &p) }
                }
                format!("Đã {} ở {n}.", if out { "phóng to" } else { "thu nhỏ" })
            }
            "wait" => { std::thread::sleep(Duration::from_secs_f64(a["seconds"].as_f64().unwrap_or(1.).clamp(0.1, 30.))); "Đã đợi.".into() }
            x => bail!("Không có action \"{x}\""),
        };
        std::thread::sleep(Duration::from_millis(120));
        Ok(format!("{done}\n{}", self.look()))
    }

    fn report(&mut self, a: &Value) -> Result<String> {
        let flows = a["flows"].as_array().filter(|f| !f.is_empty()).context("Thiếu flows")?;
        for f in flows { ensure!(f["name"].is_string() && ["pass", "fail", "skip"].iter().any(|r| f["result"] == *r), "Mỗi luồng cần name và result là pass, fail hoặc skip") }
        self.ask(json!({"op": "sim_report", "summary": a["summary"], "flows": flows}))?;
        Ok("Đã đưa kết quả lên tab Simulator.".into())
    }
}

impl Extra for Tools {
    fn tools(&self) -> Vec<Value> {
        let tool = |name: &str, about: &str, props: Value, need: &[&str], read: bool| json!({"name": name, "description": about, "inputSchema": {"type": "object", "properties": props, "required": need}, "annotations": {"readOnlyHint": read, "destructiveHint": false, "openWorldHint": false}});
        let s = |d: &str| json!({"type": "string", "description": d});
        let n = json!({"type": "number"});
        vec![
            tool("simulator_open", "Mở tab Simulator trong Esu IDE và bật một máy ảo iOS hoặc Android, rồi trả về các phần tử trên màn hình. Gọi trước các công cụ simulator_ khác. Nếu máy thiếu simulator, IDE hiện bảng để người dùng tải: hãy báo họ thay vì tự cài.", json!({"platform": {"type": "string", "enum": ["ios", "android"], "description": "Bỏ trống để dùng máy đang mở"}}), &[], false),
            tool("simulator_app", "Quản lý app trong simulator: install (.app build cho iOS Simulator, hoặc .apk), launch, stop, uninstall, list, open_url (link web hoặc deep link). launch luôn mở lại app từ đầu.", json!({"action": {"type": "string", "enum": ["install", "launch", "stop", "uninstall", "list", "open_url"]}, "path": s("Đường dẫn .app hoặc .apk, cho install"), "id": s("Mã app, vd. com.cong-ty.app. Bỏ trống để dùng app vừa mở"), "url": s("Cho open_url")}), &["action"], false),
            tool("simulator_screen", "Xem màn hình simulator. Mặc định trả về danh sách phần tử có đánh số. Đặt image=true để nhận thêm ảnh khi cần xem bố cục, màu sắc, hoặc khi danh sách thiếu, vd. nội dung trong WebView, game, bản đồ, bàn phím hoặc bảng của hệ thống Android. Chạm mà màn hình không đổi thì cũng nên xem ảnh.", json!({"image": {"type": "boolean"}}), &[], true),
            tool("simulator_act", "Thao tác trên màn hình simulator rồi trả về màn hình mới. target là số trong danh sách gần nhất, chữ hiển thị, hoặc mã phần tử; không có target thì dùng x, y theo ảnh của simulator_screen. swipe dùng direction (hướng ngón tay đi: up để cuộn xuống), hoặc x, y, to_x, to_y. type thay toàn bộ chữ trong target (append=true để gõ nối thêm); không có target thì gõ vào ô đang được chọn.", json!({
                "action": {"type": "string", "enum": ["tap", "double_tap", "long_press", "swipe", "type", "key", "rotate", "pinch_out", "pinch_in", "wait"]},
                "target": s("Số, chữ hoặc mã phần tử"), "x": n, "y": n, "to_x": n, "to_y": n,
                "direction": {"type": "string", "enum": ["up", "down", "left", "right"]}, "text": s("Cho type"), "append": {"type": "boolean"}, "submit": {"type": "boolean", "description": "Bấm Enter sau khi gõ"},
                "key": {"type": "string", "enum": ["home", "back", "recents", "lock", "enter", "delete", "tab", "escape", "left", "right", "up", "down"]}, "seconds": {"type": "number", "description": "Cho wait"},
            }), &["action"], false),
            tool("simulator_log", "Nhật ký gần đây của app trong simulator, gồm chữ app tự in ra và lỗi lúc văng. Trên iOS, chữ tự in chỉ có khi app được mở bằng simulator_app.", json!({"id": s("Mã app. Bỏ trống để dùng app vừa mở"), "lines": {"type": "integer", "description": "Mặc định 80"}}), &[], true),
            tool("simulator_report", "Đưa kết quả chạy thử lên tab Simulator khi đã thử xong. Chỉ ghi pass cho luồng đã thực sự chạy hết và thấy đúng kết quả; không chạy được thì ghi skip kèm lý do.", json!({
                "summary": s("Một hai câu tóm tắt"),
                "flows": {"type": "array", "items": {"type": "object", "properties": {"name": s("Tên luồng, vd. Đăng nhập"), "result": {"type": "string", "enum": ["pass", "fail", "skip"]}, "steps": {"type": "array", "items": {"type": "string"}, "description": "Các bước đã làm"}, "note": s("Điều sai hoặc cần chú ý")}, "required": ["name", "result"]}},
            }), &["summary", "flows"], false),
        ]
    }

    fn call(&self, dir: &Path, root: &Path, name: &str, a: &Value) -> Option<Result<Vec<Value>>> {
        let mut t = Turn { dir, root, s: self.state.lock().unwrap_or_else(|e| e.into_inner()) };
        let text = |s: Result<String>| s.map(|s| vec![json!({"type": "text", "text": s})]);
        let out = match name {
            "simulator_open" => text(t.open(a)),
            "simulator_app" => text(t.app(a)),
            "simulator_act" => text(t.act(a)),
            "simulator_report" => text(t.report(a)),
            "simulator_screen" => t.ready().and_then(|_| {
                let mut v = vec![json!({"type": "text", "text": t.look()})];
                if a["image"] == true { v.push(t.picture()?) }
                Ok(v)
            }),
            "simulator_log" => text(t.ready().and_then(|_| {
                let id = a["id"].as_str().filter(|s| !s.is_empty()).map(str::to_string).or(t.s.app.clone()).context("Thiếu id của app")?;
                let s = t.live().log(&id, a["lines"].as_u64().unwrap_or(80).clamp(1, 500) as usize)?;
                Ok(if s.is_empty() { "Chưa có dòng nhật ký nào".into() } else { s.chars().take(30_000).collect() })
            })),
            _ => return None,
        };
        // Máy ảo bị tắt giữa chừng: lần sau nối lại từ đầu.
        if out.is_err() && t.s.live.as_ref().is_some_and(|l| l.frames() == 0) { t.s.live = None }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_claude_means() {
        let n = |role: &str, label: &str, id: &str, y: f64| Node { role: role.into(), label: label.into(), id: id.into(), enabled: true, at: (0.1, y, 0.2, 0.05), ..Node::default() };
        let v = [n("Button", "Đăng nhập", "login", 0.1), n("StaticText", "Đăng nhập", "", 0.1), n("Button", "Xoá", "a", 0.3), n("Button", "Xoá", "b", 0.6), n("StaticText", "Đăng nhập bằng email", "", 0.8)];
        assert_eq!([find(&v, "đăng nhập").unwrap(), find(&v, "#login").unwrap(), find(&v, "4").unwrap(), find(&v, "bằng email").unwrap()], [0, 0, 3, 4]);
        assert!(find(&v, "Xoá").unwrap_err().to_string().contains("3, 4"));
        assert!(find(&v, "không có").is_err());
        assert_eq!(lines(&v[..1], (460., 1000.)), "1 Button \"Đăng nhập\" #login (92,125)");
    }
}
