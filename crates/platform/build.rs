fn main() {
    #[cfg(feature = "clipboard-mime")]
    {
        let target = std::env::var("TARGET").unwrap_or_default();
        if target.contains("apple-darwin") {
            let source = "src/clipboard_mime.mm";
            cc::Build::new()
                .cpp(true)
                .file(source)
                .flag("-fobjc-arc")
                .flag("-mmacosx-version-min=11.0")
                .compile("graffitty-clipboard");
            println!("cargo:rerun-if-changed={source}");
            println!("cargo:rustc-link-lib=framework=AppKit");
            println!("cargo:rustc-link-lib=framework=UniformTypeIdentifiers");
        } else if target.contains("apple-ios") {
            let source = "src/clipboard_mime_ios.mm";
            cc::Build::new()
                .cpp(true)
                .file(source)
                .flag("-fobjc-arc")
                .compile("graffitty-clipboard-ios");
            println!("cargo:rerun-if-changed={source}");
            println!("cargo:rustc-link-lib=framework=UIKit");
            println!("cargo:rustc-link-lib=framework=UniformTypeIdentifiers");
        }
    }
}
