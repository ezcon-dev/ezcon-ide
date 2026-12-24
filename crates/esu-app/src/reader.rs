//! Khung đọc tài liệu: Markdown, LaTeX, PDF, Word, bảng tính…
//! `esu-doc` chuyển định dạng ở luồng nền, ở đây chỉ vẽ.
use crate::app::Esu;
use crate::i18n::{message, t, tr};
use crate::ui::*;
use esu_doc::{Body, Doc, Kind, figure, pdf, sheet, unescape};
use gpui_kit::assets::IconName as I;
use gpui_kit::component::input::{Copy, EditorState, InputEvent};
use gpui_kit::component::table::{Column, ColumnSort, DataTable, TableDelegate, TableState};
use gpui_kit::component::text::{FrontmatterPlugin, InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext, MarkdownPlugin, TextView, TextViewState, TextViewStyle, markdown_ast::Node};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, SystemTime};

/// Bề ngang dễ đọc của một cột chữ.
const COLUMN: f32 = 860.;
/// Chờ ngừng gõ rồi mới dựng lại bản đọc.
const PAUSE: Duration = Duration::from_millis(200);
/// Số trang PDF giữ trong RAM ở mỗi phía của trang đang xem.
const NEAR: usize = 4;
const PICTURES: [&str; 12] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "ico", "tif", "tiff", "ppm", "pgm"];

fn format(bytes: &[u8]) -> ImageFormat {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => ImageFormat::Png,
        [0xff, 0xd8, ..] => ImageFormat::Jpeg,
        [b'G', b'I', b'F', ..] => ImageFormat::Gif,
        [b'R', b'I', b'F', b'F', ..] => ImageFormat::Webp,
        [b'B', b'M', ..] => ImageFormat::Bmp,
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => ImageFormat::Tiff,
        _ => ImageFormat::Svg,
    }
}

// ---- Ảnh, công thức và sơ đồ ----

#[derive(Clone)]
enum Picture {
    File(Arc<Path>, Option<SystemTime>),
    Inner(Arc<Image>),
    Missing,
}

impl Picture {
    fn source(&self) -> ImageSource {
        match self {
            Self::File(p, _) => p.clone().into(),
            Self::Inner(i) => i.clone().into(),
            Self::Missing => ImageSource::Custom(Arc::new(|_, _| Some(Err(ImageCacheError::Asset("missing".into()))))),
        }
    }
}

/// Ảnh của một tài liệu, tìm theo địa chỉ viết trong tài liệu.
struct Pictures {
    dir: PathBuf,
    inner: HashMap<String, Arc<Image>>,
    found: Mutex<HashMap<SharedUri, Picture>>,
}

impl Pictures {
    fn new(dir: PathBuf, images: HashMap<String, Vec<u8>>) -> Self {
        Self { dir, inner: images.into_iter().map(|(k, b)| (k, Arc::new(Image::from_bytes(format(&b), b)))).collect(), found: Mutex::default() }
    }

    fn get(&self, uri: &SharedUri) -> ImageSource {
        self.found.lock().unwrap().entry(uri.clone()).or_insert_with(|| self.find(uri.as_ref())).source()
    }

    fn find(&self, uri: &str) -> Picture {
        if let Some(i) = self.inner.get(uri) { return Picture::Inner(i.clone()) }
        if let Some(b) = esu_doc::data_url(uri) { return Picture::Inner(Arc::new(Image::from_bytes(format(&b), b))) }
        // Không tải ảnh từ mạng: mở một file không được báo cho máy chủ lạ biết.
        if uri.contains("://") && !uri.starts_with("file://") { return Picture::Missing }
        let name = uri.trim_start_matches("file://").split(['?', '#']).next().unwrap_or("");
        let ok = |p: &PathBuf| p.extension().and_then(|e| e.to_str()).is_some_and(|e| PICTURES.contains(&e.to_lowercase().as_str())) && p.metadata().is_ok_and(|m| m.is_file() && m.len() < 64 << 20);
        match [self.dir.join(name), self.dir.join(unescape(name))].into_iter().find(ok) {
            Some(p) => { let m = p.metadata().and_then(|m| m.modified()).ok(); Picture::File(p.into(), m) }
            None => Picture::Missing,
        }
    }

    /// Bỏ khỏi bộ nhớ đệm của GPUI. `all` là khi đóng; còn lại chỉ bỏ ảnh đã đổi trên đĩa.
    fn forget(&self, all: bool, cx: &mut App) {
        self.found.lock().unwrap().retain(|_, p| {
            let stale = match p { Picture::File(f, m) => f.metadata().and_then(|x| x.modified()).ok() != *m, Picture::Missing => true, Picture::Inner(_) => false };
            if all || stale { p.source().remove_asset(cx) }
            !all && !stale
        });
        if all { for i in self.inner.values() { i.clone().remove_asset(cx) } }
    }
}

