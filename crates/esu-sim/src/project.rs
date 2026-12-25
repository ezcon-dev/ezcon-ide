//! Lệnh build và chạy app của dự án lên máy ảo đang mở.
use crate::Kind;
use std::path::Path;

/// `id` là mã máy ảo: UDID với iOS, `emulator-5554` với Android.
pub fn command(root: &Path, kind: Kind, id: &str) -> Option<String> {
    let has = |f: &str| root.join(f).exists();
    let q = esu_core::tasks::quote;
    if has("pubspec.yaml") { return Some(format!("flutter run -d {}", q(id))) }
    let deps = std::fs::read_to_string(root.join("package.json")).unwrap_or_default();
    let ios = kind == Kind::Ios;
    if deps.contains("\"expo\"") {
        return Some(if ios { format!("npx expo run:ios --device {}", q(id)) } else { "npx expo run:android".into() });
    }
    if deps.contains("\"react-native\"") {
        return Some(if ios { format!("npx react-native run-ios --udid {}", q(id)) } else { format!("npx react-native run-android --deviceId {}", q(id)) });
    }
    (!ios && (has("settings.gradle") || has("settings.gradle.kts"))).then(|| if cfg!(windows) { ".\\gradlew.bat installDebug" } else { "./gradlew installDebug" }.into())
}

/// Dự án có làm app cho nền này không, để chọn sẵn máy ảo.
pub fn likes(root: &Path) -> Option<Kind> {
    let has = |f: &str| root.join(f).exists();
    let xcode = std::fs::read_dir(root).into_iter().flatten().flatten().any(|e| e.path().extension().is_some_and(|x| x == "xcodeproj" || x == "xcworkspace"));
    match (has("ios") || xcode || has("Project.swift"), has("android") || has("settings.gradle") || has("settings.gradle.kts")) {
        (true, _) if cfg!(target_os = "macos") => Some(Kind::Ios),
        (_, true) => Some(Kind::Android),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_frameworks() {
        let d = std::env::temp_dir().join(format!("esu-kind-{}", std::process::id()));
        std::fs::create_dir_all(d.join("android")).unwrap();
        assert_eq!((command(&d, Kind::Ios, "A"), likes(&d)), (None, Some(Kind::Android)));
        std::fs::write(d.join("package.json"), r#"{"dependencies":{"react-native":"1"}}"#).unwrap();
        assert_eq!(command(&d, Kind::Android, "emulator-5554").as_deref(), Some("npx react-native run-android --deviceId emulator-5554"));
        std::fs::write(d.join("pubspec.yaml"), "").unwrap();
        assert_eq!(command(&d, Kind::Ios, "A-1").as_deref(), Some("flutter run -d A-1"));
        std::fs::remove_dir_all(d).unwrap();
    }
}
