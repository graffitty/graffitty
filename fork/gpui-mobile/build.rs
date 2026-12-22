fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("ios") {
        println!("cargo:rerun-if-changed=src/ios/form_field.m");
        cc::Build::new().file("src/ios/form_field.m").flag("-fobjc-arc").compile("gpui_form_field");
    }
}
