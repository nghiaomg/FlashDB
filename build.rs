//! Generates the application version (`1.YYYYMMDD.buildCount`), ported from the
//! former `scripts/generate-version.ts`. The build counter persists in
//! `.build-count` at the project root, and the value is exposed to the crate as
//! the `FLASHDB_VERSION`, `FLASHDB_BUILD_DATE` and
//! `FLASHDB_BUILD_COUNT` environment variables (read with `env!`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    // Run on every build, like the former npm `build` script did.
    println!("cargo:rerun-if-changed=.build-count-trigger-never-exists");

    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let counter_path = root.join(".build-count");
    let previous = fs::read_to_string(&counter_path)
        .ok()
        .and_then(|text| text.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let build_count = previous + 1;
    let _ = fs::write(&counter_path, build_count.to_string());

    let (year, month, day) = civil_date_utc();
    let build_date = format!("{year:04}-{month:02}-{day:02}");
    let version = format!("1.{year:04}{month:02}{day:02}.{build_count}");

    println!("cargo:rustc-env=FLASHDB_VERSION={version}");
    println!("cargo:rustc-env=FLASHDB_BUILD_DATE={build_date}");
    println!("cargo:rustc-env=FLASHDB_BUILD_COUNT={build_count}");

    link_static_stdcpp();

    #[cfg(target_os = "windows")]
    {
        // Keep the Windows executable icon consistent with the former Tauri build.
        let icon = root.join("assets").join("icons").join("icon.ico");
        if icon.exists() {
            println!("cargo:rerun-if-changed={}", icon.display());
        }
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

/// Civil (year, month, day) for the current UTC day, without pulling in a date crate.
fn civil_date_utc() -> (i64, u32, u32) {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = seconds.div_euclid(86_400) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_index + 2) / 5 + 1) as u32;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    } as u32;
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}
