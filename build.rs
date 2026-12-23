use std::{env, path::PathBuf, process::Command};
fn main() {
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" {
        return;
    }
    for name in [
        "leto.rc",
        "leto.manifest",
        "leto.ico",
        "assets/lake.bmp",
        "assets/lake-sky.bmp",
        "assets/flags.bmp",
    ] {
        println!("cargo:rerun-if-changed={name}");
    }
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("leto.o");
    let tool = env::var("WINDRES").unwrap_or_else(|_| "x86_64-w64-mingw32-windres".into());
    assert!(Command::new(tool)
        .args(["--codepage=65001", "-i", "leto.rc", "-O", "coff", "-o"])
        .arg(&output)
        .status()
        .unwrap()
        .success());
    println!("cargo:rustc-link-arg={}", output.display());
}
