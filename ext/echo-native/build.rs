use std::path::Path;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(echo_iflytek)");
    let entry = Path::new("../../crates/iflytek/src/echo_asr_plugin.rs");
    let installed = entry.is_file();
    // Watch the existing parent while the local plugin checkout is absent.
    let watch = if installed {
        entry
    } else {
        Path::new("../../crates")
    };
    println!("cargo:rerun-if-changed={}", watch.display());
    if installed {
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
