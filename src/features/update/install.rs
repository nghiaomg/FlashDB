//! Putting a downloaded version in place of this one, and starting it once this
//! one has quit.

use crate::features::update::download;
use std::path::{Path, PathBuf};
use std::process::Command;

/// How this copy got onto the computer, which decides how it can be replaced.
#[derive(Debug, Clone, PartialEq)]
pub enum InstallKind {
    /// Installed by the Windows setup program.
    WindowsSetup,
    /// A macOS application bundle.
    MacApp(PathBuf),
    /// A Linux AppImage.
    AppImage(PathBuf),
    /// An archive, a system package or a build from source: the user replaces it.
    Manual,
}

impl InstallKind {
    /// The release file that replaces this copy.
    pub fn asset(&self) -> Option<&'static str> {
        let arm = std::env::consts::ARCH == "aarch64";
        match self {
            InstallKind::WindowsSetup => Some("flashdb-windows-x64-setup.exe"),
            InstallKind::MacApp(_) if arm => Some("flashdb-macos-arm64.dmg"),
            InstallKind::MacApp(_) => Some("flashdb-macos-x64.dmg"),
            InstallKind::AppImage(_) => Some("flashdb-linux-x64.AppImage"),
            InstallKind::Manual => None,
        }
    }
}

/// `appimage` is the `APPIMAGE` variable, which the AppImage runtime sets.
fn classify(os: &str, arch: &str, exe: &Path, appimage: Option<PathBuf>) -> InstallKind {
    match (os, arch) {
        // The setup program leaves its uninstaller next to the program.
        ("windows", "x86_64") if exe.with_file_name("unins000.exe").is_file() => {
            InstallKind::WindowsSetup
        }
        ("macos", "aarch64" | "x86_64") => exe
            .ancestors()
            .find(|path| path.extension().is_some_and(|extension| extension == "app"))
            .filter(|bundle| exe.starts_with(bundle.join("Contents").join("MacOS")))
            .map_or(InstallKind::Manual, |bundle| {
                InstallKind::MacApp(bundle.to_path_buf())
            }),
        ("linux", "x86_64") => appimage.map_or(InstallKind::Manual, InstallKind::AppImage),
        _ => InstallKind::Manual,
    }
}

pub fn detect() -> InstallKind {
    let Ok(exe) = std::env::current_exe() else {
        return InstallKind::Manual;
    };
    let appimage = std::env::var_os("APPIMAGE")
        .map(PathBuf::from)
        .filter(|path| path.is_file());
    classify(std::env::consts::OS, std::env::consts::ARCH, &exe, appimage)
}

fn run(command: &mut Command) -> Result<(), String> {
    let output = command.output().map_err(|error| error.to_string())?;
    match output.status.success() {
        true => Ok(()),
        false => Err(String::from_utf8_lossy(&output.stderr).trim().to_string()),
    }
}

/// Runs `then` once process `pid` is gone. `$0` is `path` in the script.
fn after_exit(pid: u32, then: &str, path: &Path) -> Result<(), String> {
    Command::new("sh")
        .arg("-c")
        .arg(format!(
            "while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; {then}"
        ))
        .arg(path)
        .arg(pid.to_string())
        .spawn()
        .map(drop)
        .map_err(|error| error.to_string())
}

/// Swaps the bundle for the one in the disk image, keeping the old one until
/// the new one is in place.
fn replace_bundle(image: &Path, bundle: &Path) -> Result<(), String> {
    let mount = image.with_file_name("mounted");
    std::fs::create_dir_all(&mount).map_err(|error| error.to_string())?;
    run(Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
        .arg(&mount)
        .arg(image))?;
    let staged = bundle.with_extension("app.new");
    let old = bundle.with_extension("app.old");
    let swapped = (|| {
        let _ = std::fs::remove_dir_all(&staged);
        let _ = std::fs::remove_dir_all(&old);
        run(Command::new("ditto")
            .arg(mount.join("FlashDB.app"))
            .arg(&staged))?;
        std::fs::rename(bundle, &old).map_err(|error| error.to_string())?;
        if let Err(error) = std::fs::rename(&staged, bundle) {
            let _ = std::fs::rename(&old, bundle);
            return Err(error.to_string());
        }
        let _ = std::fs::remove_dir_all(&old);
        Ok(())
    })();
    let _ = run(Command::new("hdiutil").arg("detach").arg(&mount));
    swapped
}