#[derive(Clone)]
struct Drawn {
    image: Arc<Image>,
    width: f32,
    above: f32,
    below: f32,
}

/// Công thức và sơ đồ đã dựng, để gõ một chữ không phải dựng lại cả tài liệu.
#[derive(Default)]
struct Figures(Mutex<HashMap<(u8, String), Option<Drawn>>>);

impl Figures {
    fn get(&self, kind: u8, source: &str, draw: impl FnOnce() -> Option<Drawn>) -> Option<Drawn> {
        let key = (kind, source.to_string());
        if let Some(d) = self.0.lock().unwrap().get(&key) { return d.clone() }
        let d = draw();
        self.0.lock().unwrap().insert(key, d.clone());
        d
    }

    fn math(&self, tex: &str, block: bool, ink: u32) -> Option<Drawn> {
        self.get(u8::from(block), tex, || {
            let f = figure::math(tex, block, ink).ok()?;
            Some(Drawn { image: Arc::new(Image::from_bytes(ImageFormat::Svg, f.svg.into_bytes())), width: f.width, above: f.above, below: f.below })
        })
    }

    fn clear(&self, cx: &mut App) {
        for (_, d) in self.0.lock().unwrap().drain() { if let Some(d) = d { d.image.remove_asset(cx) } }
    }
}

struct Inline {
    figures: Arc<Figures>,
    ink: u32,
    /// Markdown viết tay: `$5 và $10` là tiền, không phải công thức.
    strict: bool,
}

impl MarkdownPlugin for Inline {
    fn name(&self) -> &str { "math" }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::InlineMath(m) = node else { return None };
        if self.strict {
            let end = node.position()?.end.offset;
            let inner = cx.node_source(node)?.trim_matches('$');
            if inner.starts_with(char::is_whitespace) || inner.ends_with(char::is_whitespace) || cx.source().get(end..)?.starts_with(|c: char| c.is_ascii_digit()) { return None }
        }
        let d = self.figures.math(&m.value, false, self.ink)?;
        Some(MarkdownNode::new("math", d).text(m.value.clone()).markdown(cx.node_source(node).unwrap_or("").to_string()))
    }

    fn render_inline(&self, node: &MarkdownNode, cx: &InlineRenderContext, _: &mut Window, _: &mut App) -> Option<InlineElement> {
        let d = node.data::<Drawn>()?;
        let em = cx.font_size() * 1.08;
        Some(InlineElement::new(img(d.image.clone()).w(em * d.width).h(em * (d.above + d.below))).with_baseline(em * d.above))
    }
}

/// Công thức đứng riêng và sơ đồ Mermaid.
struct Block {
    figures: Arc<Figures>,
    ink: u32,
    dark: bool,
}

impl MarkdownPlugin for Block {
    fn is_block(&self) -> bool { true }

    fn name(&self) -> &str { "figure" }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let (source, d) = match node {
            Node::Math(m) => (&m.value, self.figures.math(&m.value, true, self.ink)?),
            Node::Code(c) if c.lang.as_deref() == Some("math") => (&c.value, self.figures.math(&c.value, true, self.ink)?),
            Node::Code(c) if c.lang.as_deref() == Some("mermaid") => (&c.value, self.figures.get(2, &c.value, || {
                let svg = figure::mermaid(&c.value, self.dark).ok()?;
                let (w, h) = figure::size(&svg)?;
                // `above` bằng 0 là đánh dấu kích thước tính bằng điểm ảnh.
                Some(Drawn { image: Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())), width: w, above: 0., below: h })
            })?),
            _ => return None,
        };
        Some(MarkdownNode::new("figure", d).text(source.clone()).markdown(cx.node_source(node).unwrap_or("").to_string()))
    }

    fn render(&self, node: &MarkdownNode, _: &mut Window, _: &mut App) -> impl IntoElement {
        let row = div().id(("figure", node.source_range().map_or(0, |r| r.start))).w_full().py(px(6.)).overflow_x_scroll().flex();
        let Some(d) = node.data::<Drawn>() else { return row };
        if d.above == 0. {
            // Sơ đồ co theo cột, nhưng không quá nửa cỡ để chữ còn đọc được.
            return row.child(img(d.image.clone()).flex_none().mx_auto().w(px(d.width)).max_w_full().min_w(px(d.width / 2.)).aspect_ratio(d.width / d.below));
        }
        let em = 16.;
        // `mx_auto` căn giữa mà vẫn cuộn được từ đầu khi hình rộng hơn cột.
        row.child(img(d.image.clone()).flex_none().mx_auto().w(px(em * d.width)).h(px(em * (d.above + d.below))))
    }
}

// ---- Bảng ----

