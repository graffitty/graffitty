fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        cc::Build::new()
            .file("src/darwin.c")
            .file("src/darwin_system.c")
            .compile("terminal-resource-darwin");
        println!("cargo:rerun-if-changed=src/darwin.c");
        println!("cargo:rerun-if-changed=src/darwin_system.c");
        println!("cargo:rustc-link-lib=framework=IOKit");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
    }
}
