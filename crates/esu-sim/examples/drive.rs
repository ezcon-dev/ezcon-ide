//! Thử lõi với máy ảo thật: `cargo run -p esu-sim --example drive -- <thư mục dữ liệu> <ios|android> <thư mục ảnh>`.
//! Tạo một máy riêng, thao tác, in số đo rồi xoá máy đó.
use esu_sim::{Key, Live, Phase};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};

fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let (dir, shots) = (Path::new(&a[1]), Path::new(&a[3]));
    let ms = |t: Instant| t.elapsed().as_millis();
    let t = Instant::now();
    #[cfg(target_os = "macos")]
    let ios = a[2] == "ios";
    #[cfg(not(target_os = "macos"))]
    let ios = false;
    let d = if ios {
        #[cfg(target_os = "macos")]
        {
            let r = esu_sim::ios::runtimes()?;
            let m = esu_sim::ios::models(&r[0].0)?;
            println!("runtimes {r:?}\nmodels {:?}", &m[..4]);
            let id = esu_sim::ios::create(m.iter().find(|m| m.1 == "iPhone 17").unwrap(), &r[0].0)?;
            esu_sim::list(dir).into_iter().find(|d| d.id == id).unwrap()
        }
        #[cfg(not(target_os = "macos"))]
        unreachable!()
    } else {
        let sdk = esu_sim::android::sdk(dir);
        println!("sdk {sdk:?} {:?}", sdk.images());
        esu_sim::android::create(dir, &sdk.images()[0])?
    };
    println!("{d:?}");
    esu_sim::start(dir, &d)?;
    println!("bật {} ms", ms(t));
    let woke = Arc::new(AtomicU32::new(0));
    let w = woke.clone();
    let l = Live::connect(dir, &d, Some(Box::new(move || { w.fetch_add(1, Relaxed); })))?;
    let quiet = || l.settle(Duration::from_millis(500), Duration::from_secs(8));
    let shot = |n: &str| l.picture(900).and_then(|p| Ok(p.save(shots.join(format!("{}-{n}.png", a[2])))?));
    let look = |n: &str| match l.nodes() { Ok(v) => { println!("-- {n}: {} phần tử", v.len()); for x in v.iter().take(14) { println!("   {} {:?} {:?} #{} {:.2},{:.2}", x.role, x.label, x.value, x.id, x.center().0, x.center().1) } } Err(e) => println!("-- {n}: LỖI {e:#}") };
    println!("số khung lúc nối {}", l.frames());
    quiet();
    shot("1")?;
    look("đầu");
    println!("url {:?}", l.open_url("https://example.com").map_err(|e| e.to_string()));
    std::thread::sleep(Duration::from_secs(4));
    quiet();
    look("web");
    shot("2")?;
    let (n, t) = (woke.load(Relaxed), Instant::now());
    l.swipe((0.5, 0.7), (0.5, 0.4), Duration::from_millis(250));
    println!("vuốt: {} khung trong {} ms", woke.load(Relaxed) - n, ms(t));
    println!("home {:?}", l.key(Key::Home));
    quiet();
    println!("xoay {:?}", l.rotate().map_err(|e| e.to_string()));
    println!("url {:?}", l.open_url("https://example.com").map_err(|e| e.to_string()));
    std::thread::sleep(Duration::from_secs(2));
    quiet();
    shot("3-ngang")?;
    look("ngang");
    println!("xoay lại {:?}", l.rotate().map_err(|e| e.to_string()));
    quiet();
    // Hai ngón: phóng to trang.
    for i in 0..=10 {
        let k = 0.05 + 0.02 * f64::from(i);
        l.touch(if i == 0 { Phase::Down } else { Phase::Move }, &[(0.5, 0.4 - k), (0.5, 0.4 + k)]);
        std::thread::sleep(Duration::from_millis(25));
    }
    l.touch(Phase::Up, &[(0.5, 0.15), (0.5, 0.65)]);
    quiet();
    shot("4-phóng")?;
    let field = l.nodes()?.into_iter().find(|n| n.role.contains("TextField") || n.role.contains("EditText") || n.id.contains("url_bar") || n.label.contains("Địa chỉ") || n.id.contains("Address"));
    println!("ô chữ {field:?}");
    if let Some(f) = field {
        l.tap(f.center(), Duration::from_millis(60));
        std::thread::sleep(Duration::from_millis(1200));
        println!("gõ {:?}", l.type_text("xin chào Việt Nam").map_err(|e| e.to_string()));
        quiet();
        shot("5-gõ")?;
        look("gõ");
    }
    println!("app {:?}", l.apps());
    let t = Instant::now();
    let all = l.frame(true, &mut |s| println!("khung {:?} {:?}", s.size, s.dirty));
    println!("lấy cả khung {all} {} ms; dung lượng máy {} MB", ms(t), esu_sim::size(dir, &d) >> 20);
    drop(l);
    let t = Instant::now();
    if a.get(4).is_none() { println!("xoá {:?} {} ms", esu_sim::delete(dir, &d), ms(t)); }
    Ok(())
}
