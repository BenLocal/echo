use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

fn main() -> io::Result<()> {
    let crates_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../crates");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    generate_cloud_plugins(&crates_dir, &out_dir)?;

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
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
    Ok(())
}

fn generate_cloud_plugins(crates_dir: &Path, out_dir: &Path) -> io::Result<()> {
    use std::fmt::Write;

    println!("cargo:rerun-if-changed={}", crates_dir.display());
    let mut entries = Vec::new();
    for entry in fs::read_dir(crates_dir)? {
        let path = entry?.path().join("src/echo_asr_plugin.rs");
        if path.is_file() {
            entries.push(path);
        }
    }
    entries.sort();

    let mut source = String::new();
    for (index, path) in entries.iter().enumerate() {
        let path = path.to_str().expect("cloud ASR plugin path must be UTF-8");
        writeln!(source, "#[path = {path:?}]\nmod plugin_{index};").unwrap();
    }
    source.push_str("pub(super) fn init() -> anyhow::Result<()> {\n");
    for index in 0..entries.len() {
        writeln!(source, "    plugin_{index}::init()?;").unwrap();
    }
    source.push_str("    Ok(())\n}\n");
    fs::write(out_dir.join("echo_asr_plugins.rs"), source)
}