struct Grid {
    table: Arc<sheet::Table>,
    columns: Vec<Column>,
    order: Vec<u32>,
}

impl Grid {
    fn new(table: Arc<sheet::Table>, sortable: bool) -> Self {
        let sample = &table.rows[..table.rows.len().min(200)];
        let mut columns = vec![Column::new("#", "").width(px(24. + 8. * table.rows.len().to_string().len() as f32)).text_right().resizable(false).movable(false).selectable(false).fixed_left()];
        columns.extend(table.head.iter().enumerate().map(|(i, h)| {
            let cells = || sample.iter().filter_map(|r| r.get(i)).filter(|c| !c.is_empty());
            let wide = cells().map(|c| c.lines().next().unwrap_or("").chars().take(60).count()).max().unwrap_or(0).max(h.chars().count() + 2);
            let col = Column::new(i.to_string(), h.replace('\n', " ")).width(px((wide as f32 * 7.6 + 24.).clamp(64., 380.))).movable(false);
            let col = if cells().next().is_some() && cells().all(|c| number(c).is_some()) { col.text_right() } else { col };
            if sortable { col.sortable() } else { col }
        }));
        Self { order: (0..table.rows.len() as u32).collect(), table, columns }
    }

    fn cell(&self, row: usize, col: usize) -> &str {
        self.order.get(row).and_then(|r| self.table.rows.get(*r as usize)?.get(col.checked_sub(1)?)).map_or("", String::as_str)
    }
}

fn number(s: &str) -> Option<f64> {
    s.trim().trim_end_matches('%').replace(',', "").parse().ok().filter(|n: &f64| n.is_finite())
}

impl TableDelegate for Grid {
    fn columns_count(&self, _: &App) -> usize { self.columns.len() }

    fn rows_count(&self, _: &App) -> usize { self.order.len() }

    fn column(&self, i: usize, _: &App) -> Column { self.columns[i].clone() }

    fn perform_sort(&mut self, col: usize, sort: ColumnSort, _: &mut Window, cx: &mut Context<TableState<Self>>) {
        let get = |r: &u32| self.table.rows[*r as usize].get(col.wrapping_sub(1)).map_or("", String::as_str);
        self.order.sort_unstable();
        if sort != ColumnSort::Default {
            // Số đứng trước chữ, ô trống luôn ở cuối.
            self.order.sort_by(|a, b| {
                let (a, b) = (get(a), get(b));
                let by = match (number(a), number(b)) { (Some(x), Some(y)) => x.total_cmp(&y), (Some(_), None) => std::cmp::Ordering::Less, (None, Some(_)) => std::cmp::Ordering::Greater, _ => a.to_lowercase().cmp(&b.to_lowercase()) };
                a.is_empty().cmp(&b.is_empty()).then(if sort == ColumnSort::Descending { by.reverse() } else { by })
            });
        }
        cx.notify();
    }

    fn render_td(&mut self, row: usize, col: usize, _: &mut Window, _: &mut Context<TableState<Self>>) -> impl IntoElement {
        if col == 0 { return div().w_full().text_size(px(11.)).text_color(c(MUT)).child(self.order.get(row).map_or(0, |r| r + 1).to_string()) }
        div().w_full().truncate().child(self.cell(row, col).replace(['\n', '\r'], " "))
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        Some(self.cell(row, col).to_string().into())
    }
}

// ---- PDF ----

struct Pages {
    sizes: Vec<(f32, f32)>,
    list: ListState,
    wants: mpsc::Sender<Vec<(usize, u32)>>,
    /// Trang → chiều ngang đã dựng và ảnh.
    ready: HashMap<usize, (u32, Arc<RenderImage>)>,
    /// Trang vừa được vẽ mà chưa có ảnh vừa cỡ.
    need: BTreeSet<usize>,
    zoom: f32,
    width: u32,
}

enum Show {
    Empty,
    Failed(String),
    Text { state: Entity<TextViewState>, pictures: Arc<Pictures>, html: bool },
    Tables { all: Vec<Arc<sheet::Table>>, at: usize, state: Entity<TableState<Grid>> },
    Picture { image: Arc<Image>, size: Option<(f32, f32)> },
    Pdf(Pages),
}

pub struct Reader {
    esu: WeakEntity<Esu>,
    pub path: PathBuf,
    pub kind: Kind,
    /// Nguồn chữ, khi là file đang mở trong editor.
    editor: Option<Entity<EditorState>>,
    pub focus: FocusHandle,
    show: Show,
    notes: Vec<String>,
    /// Nội dung đã đổi từ lần dựng trước. Chỉ dựng lại khi khung đọc đang hiện.
    stale: bool,
    work: Option<Task<()>>,
    figures: Arc<Figures>,
    look: Option<(u32, bool, MarkdownExtensions)>,
    width: Pixels,
    _keep: Vec<Subscription>,
}