/// Writes the new image beside the old one, then renames it over, which never
/// leaves half a program behind.
fn replace_file(new: &Path, target: &Path) -> Result<(), String> {
    let mut staged = target.as_os_str().to_owned();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    let placed = std::fs::copy(new, &staged)
        .and_then(|_| {
            #[cfg(unix)]
            std::fs::set_permissions(&staged, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
            std::fs::rename(&staged, target)
        })
        .map_err(|error| error.to_string());
    if placed.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    placed
}

/// Where a verified file is copied before it is installed: beside it in the
/// update folder, which only this user can open.
fn private_copy(file: &Path) -> PathBuf {
    let mut copy = file.as_os_str().to_owned();
    copy.push(".install");
    PathBuf::from(copy)
}

/// Installs `file`. The caller quits afterwards; the new version then starts.
pub fn install(kind: &InstallKind, file: &Path) -> Result<(), String> {
    match kind {
        // The setup program closes FlashDB, replaces it and starts it again.
        // Forced, as an AI app may be running `flashdb mcp`, which has no
        // window to be asked through; it only reads, so nothing is lost.
        // Run from a private copy made from the verified bytes, so a file swapped
        // in the download folder after the check is never the one that runs.
        // The copy stays until the installer is done with it.
        InstallKind::WindowsSetup => {
            let copy = private_copy(file);
            download::verified_copy(file, &copy)?;
            Command::new(&copy)
                .args([
                    "/SILENT",
                    "/SUPPRESSMSGBOXES",
                    "/NORESTART",
                    "/CLOSEAPPLICATIONS",
                    "/FORCECLOSEAPPLICATIONS",
                ])
                .spawn()
                .map(drop)
                .map_err(|error| error.to_string())
        }
        // Both install from a private copy, made and checked in one read of
        // the verified file, so nothing swapped in later is ever installed.
        InstallKind::MacApp(bundle) => {
            let copy = private_copy(file);
            download::verified_copy(file, &copy)?;
            let placed = replace_bundle(&copy, bundle);
            let _ = std::fs::remove_file(&copy);
            placed?;
            after_exit(std::process::id(), "open -n \"$0\"", bundle)
        }
        InstallKind::AppImage(target) => {
            let copy = private_copy(file);
            download::verified_copy(file, &copy)?;
            let placed = replace_file(&copy, target);
            let _ = std::fs::remove_file(&copy);
            placed?;
            after_exit(std::process::id(), "exec \"$0\"", target)
        }
        InstallKind::Manual => Err("this copy is updated by hand".to_string()),
    }
}

#[cfg(test)]
mod install_check_tests {
    use super::*;

    /// The installer refuses a file that was never downloaded and checked.
    #[test]
    fn an_installer_that_was_not_checked_is_not_run() {
        let path = Path::new("/nonexistent/flashdb-never-downloaded.exe");
        assert!(install(&InstallKind::WindowsSetup, path).is_err());
        assert!(install(&InstallKind::AppImage(PathBuf::from("/x")), path).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_a_copy_was_installed_decides_how_it_updates() {
        let bundle = Path::new("/Applications/FlashDB.app/Contents/MacOS/flashdb");
        assert_eq!(
            classify("macos", "aarch64", bundle, None),
            InstallKind::MacApp("/Applications/FlashDB.app".into())
        );
        let loose = Path::new("/opt/tools.app/flashdb");
        assert_eq!(
            classify("macos", "aarch64", loose, None),
            InstallKind::Manual
        );
        assert_eq!(
            classify("macos", "x86_64", bundle, None),
            InstallKind::MacApp("/Applications/FlashDB.app".into())
        );
        let exe = Path::new("/usr/bin/flashdb");
        assert_eq!(classify("linux", "x86_64", exe, None), InstallKind::Manual);
        assert_eq!(
            classify(
                "linux",
                "x86_64",
                exe,
                Some("/home/a/FlashDB.AppImage".into())
            ),
            InstallKind::AppImage("/home/a/FlashDB.AppImage".into())
        );

        let directory = std::env::temp_dir().join(format!("flashdb-kind-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let exe = directory.join("flashdb.exe");
        assert_eq!(
            classify("windows", "x86_64", &exe, None),
            InstallKind::Manual
        );
        std::fs::write(directory.join("unins000.exe"), b"").unwrap();
        assert_eq!(
            classify("windows", "x86_64", &exe, None),
            InstallKind::WindowsSetup
        );
        let _ = std::fs::remove_dir_all(&directory);
    }

    #[cfg(unix)]
    #[test]
    fn an_app_image_is_replaced_whole_and_stays_runnable() {
        use std::os::unix::fs::PermissionsExt;
        let directory = std::env::temp_dir().join(format!("flashdb-swap-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let (old, new) = (directory.join("FlashDB.AppImage"), directory.join("new"));
        std::fs::write(&old, b"old").unwrap();
        std::fs::write(&new, b"new").unwrap();
        replace_file(&new, &old).unwrap();
        assert_eq!(std::fs::read(&old).unwrap(), b"new");
        let mode = std::fs::metadata(&old).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
        assert!(!directory.join("FlashDB.AppImage.new").exists());
        let _ = std::fs::remove_dir_all(&directory);
    }
    #[cfg(unix)]
    #[test]
    fn the_new_version_starts_only_after_the_old_one_is_gone() {
        let directory = std::env::temp_dir().join(format!("flashdb-again-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let (script, started) = (directory.join("new.sh"), directory.join("started"));
        let _ = std::fs::remove_file(&started);
        std::fs::write(&script, format!("touch '{}'\n", started.display())).unwrap();
        let mut old = Command::new("sleep").arg("1").spawn().unwrap();
        after_exit(old.id(), "exec sh \"$0\"", &script).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(400));
        assert!(!started.exists(), "started while the old one still ran");
        old.wait().unwrap();
        for _ in 0..50 {
            if started.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(started.exists());
        let _ = std::fs::remove_dir_all(&directory);
    }
}
