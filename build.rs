use std::path::Path;

fn main() {
    slint_build::compile_with_config(
        "ui/app.slint",
        slint_build::CompilerConfiguration::new().with_style("fluent-dark".into()),
    )
    .expect("Slint UI failed to compile");

    println!("cargo:rerun-if-env-changed=MPV_LIB_DIR");
    if std::env::var_os("CARGO_FEATURE_EMBEDDED_PLAYER").is_none() {
        return;
    }

    // libmpv2-sys links `-lmpv` without a search path; point the linker at the usual install locations.
    if let Ok(dir) = std::env::var("MPV_LIB_DIR") {
        println!("cargo:rustc-link-search=native={dir}");
        return;
    }
    for dir in ["/opt/homebrew/lib", "/usr/local/lib"] {
        if Path::new(dir).join("libmpv.dylib").exists() || Path::new(dir).join("libmpv.so").exists() {
            println!("cargo:rustc-link-search=native={dir}");
        }
    }
}