impl Reader {
    pub fn new(esu: WeakEntity<Esu>, path: PathBuf, kind: Kind, editor: Option<Entity<EditorState>>, cx: &mut Context<Self>) -> Self {
        let mut keep = vec![cx.on_release(|this, cx| {
            let last = std::mem::replace(&mut this.show, Show::Empty);
            this.drop_show(last, cx);
            this.figures.clear(cx);
        })];
        if let Some(e) = &editor {
            keep.push(cx.subscribe(e, |this, _, e: &InputEvent, cx| if let InputEvent::Change = e { this.touch(cx) }));
        }
        Self { esu, path, kind, editor, focus: cx.focus_handle(), show: Show::Empty, notes: vec![], stale: true, work: None, figures: Arc::default(), look: None, width: px(0.), _keep: keep }
    }

    /// Nội dung vừa đổi, trong editor hoặc trên đĩa.
    pub fn touch(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        cx.notify();
    }

    fn drop_show(&self, s: Show, cx: &mut App) {
        match s {
            Show::Text { pictures, .. } => pictures.forget(true, cx),
            Show::Picture { image, .. } => image.remove_asset(cx),
            Show::Pdf(p) => for (_, (_, i)) in p.ready { cx.drop_image(i, None) },
            _ => {}
        }
    }

