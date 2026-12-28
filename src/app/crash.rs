//! Crash logs: a panic writes a report to the logs folder before the process
//! ends, so a crash the user saw can be sent in with its details. Reports stay
//! on the machine; nothing is uploaded.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Where crash reports are kept: a `logs` folder beside the settings file.
pub fn directory() -> PathBuf {
    super::settings_file()
        .parent()
        .map(|folder| folder.join("logs"))
        .unwrap_or_else(|| PathBuf::from("logs"))
}

/// Keeps a report of every panic in the logs folder, then hands the panic on
/// to the hook that was there before, so the message still reaches stderr.
pub fn install() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = write_report(&directory(), &describe(info));
        previous(info);
    }));
}

/// What a report says of the panic's message. The text is not kept: it can
/// quote rows, settings or a password, and reports are sent in by hand. Only
/// the kind of message is written, so the place and the stack still tell the story.
fn message_of(payload: &(dyn std::any::Any + Send)) -> String {
    let kind = if payload.is::<&str>() || payload.is::<String>() {
        "a text message"
    } else {
        "a message of another kind"
    };
    format!("not kept ({kind}); the location and the backtrace below show where it stopped")
}

fn describe(info: &std::panic::PanicHookInfo<'_>) -> String {
    let message = message_of(info.payload());
    let location = info
        .location()
        .map(|place| format!("{}:{}:{}", place.file(), place.line(), place.column()))
        .unwrap_or_default();
    let thread = std::thread::current()
        .name()
        .unwrap_or("unnamed")
        .to_string();
    format!(
        "FlashDB {version} crash report\n\
         Version: {version}\n\
         System: {os} {arch}\n\
         Thread: {thread}\n\
         Location: {location}\n\
         Message: {message}\n\n\
         Backtrace:\n{backtrace}\n",
        version = env!("CARGO_PKG_VERSION"),
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH,
        backtrace = std::backtrace::Backtrace::force_capture(),
    )
}

/// Writes one report under a new name in `dir`, and returns its path.
pub fn write_report(dir: &Path, text: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default();
    let path = dir.join(format!("crash-{stamp}.log"));
    std::fs::write(&path, text)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::{message_of, write_report};

    #[test]
    fn a_panic_message_is_not_written_to_a_report() {
        let text: Box<dyn std::any::Any + Send> = Box::new("login failed for hunter2".to_string());
        let told = message_of(text.as_ref());
        assert!(!told.contains("hunter2"), "{told}");
        let other: Box<dyn std::any::Any + Send> = Box::new(42u8);
        assert!(!message_of(other.as_ref()).is_empty());
    }

    #[test]
    fn a_report_is_written_under_its_own_name_in_the_logs_folder() {
        let dir = std::env::temp_dir().join(format!("flashdb-crash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_report(&dir, "FlashDB test report\n").unwrap();
        assert!(path.starts_with(&dir));
        assert!(
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("crash-")
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "FlashDB test report\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
