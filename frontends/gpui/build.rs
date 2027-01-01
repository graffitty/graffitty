#[path = "../../tools/rust_build_info.rs"]
mod build_info;

fn main() {
    build_info::emit();
    println!("cargo:rustc-check-cfg=cfg(native_metal)");
    // Retained terminal ink (`terminal_cache`): Apple targets, and Android
    // only with the experimental `android-retained-ink` feature.
    println!("cargo:rustc-check-cfg=cfg(retained_ink)");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    // Hand Gestures' camera exists on desktop systems only (hand_camera.rs).
    println!("cargo:rustc-check-cfg=cfg(hand_camera)");
    if matches!(os.as_str(), "macos" | "windows" | "linux") {
        println!("cargo:rustc-cfg=hand_camera");
    }
    if matches!(os.as_str(), "macos" | "ios")
        || (os == "android" && std::env::var_os("CARGO_FEATURE_ANDROID_RETAINED_INK").is_some())
    {
        println!("cargo:rustc-cfg=retained_ink");
    }
    // Renderer cfgs. Gate renderer code on these, not on the OS:
    // - `native_metal`: macOS without `macos-wgpu` (gpui-apple's Metal renderer);
    // - `windows_dx11`: Windows without `windows-wgpu` (gpui-windows' DirectX 11);
    // - `wgpu_renderer`: everything else, drawn by gpui-wgpu.
    println!("cargo:rustc-check-cfg=cfg(windows_dx11)");
    println!("cargo:rustc-check-cfg=cfg(wgpu_renderer)");
    // LuaJIT adds a fourth unwind personality alongside Rust, C++ and ObjC.
    // Apple's compact unwind table has room for three. Keep DWARF unwinding.
    if os == "macos" && std::env::var_os("CARGO_FEATURE_WORLD_PREVIEW").is_some() {
        println!("cargo:rustc-link-arg=-Wl,-no_compact_unwind");
    }
    let native_metal = os == "macos" && std::env::var_os("CARGO_FEATURE_MACOS_WGPU").is_none();
    let windows_dx11 = os == "windows" && std::env::var_os("CARGO_FEATURE_WINDOWS_WGPU").is_none();
    if native_metal {
        println!("cargo:rustc-cfg=native_metal");
    }
    if windows_dx11 {
        println!("cargo:rustc-cfg=windows_dx11");
    }
    if !native_metal && !windows_dx11 {
        println!("cargo:rustc-cfg=wgpu_renderer");
    }
    if os == "windows" {
        println!("cargo:rerun-if-changed=icons/graffitty.ico");
        embed_resource::compile("icons/graffitty.rc", embed_resource::NONE).manifest_required().expect("the app icon");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        println!("cargo:rerun-if-changed=src/mobile/ios_application.m");
        cc::Build::new().file("src/mobile/ios_application.m").flag("-fobjc-arc").compile("graffitty_ios_app");
    }
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rerun-if-changed=src/gpu_surface.m");
        println!("cargo:rerun-if-changed=src/sidecar.h");
        println!("cargo:rerun-if-changed=src/tab_strip_macos.m");
        let blur = "src/desktop_blur.mm";
        println!("cargo:rerun-if-changed={blur}");
        cc::Build::new()
            .cpp(true)
            .file(blur)
            .flag("-std=c++17")
            .compile("gpui_desktop_blur");
        // Finder "Open in Graffitty" / "New Graffitty at Folder" NSServices provider.
        println!("cargo:rerun-if-changed=src/folder_services_macos.mm");
        println!("cargo:rerun-if-changed=src/menu_hints.mm");
        println!("cargo:rerun-if-changed=src/hand_camera_macos.mm");
        cc::Build::new()
            .cpp(true)
            .file("src/folder_services_macos.mm")
            .file("src/menu_hints.mm")
            .file("src/hand_camera_macos.mm")
            .flag("-fobjc-arc")
            .flag("-mmacosx-version-min=11.0")
            .compile("gpui_folder_services");
        // Include the microphone usage description in the standalone binary.
        let plist = std::path::Path::new(&std::env::var("OUT_DIR").unwrap()).join("Info.plist");
        std::fs::write(&plist, INFO_PLIST).unwrap();
        println!("cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}", plist.display());
        cc::Build::new()
            .file("src/gpu_surface.m")
            .file("src/tab_strip_macos.m")
            .flag("-fobjc-arc")
            .compile("gpui_chromium_surface");
        if std::env::var_os("CARGO_FEATURE_E2E").is_some() {
            println!("cargo:rerun-if-changed=src/e2e_guard.m");
            cc::Build::new().file("src/e2e_guard.m").flag("-fobjc-arc").compile("graffitty_e2e_guard");
        }
        for framework in ["Metal", "QuartzCore", "CoreVideo", "CoreImage", "AppKit", "Carbon", "AVFoundation", "CoreMedia", "CoreAudio"] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
}

/// The privacy prompts' usage strings, as in the packaged app's Info.plist.
const INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>NSMicrophoneUsageDescription</key>
	<string>Graffitty uses the microphone for pane dictation.</string>
	<key>NSCameraUsageDescription</key>
	<string>Graffitty uses the camera when you turn on hand gestures.</string>
</dict>
</plist>
"#;