    fn put(&mut self, s: Show, cx: &mut Context<Self>) {
        let old = std::mem::replace(&mut self.show, s);
        self.drop_show(old, cx);
        cx.notify();
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stale = false;
        let (kind, path) = (self.kind, self.path.clone());
        if kind == Kind::Pdf { return self.open_pdf(cx) }
        // Lần đầu dựng ngay, các lần sau chờ ngừng gõ.
        let wait = if matches!(self.show, Show::Empty) || self.editor.is_none() { Duration::ZERO } else { PAUSE };
        let editor = self.editor.clone();
        self.work = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(wait).await;
            let Ok(text) = cx.update(|_, cx| editor.map(|e| e.read(cx).text().clone())) else { return };
            let doc = cx.background_executor().spawn(async move {
                // Tài liệu là dữ liệu lạ: thư viện lỗi thì báo, không làm sập IDE.
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match text {
                    Some(t) => esu_doc::text(kind, &t.to_string(), &path),
                    None => esu_doc::file(kind, &path),
                })).unwrap_or_else(|_| Err(anyhow::anyhow!("Không đọc được tài liệu này")))
            }).await;
            let _ = this.update_in(cx, |this, window, cx| match doc {
                Ok(d) => this.display(d, window, cx),
                Err(e) => this.put(Show::Failed(message(&format!("{e:#}"))), cx),
            });
        }));
    }

    fn display(&mut self, doc: Doc, window: &mut Window, cx: &mut Context<Self>) {
        self.notes = doc.notes.iter().map(|n| message(n)).collect();
        let dir = self.path.parent().unwrap_or(Path::new("")).to_path_buf();
        match doc.body {
            Body::Markdown(s) | Body::Html(s) if s.trim().is_empty() => self.put(Show::Failed(t("Tài liệu chưa có nội dung.").into()), cx),
            Body::Markdown(s) => self.text(s, Pictures::new(dir, doc.images), false, cx),
            Body::Html(s) => self.text(s, Pictures::new(dir, doc.images), true, cx),
            Body::Tables(all) => {
                let mut all: Vec<_> = all;
                if self.kind == Kind::Archive { for t in &mut all { for h in &mut t.head { *h = message(h) } } }
                let all: Vec<_> = all.into_iter().map(Arc::new).collect();
                let at = if let Show::Tables { at, .. } = &self.show { *at } else { 0 };
                self.sheet(all, at, window, cx);
            }
            Body::Svg(s) => {
                let (s, size) = figure::enlarge(&s, 1024.).map_or((s, None), |x| (x.0, Some(x.1)));
                self.put(Show::Picture { image: Arc::new(Image::from_bytes(ImageFormat::Svg, s.into_bytes())), size }, cx);
            }
        }
    }

    fn text(&mut self, s: String, pictures: Pictures, html: bool, cx: &mut Context<Self>) {
        if s.contains("](http") && s.contains("![") || s.contains("<img") && s.contains("src=\"http") { self.notes.push(t("Ảnh từ mạng không được tải.").into()) }
        // Giữ khung cũ khi chỉ đổi nội dung, để không mất chỗ đang đọc.
        if let Show::Text { state, pictures: old, html: was } = &mut self.show && *was == html {
            state.update(cx, |x, cx| x.set_text(&s, cx));
            let old = std::mem::replace(old, Arc::new(pictures));
            old.forget(false, cx);
            let now: BTreeSet<_> = if let Show::Text { pictures, .. } = &self.show { pictures.inner.values().map(|i| i.id()).collect() } else { BTreeSet::new() };
            for i in old.inner.values().filter(|i| !now.contains(&i.id())) { i.clone().remove_asset(cx) }
            return cx.notify();
        }
        let state = cx.new(|cx| if html { TextViewState::html(&s, cx) } else { TextViewState::markdown(&s, cx) });
        self.put(Show::Text { state, pictures: Arc::new(pictures), html }, cx);
    }

    fn sheet(&mut self, all: Vec<Arc<sheet::Table>>, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let at = at.min(all.len().saturating_sub(1));
        let Some(table) = all.get(at).filter(|t| !t.head.is_empty() || all.len() > 1) else { return self.put(Show::Failed(t("Bảng trống.").into()), cx) };
        let grid = Grid::new(table.clone(), self.kind != Kind::Sheet);
        let state = cx.new(|cx| TableState::new(grid, window, cx).cell_selectable(true).col_movable(false).col_resizable(true));
        self.put(Show::Tables { all, at, state }, cx);
    }

    fn open_pdf(&mut self, cx: &mut Context<Self>) {
        let (tx, rx) = async_channel::unbounded();
        let (wants, asked) = mpsc::channel();
        let path = self.path.clone();
        std::thread::spawn(move || match esu_doc::load(&path) {
            Ok(b) => pdf::serve(b, asked, |e| { let _ = tx.send_blocking(e); }),
            Err(e) => { let _ = tx.send_blocking(pdf::Event::Failed(format!("{e:#}"))); }
        });
        let mut wants = Some(wants);
        self.work = Some(cx.spawn(async move |this, cx| {
            while let Ok(e) = rx.recv().await {
                let ok = this.update(cx, |this, cx| {
                    match e {
                        pdf::Event::Opened(sizes) => {
                            let Some(wants) = wants.take() else { return };
                            let list = ListState::new(sizes.len(), ListAlignment::Top, px(400.));
                            let (mut zoom, mut width) = (1., 0);
                            // File vừa được dựng lại, vd. sau khi biên dịch LaTeX: giữ trang đang xem.
                            if let Show::Pdf(old) = &this.show { list.scroll_to(old.list.logical_scroll_top()); (zoom, width) = (old.zoom, old.width) }
                            this.notes.clear();
                            this.put(Show::Pdf(Pages { sizes, list, wants, ready: HashMap::new(), need: BTreeSet::new(), zoom, width }), cx);
                        }
                        pdf::Event::Page(p) => this.page(p, cx),
                        // Trình biên dịch có thể đang ghi dở: giữ bản đang xem.
                        pdf::Event::Failed(e) => if let Show::Pdf(_) = this.show { this.notes = vec![message(&e)]; cx.notify() } else { this.put(Show::Failed(message(&e)), cx) },
                    }
                });
                if ok.is_err() { return }
            }
        }));
    }

    fn page(&mut self, page: pdf::Page, cx: &mut Context<Self>) {
        let Show::Pdf(p) = &mut self.show else { return };
        let Some(b) = image::RgbaImage::from_raw(page.width, page.height, page.pixels) else { return };
        let old = p.ready.insert(page.index, (page.width, Arc::new(RenderImage::new(vec![image::Frame::new(b)]))));
        let top = p.list.logical_scroll_top().item_ix;
        let far: Vec<_> = p.ready.keys().copied().filter(|i| i.abs_diff(top) > NEAR).collect();
        for (_, i) in far.into_iter().filter_map(|i| p.ready.remove(&i)).chain(old) { cx.drop_image(i, None) }
        cx.notify();
    }

    /// Xin dựng các trang vừa vẽ mà còn thiếu, gần trang đang xem trước.
    fn ask(&mut self) {
        let Show::Pdf(p) = &mut self.show else { return };
        let top = p.list.logical_scroll_top().item_ix;
        let mut need: Vec<_> = std::mem::take(&mut p.need).into_iter().map(|i| (i, p.width)).collect();
        need.sort_by_key(|x| x.0.abs_diff(top));
        if !need.is_empty() { let _ = p.wants.send(need); }
    }

    fn zoom(&mut self, by: f32, cx: &mut Context<Self>) {
        let Show::Pdf(p) = &mut self.show else { return };
        let old = p.zoom;
        p.zoom = if by == 0. { 1. } else { (p.zoom * by).clamp(0.4, 4.) };
        let at = p.list.logical_scroll_top();
        p.list.reset(p.sizes.len());
        p.list.scroll_to(ListOffset { item_ix: at.item_ix, offset_in_item: at.offset_in_item * (p.zoom / old) });
        cx.notify();
    }

    /// Cuộn tới tiêu đề mà `#ten-muc` trỏ tới.
    pub fn go(&mut self, anchor: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            for _ in 0..40 {
                let done = this.update(cx, |this, cx| {
                    let Show::Text { state, html: false, .. } = &this.show else { return false };
                    state.update(cx, |s, cx| {
                        let text = s.rendered_text();
                        if s.is_parsing() || text.is_empty() { return false }
                        let Some(at) = heading(text.source(), &anchor) else { return true };
                        if let Some(r) = text.range_for_source(at) { let _ = s.reveal_range(r.start..r.start, cx); }
                        true
                    })
                });
                if !matches!(done, Ok(false)) { return }
                cx.background_executor().timer(Duration::from_millis(50)).await;
            }
        }).detach();
    }

    fn follow(&mut self, url: &str, out: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(a) = url.strip_prefix('#') { return self.go(unescape(a), cx) }
        if ["http://", "https://", "mailto:"].iter().any(|p| url.to_lowercase().starts_with(p)) {
            let (esu, url) = (self.esu.clone(), url.to_string());
            return window.defer(cx, move |window, cx| { let _ = esu.update(cx, |e, cx| e.browse(&url, out, window, cx)); });
        }
        if url.contains("://") && !url.starts_with("file://") { return }
        let (to, anchor) = url.trim_start_matches("file://").split_once('#').unwrap_or((url.trim_start_matches("file://"), ""));
        let dir = self.path.parent().unwrap_or(Path::new("")).to_path_buf();
        let (to, anchor) = (dir.join(unescape(to)), unescape(anchor));
        let esu = self.esu.clone();
        window.defer(cx, move |window, cx| { let _ = esu.update(cx, |e, cx| e.follow(&to, &anchor, window, cx)); });
    }

    /// Bấm ô `[ ]`: sửa ngay trong mã nguồn.
    fn tick(&mut self, at: std::ops::Range<usize>, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(e) = self.editor.clone().filter(|_| self.kind == Kind::Markdown) else { return };
        e.update(cx, |e, cx| {
            // Mã nguồn có thể vừa đổi; chỉ sửa khi đúng chỗ đó vẫn là một ô.
            let s = e.text().to_string();
            let at = if s.starts_with('\u{feff}') { at.start + 3..at.end + 3 } else { at };
            if !matches!(s.get(at.clone()), Some("[ ]" | "[x]" | "[X]")) { return }
            e.set_selected_range(at, cx);
            e.replace(if on { "[x]" } else { "[ ]" }, window, cx);
        });
        self.touch(cx);
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Tìm chữ là việc của editor: chuyển sang mã nguồn rồi mở ô tìm ở đó.
        if e.keystroke.modifiers.secondary(cx) && e.keystroke.key == "f" && self.editor.is_some() {
            let (esu, path, key) = (self.esu.clone(), self.path.clone(), e.keystroke.clone());
            cx.stop_propagation();
            return window.defer(cx, move |window, cx| {
                let _ = esu.update(cx, |e, cx| { e.show_source(&path); e.focus_tab(window, cx); cx.notify() });
                window.on_next_frame(move |window, cx| { window.dispatch_keystroke(key, cx); });
            });
        }
        let list = match &self.show { Show::Text { state, .. } => state.read(cx).list_state().clone(), Show::Pdf(p) => p.list.clone(), _ => return };
        let m = e.keystroke.modifiers;
        if m.control || m.alt || m.platform { return }
        let page = list.viewport_bounds().size.height * 0.9;
        match e.keystroke.key.as_str() {
            "down" => list.scroll_by(px(48.)),
            "up" => list.scroll_by(px(-48.)),
            "pagedown" => list.scroll_by(page),
            "space" => list.scroll_by(if m.shift { -page } else { page }),
            "pageup" => list.scroll_by(-page),
            "home" => list.scroll_to(ListOffset::default()),
            "end" => list.scroll_to(ListOffset { item_ix: list.item_count(), offset_in_item: px(0.) }),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn extensions(&mut self, cx: &mut Context<Self>) -> MarkdownExtensions {
        let x: Rgba = c(INK).into();
        let byte = |v: f32| (v * 255.).round() as u32;
        let ink = byte(x.r) << 16 | byte(x.g) << 8 | byte(x.b);
        let dark = c(BG).l < 0.5;
        if let Some((i, d, e)) = &self.look && (*i, *d) == (ink, dark) { return e.clone() }
        self.figures.clear(cx);
        let f = &self.figures;
        let e = MarkdownExtensions::default().frontmatter().plugin(FrontmatterPlugin::new())
            .plugin(Inline { figures: f.clone(), ink, strict: matches!(self.kind, Kind::Markdown | Kind::Notebook) }).plugin(Block { figures: f.clone(), ink, dark })
            .parser_revision(u64::from(ink) << 1 | u64::from(dark));
        self.look = Some((ink, dark, e.clone()));
        e
    }

    /// Nút riêng của khung đọc, nằm trên thanh đường dẫn.
    pub fn tools(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Show::Pdf(p) = &self.show else { return vec![] };
        let at = p.list.logical_scroll_top().item_ix + 1;
        vec![
            div().flex_none().pr(px(6.)).child(tr!("Trang {at}/{}", p.sizes.len())).into_any_element(),
            icon_button("zoom-out", I::ZoomOut, t("Thu nhỏ")).on_click(cx.listener(|this, _, _, cx| this.zoom(1. / 1.2, cx))).into_any_element(),
            div().id("zoom-reset").flex_none().w(px(42.)).flex().justify_center().cursor_pointer().child(format!("{:.0}%", p.zoom * 100.)).on_click(cx.listener(|this, _, _, cx| this.zoom(0., cx))).into_any_element(),
            icon_button("zoom-in", I::ZoomIn, t("Phóng to")).on_click(cx.listener(|this, _, _, cx| this.zoom(1.2, cx))).into_any_element(),
        ]
    }

    fn body(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let extensions = self.extensions(cx);
        let (pane, scale) = (f32::from(self.width), window.scale_factor());
        let this = cx.weak_entity();
        match &mut self.show {
            Show::Empty => div().into_any_element(),
            Show::Failed(e) => div().p(px(20.)).child(note(e.clone())).into_any_element(),
            Show::Text { state, pictures, html } => {
                let (pictures, on_link, on_tick) = (pictures.clone(), this.clone(), this);
                let side = ((pane - COLUMN) / 2.).max(if pane < 500. { 16. } else { 32. });
                let mut wide = StyleRefinement::default();
                wide.overflow.x = Some(Overflow::Scroll);
                TextView::new(state).scrollable(true).selectable(true).style(TextViewStyle::default().paragraph_gap(rems(0.9)).table(wide))
                    .when(!*html, |v| v.markdown_extensions(extensions))
                    .image_source(move |u| pictures.get(u))
                    .on_link_click(move |u, e, window, cx| { let out = e.modifiers().secondary(cx); let _ = on_link.update(cx, |this, cx| this.follow(u, out, window, cx)); })
                    .when(self.kind == Kind::Markdown && self.editor.is_some(), |v| v.on_task_toggle(move |e, window, cx| { let _ = on_tick.update(cx, |this, cx| this.tick(e.marker_range(), e.checked(), window, cx)); }))
                    .text_size(px(14.)).line_height(relative(1.65)).px(px(side)).py(px(20.)).into_any_element()
            }
            Show::Tables { all, at, state } => {
                let (now, many) = (*at, all.len() > 1);
                let names: Vec<_> = all.iter().map(|t| t.name.clone()).collect();
                let copy = state.clone();
                div().size_full().flex().flex_col()
                    .on_action(cx.listener(move |_, _: &Copy, _, cx| {
                        let s = copy.read(cx);
                        if let Some((r, k)) = s.selected_cell() { let v = s.delegate().cell(r, k).to_string(); cx.write_to_clipboard(ClipboardItem::new_string(v)) }
                    }))
                    .child(div().flex_1().min_h_0().child(DataTable::new(state).stripe(true).bordered(false)))
                    .when(many, |d| d.child(div().id("sheets").h(px(30.)).flex_none().flex().bg(c(DEEP)).border_t_1().border_color(c(LINE)).overflow_x_scroll().children(names.into_iter().enumerate().map(|(i, n)| {
                        div().id(("sheet", i)).role(Role::Tab).aria_label(n.clone()).flex_none().h_full().px(px(12.)).flex().items_center().cursor_pointer().border_r_1().border_color(c(LINE)).text_size(px(12.))
                            .map(|d| if i == now { d.bg(c(BG)) } else { d.text_color(c(MUT)).hover(|s| s.bg(c(SIDE))) }).child(n)
                            .on_click(cx.listener(move |this, _, window, cx| if let Show::Tables { all, .. } = &this.show { let all = all.clone(); this.sheet(all, i, window, cx) }))
                    }))))
                    .into_any_element()
            }
            Show::Picture { image, size } => {
                // Nền trắng, vì hình SVG thường vẽ nét đen trên nền trong suốt.
                let picture = img(image.clone()).max_w_full().max_h_full().object_fit(ObjectFit::Contain).with_fallback(|| note(t("Không đọc được ảnh này.")).into_any_element());
                let high = size.map(|(w, h)| h / w).unwrap_or(1.);
                let wide = (pane - 80.).min(720.).max(120.);
                div().size_full().p(px(20.)).flex().items_center().justify_center()
                    .child(div().max_h_full().p(px(20.)).rounded(px(6.)).bg(rgb(0xffffff)).w(px(wide)).h(px((wide - 40.) * high + 40.)).flex().items_center().justify_center().child(picture)).into_any_element()
            }
            Show::Pdf(p) => {
                let wide = (pane - 48.).clamp(120., 900.) * p.zoom;
                let width = (wide * scale).round() as u32;
                p.width = width;
                let (sizes, state) = (p.sizes.clone(), p.list.clone());
                let pages = list(state.clone(), move |i, window, cx| {
                    let high = wide * sizes[i].1 / sizes[i].0;
                    let picture = this.update(cx, |this, cx| {
                        let Show::Pdf(p) = &mut this.show else { return None };
                        let have = p.ready.get(&i).cloned();
                        if have.as_ref().is_none_or(|h| h.0 != width && h.0 < 5900) {
                            if p.need.is_empty() { cx.on_next_frame(window, |this, _, _| this.ask()) }
                            p.need.insert(i);
                        }
                        have.map(|h| h.1)
                    }).ok().flatten();
                    div().w_full().flex().justify_center().pt(px(if i == 0 { 16. } else { 0. })).pb(px(16.))
                        .child(div().flex_none().w(px(wide)).h(px(high)).bg(rgb(0xffffff)).children(picture.map(|x| img(x).size_full()))).into_any_element()
                }).w(px(pane.max(wide + 48.))).h_full();
                div().relative().size_full().bg(c(DEEP)).child(div().id("pdf-wide").size_full().overflow_x_scroll().child(pages))
                    .child(div().absolute().inset_0().child(gpui_kit::component::scroll::Scrollbar::vertical(&state))).into_any_element()
            }
        }
    }
}

impl Render for Reader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.stale { self.load(window, cx) }
        let this = cx.weak_entity();
        let body = self.body(window, cx);
        div().id("reader").role(Role::Document).size_full().flex().flex_col().key_context("Reader").track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e, window, cx| this.key(e, window, cx)))
            .children(self.notes.iter().map(|n| note(n.clone()).flex_none().border_b_1().border_color(c(LINE))))
            .child(div().relative().flex_1().min_h_0().w_full()
                // Lề hai bên tính theo bề ngang thật của khung.
                .child(canvas(move |b, window, cx| { let _ = this.update(cx, |this, cx| if this.width != b.size.width { this.width = b.size.width; cx.on_next_frame(window, |_, _, cx| cx.notify()) }); }, |_, _, _, _| {}).absolute().size_full())
                .when(self.width > px(0.), |d| d.child(body)))
    }
}

