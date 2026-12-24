//! Dựng trang PDF thành ảnh. Mỗi file một luồng riêng, chỉ dựng trang đang được xem.
use anyhow::{Result, anyhow};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::Receiver;

/// Cạnh dài nhất của một trang, tính bằng điểm ảnh; trang quá khổ được thu nhỏ.
const EDGE: f32 = 6000.;

pub struct Page {
    pub index: usize,
    pub width: u32,
    pub height: u32,
    /// BGRA, đúng thứ tự GPU cần.
    pub pixels: Vec<u8>,
}

pub enum Event {
    /// Kích thước mọi trang, tính bằng point.
    Opened(Vec<(f32, f32)>),
    Page(Page),
    Failed(String),
}

fn open(bytes: Vec<u8>) -> Result<Pdf> {
    catch_unwind(AssertUnwindSafe(|| Pdf::new(bytes))).map_err(|_| anyhow!("File PDF bị hỏng"))?.map_err(|e| {
        let e = format!("{e:?}");
        if e.contains("ncrypt") || e.contains("assword") { anyhow!("PDF có mật khẩu, chưa mở được ở đây") } else { anyhow!("File PDF bị hỏng") }
    })
}

/// Chạy tới khi `wants` đóng. Mỗi yêu cầu là các trang đang thấy và chiều ngang cần có;
/// yêu cầu mới thay yêu cầu cũ, để cuộn nhanh không phải chờ những trang đã lướt qua.
pub fn serve(bytes: Vec<u8>, wants: Receiver<Vec<(usize, u32)>>, send: impl Fn(Event)) {
    let pdf = match open(bytes) {
        Ok(p) => p,
        Err(e) => return send(Event::Failed(format!("{e:#}"))),
    };
    let sizes: Vec<_> = pdf.pages().iter().map(|p| { let (w, h) = p.render_dimensions(); (w.max(1.), h.max(1.)) }).collect();
    if sizes.is_empty() {
        return send(Event::Failed("PDF không có trang nào".into()));
    }
    send(Event::Opened(sizes.clone()));
    let (cache, settings) = (RenderCache::new(), InterpreterSettings::default());
    let mut todo: Vec<(usize, u32)> = vec![];
    loop {
        if todo.is_empty() {
            let Ok(w) = wants.recv() else { return };
            todo = w;
        }
        while let Ok(w) = wants.try_recv() { todo = w }
        if todo.is_empty() { continue }
        let (index, width) = todo.remove(0);
        let (Some(page), Some((w, h))) = (pdf.pages().get(index), sizes.get(index)) else { continue };
        let scale = (width as f32 / w).min(EDGE / w.max(*h)).max(0.01);
        let at = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
        // Trang hỏng thì để trắng, các trang khác vẫn đọc được.
        let Ok(pix) = catch_unwind(AssertUnwindSafe(|| render(page, &cache, &settings, &RenderSettings::default(), &at))) else { continue };
        let (width, height) = (u32::from(pix.width()), u32::from(pix.height()));
        let pixels = pix.data().iter().flat_map(|p| [p.b, p.g, p.r, p.a]).collect();
        send(Event::Page(Page { index, width, height, pixels }));
    }
}

/// Trang đầu thành PNG, cho hình PDF nhúng trong tài liệu LaTeX.
pub fn first_page(bytes: Vec<u8>) -> Result<Vec<u8>> {
    let pdf = open(bytes)?;
    let page = pdf.pages().first().ok_or_else(|| anyhow!("PDF không có trang nào"))?;
    let (w, h) = page.render_dimensions();
    let scale = 2f32.min(3000. / w.max(h).max(1.));
    let at = PixmapSettings { x_scale: scale, y_scale: scale, bg_color: WHITE };
    let pix = catch_unwind(AssertUnwindSafe(|| render(page, &RenderCache::new(), &InterpreterSettings::default(), &RenderSettings::default(), &at))).map_err(|_| anyhow!("File PDF bị hỏng"))?;
    pix.into_png().map_err(|e| anyhow!("{e:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// PDF nhỏ nhất: một trang 200×100 có một ô đỏ ở góc dưới bên trái.
    fn sample() -> Vec<u8> {
        let draw = "1 0 0 rg 0 0 100 50 re f";
        let objects = ["<</Type/Catalog/Pages 2 0 R>>".into(), "<</Type/Pages/Kids[3 0 R]/Count 1>>".into(), "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents 4 0 R>>".into(), format!("<</Length {}>>stream\n{draw}\nendstream", draw.len())];
        let (mut out, mut at) = (String::from("%PDF-1.4\n"), vec![]);
        for (i, o) in objects.iter().enumerate() {
            at.push(out.len());
            out += &format!("{} 0 obj\n{o}\nendobj\n", i + 1);
        }
        let start = out.len();
        out += "xref\n0 5\n0000000000 65535 f \n";
        for a in at { out += &format!("{a:010} 00000 n \n") }
        (out + &format!("trailer<</Size 5/Root 1 0 R>>\nstartxref\n{start}\n%%EOF")).into_bytes()
    }

    #[test]
    fn renders_only_what_is_asked() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(vec![(0, 400), (9, 400)]).unwrap();
        drop(tx);
        let got = Mutex::new(vec![]);
        serve(sample(), rx, |e| got.lock().unwrap().push(e));
        let got = got.into_inner().unwrap();
        assert!(matches!(&got[0], Event::Opened(s) if s == &[(200., 100.)]));
        let Event::Page(p) = &got[1] else { panic!() };
        assert_eq!((got.len(), p.width, p.height), (2, 400, 200));
        let at = |x: usize, y: usize| &p.pixels[(y * 400 + x) * 4..][..4];
        assert_eq!((at(10, 190), at(390, 10)), (&[0, 0, 255, 255][..], &[255; 4][..]));
        assert!(first_page(sample()).unwrap().starts_with(b"\x89PNG"));
    }

    #[test]
    fn refuses_garbage() {
        for b in [vec![], b"%PDF-1.4".to_vec(), vec![0; 100]] {
            let got = Mutex::new(vec![]);
            serve(b, std::sync::mpsc::channel().1, |e| got.lock().unwrap().push(e));
            assert!(matches!(got.into_inner().unwrap()[..], [Event::Failed(_)]));
        }
    }
}
