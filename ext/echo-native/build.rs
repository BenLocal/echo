use std::path::Path;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(echo_iflytek)");
    // Cargo resolves path dependencies even when their features are disabled.
    let private_crate = Path::new("../../crates/iflytek");
    println!("cargo:rerun-if-changed={}", private_crate.display());
    if private_crate.join("src/lib.rs").is_file() {
        println!("cargo:rustc-cfg=echo_iflytek");
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        #[cfg(target_os = "macos")]
        {
            println!("cargo:rerun-if-changed=src/audio/macos_perm.m");
            cc::Build::new()
                .file("src/audio/macos_perm.m")
                .flag("-fobjc-arc")
                .compile("echo_macos_perm");
            println!("cargo:rustc-link-lib=framework=AVFoundation");
            println!("cargo:rustc-link-lib=framework=Foundation");
            println!("cargo:rustc-link-lib=framework=CoreAudio");
            println!("cargo:rustc-link-lib=framework=IOKit");
        }
    }
}
