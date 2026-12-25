fn main() {
    println!("cargo:rerun-if-changed=src/ios.m");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|s| s == "macos") {
        cc::Build::new().file("src/ios.m").flag("-fobjc-arc").flag("-fobjc-arc-exceptions").compile("esu_ios");
        for f in ["AppKit", "CoreGraphics", "Foundation", "IOSurface"] {
            println!("cargo:rustc-link-lib=framework={f}");
        }
    }
}
