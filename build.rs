//! Windows only: puts the icon into the executable, and links the MinGW C++
//! runtime statically in GNU builds.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER");
    link_static_stdcpp();
    embed_icon();
}

fn embed_icon() {
    println!("cargo:rerun-if-changed=assets/icons/flashdb.rc");
    println!("cargo:rerun-if-changed=assets/icons/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        embed_resource::compile("assets/icons/flashdb.rc", embed_resource::NONE)
            .manifest_required()
            .expect("the Windows icon resource compiles");
    }
}

/// Windows GNU cross-builds: `libduckdb-sys` links `stdc++`, which resolves to
/// `libstdc++.dll.a` and makes the exe depend on `libstdc++-6.dll`. Put a
/// directory holding only the static archive on the link search path.
fn link_static_stdcpp() {
    let target_is = |key: &str, value: &str| std::env::var(key).is_ok_and(|v| v == value);
    if !target_is("CARGO_CFG_TARGET_OS", "windows") || !target_is("CARGO_CFG_TARGET_ENV", "gnu") {
        return;
    }
    let linker = std::env::var("CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER")
        .unwrap_or_else(|_| "x86_64-w64-mingw32-gcc".to_string());
    let Some(source) = Command::new(&linker)
        .arg("-print-file-name=libstdc++.a")
        .output()
        .ok()
        .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
        .filter(|path| !path.is_empty() && Path::new(path).is_file())
    else {
        return;
    };
    let shim = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR is set by Cargo"))
        .join("mingw-static-stdcpp");
    if fs::create_dir_all(&shim).is_ok() && fs::copy(source, shim.join("libstdc++.a")).is_ok() {
        println!("cargo:rustc-link-search=native={}", shim.display());
    }
}