/// Vị trí tiêu đề có tên rút gọn theo kiểu GitHub là `anchor`.
fn heading(source: &str, anchor: &str) -> Option<std::ops::Range<usize>> {
    let (mut at, mut code, mut seen) = (0, false, HashMap::<String, usize>::new());
    for l in source.split_inclusive('\n') {
        let from = at;
        at += l.len();
        let x = l.trim();
        if x.starts_with("```") || x.starts_with("~~~") { code = !code }
        let text = x.trim_start_matches('#');
        if code || text.len() == x.len() || !text.starts_with(' ') { continue }
        let slug: String = text.trim().to_lowercase().chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).map(|c| if c == ' ' { '-' } else { c }).collect();
        let n = seen.entry(slug.clone()).and_modify(|n| *n += 1).or_default();
        let slug = if *n > 0 { format!("{slug}-{n}") } else { slug };
        if slug == anchor.to_lowercase() { return Some(from..from + l.trim_end().len()) }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{HashMap, Picture, Pictures, heading, number};

    #[test]
    fn finds_headings_like_github() {
        let s = "# Kết luận\n```\n# mã\n```\n## Kết luận\n## A & b_c!\n";
        let at = |a: &str| heading(s, a).map(|r| &s[r]);
        assert_eq!([at("kết-luận"), at("kết-luận-1"), at("a--b_c"), at("mã")], [Some("# Kết luận"), Some("## Kết luận"), Some("## A & b_c!"), None]);
    }

    #[test]
    fn never_loads_pictures_from_the_network() {
        let d = std::env::temp_dir().join(format!("esu-reader-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("ảnh 1.png"), "x").unwrap();
        let p = Pictures::new(d.clone(), HashMap::from([("k".into(), b"\x89PNG".to_vec())]));
        assert!(matches!(p.find("https://a.b/c.png"), Picture::Missing) && matches!(p.find("k"), Picture::Inner(_)));
        assert!(matches!(p.find("%E1%BA%A3nh%201.png"), Picture::File(..)) && matches!(p.find("/dev/zero"), Picture::Missing));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn sorts_numbers_as_numbers() {
        assert_eq!([number("1,234.5"), number("12%"), number("abc"), number("inf")], [Some(1234.5), Some(12.), None, None]);
    }
}
