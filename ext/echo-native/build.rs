use std::path::PathBuf;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(echo_iflytek)");
    // Use the current checkout, even when the compiled build script comes
    // from a shared target directory. Track its absolute path in the fingerprint.
    let crates =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../crates");
    let entry = crates.join("iflytek/src/echo_asr_plugin.rs");
    let installed = entry.is_file();
    // Watch the existing parent while the local plugin checkout is absent.
    let watch = if installed { entry } else { crates };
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
