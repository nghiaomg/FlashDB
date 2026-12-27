//! Native database CLI runner. It fails closed and never leaks secrets through
//! arguments, logs, error strings or `Debug` output.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

const ALLOWED_BINARIES: [&str; 6] = [
    "pg_dump",
    "pg_restore",
    "mysqldump",
    "mongodump",
    "mongorestore",
    "duckdb",
];
const MAX_ARGS: usize = 128;
const MAX_ARG_LEN: usize = 4096;
const DEFAULT_TIMEOUT_MS: u64 = 30_000;
const MAX_TIMEOUT_MS: u64 = 600_000;

/// Request to run one allowlisted database CLI. `password` is transported only
/// through a process environment variable, never through `args`.
#[derive(Clone, Deserialize)]
pub struct NativeCliRequest {
    pub binary: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub password: Option<String>,
}

impl fmt::Debug for NativeCliRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NativeCliRequest")
            .field("binary", &self.binary)
            .field("args", &self.args)
            .field("env", &self.sanitized_env())
            .field("timeout_ms", &self.timeout_ms)
            .field("password", &redacted(&self.password))
            .finish()
    }
}

impl NativeCliRequest {
    fn sanitized_env(&self) -> BTreeMap<String, String> {
        self.env
            .iter()
            .map(|(key, value)| {
                let hidden = matches!(key.as_str(), "PGPASSWORD" | "MYSQL_PWD");
                (
                    key.clone(),
                    if hidden {
                        "[REDACTED]".to_string()
                    } else {
                        value.clone()
                    },
                )
            })
            .collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CliResult {
    pub ok: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

fn redacted(secret: &Option<String>) -> &'static str {
    match secret {
        Some(value) if !value.is_empty() => "[REDACTED]",
        _ => "",
    }
}

/// Strip secrets from free-form process output before it crosses IPC.
pub fn redact_output(text: &str, secrets: &[String]) -> String {
    let mut output = crate::core::security::redact::redact_credentials(text);
    for secret in secrets.iter().filter(|value| !value.is_empty()) {
        output = output.replace(secret.as_str(), "[REDACTED]");
    }
    output
}

fn validate_binary(binary: &str) -> Result<(), String> {
    if !ALLOWED_BINARIES.contains(&binary) {
        return Err(format!("binary is not allowlisted: {binary}"));
    }
    Ok(())
}

fn validate_args<S: AsRef<str>>(args: &[S]) -> Result<(), String> {
    if args.len() > MAX_ARGS {
        return Err("too many CLI arguments".to_string());
    }
    for item in args {
        let arg = item.as_ref();
        if arg.len() > MAX_ARG_LEN {
            return Err("CLI argument exceeds length limit".to_string());
        }
        if arg.chars().any(|c| c.is_control() || c == '\0') {
            return Err("CLI argument contains a control character".to_string());
        }
        let lowered = arg.to_ascii_lowercase();
        if lowered.contains("password=")
            || lowered.contains("passwd")
            || lowered.contains("secret")
            || lowered == "--password"
        {
            return Err("credentials must be supplied through environment variables".to_string());
        }
    }
    Ok(())
}

fn validate_env(env: &BTreeMap<String, String>) -> Result<(), String> {
    const ALLOWED_ENV: [&str; 8] = [
        "PGPASSWORD",
        "MYSQL_PWD",
        "PGUSER",
        "PGHOST",
        "PGPORT",
        "PGDATABASE",
        "PGSSLMODE",
        "TZ",
    ];
    for key in env.keys() {
        if !ALLOWED_ENV.contains(&key.as_str()) {
            return Err(format!("environment variable is not allowed: {key}"));
        }
    }
    Ok(())
}

fn validate_timeout(timeout_ms: Option<u64>) -> Result<u64, String> {
    let value = timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
    if value == 0 || value > MAX_TIMEOUT_MS {
        return Err("CLI timeout must be between 1 and 600000 ms".to_string());
    }
    Ok(value)
}

fn describe_process_error(error: &std::io::Error, secrets: &[String]) -> String {
    redact_output(&error.to_string(), secrets)
}

fn password_env_name(binary: &str) -> Option<&'static str> {
    if binary.starts_with("pg_") {
        Some("PGPASSWORD")
    } else if binary == "mysqldump" {
        Some("MYSQL_PWD")
    } else {
        None
    }
}

/// Execute an allowlisted CLI with strict validation, a bounded timeout and captured output.
/// No shell is involved: arguments are passed as an argv vector.
pub async fn run_native_db_cli(request: NativeCliRequest) -> Result<CliResult, String> {
    validate_binary(&request.binary)?;
    validate_args(&request.args)?;
    validate_env(&request.env)?;

    let timeout_ms = validate_timeout(request.timeout_ms)?;

    let mut command = tokio::process::Command::new(&request.binary);
    command.args(&request.args);
    command.env_clear();
    // Windows programs cannot open sockets without it.
    if cfg!(windows)
        && let Some(root) = std::env::var_os("SystemRoot")
    {
        command.env("SystemRoot", root);
    }
    for (key, value) in &request.env {
        command.env(key, value);
    }
    if let Some(password) = &request.password {
        let name = password_env_name(&request.binary)
            .ok_or_else(|| "password is not supported for this binary".to_string())?;
        if password.contains('\0') {
            return Err("password contains an invalid character".to_string());
        }
        command.env(name, password);
    }

    let secrets = request
        .env
        .iter()
        .filter(|(key, _)| matches!(key.as_str(), "PGPASSWORD" | "MYSQL_PWD"))
        .map(|(_, value)| value.clone())
        .chain(request.password.iter().cloned())
        .collect::<Vec<_>>();

    let output =
        match tokio::time::timeout(Duration::from_millis(timeout_ms), command.output()).await {
            Ok(Ok(output)) => output,
            Ok(Err(error)) => return Err(describe_process_error(&error, &secrets)),
            Err(_) => {
                return Ok(CliResult {
                    ok: false,
                    exit_code: None,
                    stdout: String::new(),
                    stderr: "CLI execution timed out".to_string(),
                });
            }
        };

    Ok(CliResult {
        ok: output.status.success(),
        exit_code: output.status.code(),
        stdout: redact_output(&String::from_utf8_lossy(&output.stdout), &secrets),
        stderr: redact_output(&String::from_utf8_lossy(&output.stderr), &secrets),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_allowlist_rejects_shells_and_arbitrary_binaries() {
        for bad in [
            "rm",
            "bash",
            "sh",
            "/bin/sh",
            "cmd.exe",
            "../pg_dump",
            "PG_DUMP",
            "",
        ] {
            assert!(
                validate_binary(bad).is_err(),
                "accepted dangerous binary: {bad}"
            );
        }
        for good in ALLOWED_BINARIES {
            assert!(
                validate_binary(good).is_ok(),
                "rejected allowlisted binary: {good}"
            );
        }
    }

    #[test]
    fn args_and_env_are_validated() {
        assert!(validate_args(&["-f", "backup.sql"]).is_ok());
        assert!(validate_args(&["--password=hunter2"]).is_err());
        assert!(validate_args(&["--password"]).is_err());
        assert!(validate_args(&["-c\0x"]).is_err());
        assert!(validate_args(&["x".repeat(MAX_ARG_LEN + 1)]).is_err());
        let mut env = BTreeMap::new();
        env.insert("PGPASSWORD".to_string(), "s".to_string());
        assert!(validate_env(&env).is_ok());
        env.insert("LD_PRELOAD".to_string(), "evil.so".to_string());
        assert!(validate_env(&env).is_err());
    }

    #[test]
    fn debug_and_output_redact_secrets() {
        let request = NativeCliRequest {
            binary: "pg_dump".into(),
            args: vec!["-f".into(), "out.sql".into()],
            env: BTreeMap::new(),
            timeout_ms: Some(1000),
            password: Some("hunter2".into()),
        };
        let debug = format!("{request:?}");
        assert!(!debug.contains("hunter2"));
        assert!(debug.contains("[REDACTED]"));
        let output = redact_output(
            "uri postgres://u:hunter2@host/db and hunter2",
            &["hunter2".into()],
        );
        assert!(!output.contains("hunter2"));
        assert!(output.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn run_cli_rejects_non_allowlisted_binary_before_spawning() {
        let request = NativeCliRequest {
            binary: "/bin/sh".into(),
            args: vec!["-c".into(), "echo pwned".into()],
            env: BTreeMap::new(),
            timeout_ms: None,
            password: None,
        };
        let error = run_native_db_cli(request).await.unwrap_err();
        assert!(error.contains("not allowlisted"));
    }

    #[test]
    fn timeout_bounds_are_enforced() {
        assert_eq!(validate_timeout(None).unwrap(), DEFAULT_TIMEOUT_MS);
        assert_eq!(validate_timeout(Some(1000)).unwrap(), 1000);
        assert!(validate_timeout(Some(0)).is_err());
        assert!(validate_timeout(Some(MAX_TIMEOUT_MS + 1)).is_err());
    }

    #[test]
    fn process_errors_are_redacted() {
        let error = std::io::Error::new(std::io::ErrorKind::NotFound, "hunter2 binary missing");
        let text = describe_process_error(&error, &["hunter2".to_string()]);
        assert!(!text.contains("hunter2"));
        assert!(text.contains("[REDACTED]"));
    }
}
