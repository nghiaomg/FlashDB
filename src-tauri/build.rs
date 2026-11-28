use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

fn main() {
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();

    // Windows GNU cross-builds: libduckdb-sys emits `cargo:rustc-link-lib=stdc++`,
    // which resolves to libstdc++.dll.a by default and makes the exe depend on
    // libstdc++-6.dll. Expose a link-search directory containing only the static
    // archive so every `-lstdc++` resolves statically on this target.
    if target_os == "windows" && target_env == "gnu" {
        let linker = env::var("CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER")
            .unwrap_or_else(|_| "x86_64-w64-mingw32-gcc".to_string());
        let found = Command::new(&linker)
            .arg("-print-file-name=libstdc++.a")
            .output()
            .ok()
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
            .filter(|path| !path.is_empty() && Path::new(path).is_file());

        if let Some(source) = found {
            let out_dir = env::var("OUT_DIR").expect("OUT_DIR is set by Cargo");
            let shim = Path::new(&out_dir).join("mingw-static-stdcpp");
            if fs::create_dir_all(&shim).is_ok() {
                let target = shim.join("libstdc++.a");
                if fs::copy(&source, &target).is_ok() {
                    println!("cargo:rustc-link-search=native={}", shim.display());
                }
            }
        }
    }

    tauri_build::build()
}
