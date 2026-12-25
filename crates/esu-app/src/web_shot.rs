//! Ảnh phần đang thấy của trang web, để Claude xem bố cục.
use base64::Engine;
use serde_json::{Value, json};
use std::sync::mpsc::Sender;

/// Cạnh dài tối đa của ảnh gửi cho Claude.
const LONG: f32 = 1280.;

/// `size`: khung trang theo điểm, cũng là hệ toạ độ mà Claude dùng để bấm.
fn finish(png: Option<Vec<u8>>, size: (f32, f32), back: &Sender<Value>) {
    let back = back.clone();
    std::thread::spawn(move || {
        let run = || -> Option<Value> {
            let k = (LONG / size.0.max(size.1)).min(1.);
            let (w, h) = ((size.0 * k).round().max(1.) as u32, (size.1 * k).round().max(1.) as u32);
            let img = image::load_from_memory(&png?).ok()?.resize_exact(w, h, image::imageops::FilterType::Triangle).to_rgb8();
            let mut b = vec![];
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, 80).encode_image(&img).ok()?;
            Some(json!({"jpeg": base64::engine::general_purpose::STANDARD.encode(b), "w": w, "h": h, "scale": (f64::from(1. / k) * 1000.).round() / 1000.}))
        };
        let _ = back.send(run().unwrap_or_else(|| json!({"error": "Chưa chụp được trang. Tab có thể đang bị ẩn, hãy gọi browser_open rồi thử lại."})));
    });
}

#[cfg(target_os = "macos")]
pub fn take(v: &wry::WebView, size: (f32, f32), back: Sender<Value>) {
    use block2::RcBlock;
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
    use objc2_foundation::{NSDictionary, NSError, NSNumber};
    use objc2_web_kit::WKSnapshotConfiguration;
    use wry::WebViewExtMacOS;
    let Some(main) = MainThreadMarker::new() else { return finish(None, size, &back) };
    let done = RcBlock::new(move |img: *mut NSImage, _: *mut NSError| {
        // SAFETY: WebKit đưa ảnh còn sống trong suốt lời gọi này, hoặc null khi không chụp được.
        let png = unsafe { img.as_ref() }.and_then(|i| i.TIFFRepresentation()).and_then(|d| NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &d))
            // SAFETY: bảng thuộc tính trống hợp lệ với mọi định dạng.
            .and_then(|r| unsafe { r.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) });
        finish(png.map(|d| d.to_vec()), size, &back);
    });
    // SAFETY: đang ở luồng chính, và WebKit giữ `done` tới khi gọi xong.
    unsafe {
        let set = WKSnapshotConfiguration::new(main);
        // Ảnh gấp đôi trên màn Retina chỉ tốn công nén.
        set.setSnapshotWidth(Some(&NSNumber::new_f64(f64::from(size.0.min(LONG)))));
        v.webview().takeSnapshotWithConfiguration_completionHandler(Some(&set), &done);
    }
}

#[cfg(windows)]
pub fn take(v: &wry::WebView, size: (f32, f32), back: Sender<Value>) {
    use webview2_com::{CapturePreviewCompletedHandler, Microsoft::Web::WebView2::Win32::COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG};
    use windows::Win32::System::Com::{STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET};
    use windows::Win32::UI::Shell::SHCreateMemStream;
    use wry::WebViewExtWindows;
    // SAFETY: chạy ở luồng giao diện; luồng nhớ do COM đếm tham chiếu và sống tới khi hàm trả lời chạy xong.
    unsafe {
        let Some(s) = SHCreateMemStream(None) else { return finish(None, size, &back) };
        let (out, fail) = (s.clone(), back.clone());
        let done = CapturePreviewCompletedHandler::create(Box::new(move |r| {
            let read = || -> Option<Vec<u8>> {
                r.ok()?;
                let mut st = STATSTG::default();
                out.Stat(&mut st, STATFLAG_NONAME).ok()?;
                out.Seek(0, STREAM_SEEK_SET, None).ok()?;
                let mut b = vec![0u8; usize::try_from(st.cbSize).ok()?];
                let mut n = 0;
                out.Read(b.as_mut_ptr().cast(), b.len() as u32, Some(&mut n)).ok().ok()?;
                b.truncate(n as usize);
                Some(b)
            };
            finish(read(), size, &back);
            Ok(())
        }));
        if v.webview().CapturePreview(COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, &s, &done).is_err() { finish(None, size, &fail) }
    }
}
