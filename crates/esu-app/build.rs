//! Windows: gắn biểu tượng và thông tin phiên bản vào file chạy. Manifest đã có sẵn trong gpui.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=../../assets/AppIcon.ico");
    println!("cargo:rerun-if-env-changed=ESU_BUILD");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("../../assets/AppIcon.ico").set("ProductName", "Esu IDE").set("FileDescription", "Esu IDE").set("OriginalFilename", "esu.exe");
    if let Err(e) = res.compile() {
        println!("cargo:warning=Không gắn được biểu tượng: {e}");
    }
}
