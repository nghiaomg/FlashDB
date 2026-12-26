//! Native database CLI runner, active-query cancellation registry and persistent
//! scheduled-task store. All public entry points fail closed and never leak secrets
//! through arguments, logs, error strings or `Debug` output.

use crate::backend::store::Store;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;
use tokio::sync::{Mutex, broadcast, oneshot};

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
const SCHEDULE_KEY: &str = "preferences.scheduledTasks";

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
    let mut output = crate::backend::db::redact_credentials(text);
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

/// One registered query and the channel used to signal its cancellation.
pub struct QueryRegistration {
    pub query_id: String,
    pub connection_id: String,
    pub kill_sql: Option<String>,
    cancel: Option<oneshot::Sender<()>>,
}

impl fmt::Debug for QueryRegistration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueryRegistration")
            .field("query_id", &self.query_id)
            .field("connection_id", &self.connection_id)
            .field("kill_sql", &self.kill_sql)
            .finish_non_exhaustive()
    }
}

/// Emitted when a query is cancelled so the driver layer can issue an engine kill.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct QueryCancellation {
    pub query_id: String,
    pub connection_id: String,
    pub kill_sql: Option<String>,
}

pub struct ActiveQueryRegistry {
    active: Mutex<BTreeMap<String, QueryRegistration>>,
    signals: broadcast::Sender<QueryCancellation>,
}

impl ActiveQueryRegistry {
    pub fn new() -> Self {
        let (signals, _) = broadcast::channel(64);
        Self {
            active: Mutex::new(BTreeMap::new()),
            signals,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<QueryCancellation> {
        self.signals.subscribe()
    }

    /// Register an in-flight query; superseding an existing id cancels the old query.
    pub async fn register(
        &self,
        query_id: String,
        connection_id: String,
        backend_pid: Option<i32>,
    ) -> Result<oneshot::Receiver<()>, String> {
        if query_id.trim().is_empty()
            || query_id.len() > 256
            || query_id.chars().any(|c| c.is_control())
        {
            return Err("invalid query id".to_string());
        }
        if connection_id.trim().is_empty() || connection_id.chars().any(|c| c.is_control()) {
            return Err("invalid connection id".to_string());
        }
        let (tx, rx) = oneshot::channel();
        let kill_sql = backend_pid.map(|pid| format!("SELECT pg_cancel_backend({pid})"));
        let mut active = self.active.lock().await;
        if let Some(previous) = active.insert(
            query_id.clone(),
            QueryRegistration {
                query_id: query_id.clone(),
                connection_id,
                kill_sql,
                cancel: Some(tx),
            },
        ) {
            if let Some(cancel) = previous.cancel {
                let _ = cancel.send(());
            }
        }
        Ok(rx)
    }

    /// Cancel a query by id. Returns false for unknown/already-cancelled ids.
    pub async fn cancel(&self, query_id: &str) -> bool {
        let registration = self.active.lock().await.remove(query_id);
        let Some(registration) = registration else {
            return false;
        };
        let signalled = registration
            .cancel
            .map(|cancel| cancel.send(()).is_ok())
            .unwrap_or(false);
        if signalled {
            let _ = self.signals.send(QueryCancellation {
                query_id: registration.query_id,
                connection_id: registration.connection_id,
                kill_sql: registration.kill_sql,
            });
        }
        signalled
    }

    pub async fn ids(&self) -> Vec<String> {
        self.active.lock().await.keys().cloned().collect()
    }
}

/// A scheduled task definition persisted as JSON under `preferences.scheduledTasks`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScheduledTask {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub payload: String,
    pub due_at_ms: i64,
    #[serde(default)]
    pub interval_ms: Option<i64>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub last_run_ms: Option<i64>,
}

fn default_enabled() -> bool {
    true
}

fn validate_task(task: &ScheduledTask) -> Result<(), String> {
    if task.id.trim().is_empty() || task.id.len() > 256 {
        return Err("invalid scheduled task id".to_string());
    }
    if task.name.trim().is_empty() || task.name.len() > 512 {
        return Err("invalid scheduled task name".to_string());
    }
    if task.due_at_ms <= 0 {
        return Err("scheduled task due time must be positive".to_string());
    }
    if let Some(interval) = task.interval_ms {
        if interval <= 0 {
            return Err("scheduled task interval must be positive".to_string());
        }
    }
    Ok(())
}

fn load_tasks(store: &Store) -> Vec<ScheduledTask> {
    serde_json::from_value::<Vec<ScheduledTask>>(store.get(SCHEDULE_KEY)).unwrap_or_default()
}

fn save_tasks(store: &Store, tasks: &[ScheduledTask]) -> Result<(), String> {
    let value = serde_json::to_value(tasks).map_err(|error| error.to_string())?;
    store.set(SCHEDULE_KEY, value)
}

pub fn upsert_scheduled_task(store: &Store, task: ScheduledTask) -> Result<(), String> {
    validate_task(&task)?;
    let mut tasks = load_tasks(store);
    if let Some(existing) = tasks.iter_mut().find(|item| item.id == task.id) {
        *existing = task;
    } else {
        tasks.push(task);
    }
    save_tasks(store, &tasks)
}

pub fn list_scheduled_tasks(store: &Store) -> Vec<ScheduledTask> {
    load_tasks(store)
}

pub fn remove_scheduled_task(store: &Store, id: &str) -> Result<bool, String> {
    let tasks = load_tasks(store);
    let original_len = tasks.len();
    let next: Vec<_> = tasks.into_iter().filter(|task| task.id != id).collect();
    let removed = next.len() < original_len;
    save_tasks(store, &next)?;
    Ok(removed)
}

/// Tasks whose next due time has arrived; repeating tasks are advanced after execution
/// by `mark_task_run`.
pub fn due_scheduled_tasks(store: &Store, now_ms: i64) -> Vec<ScheduledTask> {
    load_tasks(store)
        .into_iter()
        .filter(|task| {
            task.enabled
                && task.due_at_ms <= now_ms
                && task
                    .last_run_ms
                    .map(|last| task.due_at_ms > last)
                    .unwrap_or(true)
        })
        .collect()
}

pub fn mark_task_run(store: &Store, id: &str, now_ms: i64) -> Result<bool, String> {
    let mut tasks = load_tasks(store);
    let Some(task) = tasks.iter_mut().find(|task| task.id == id) else {
        return Ok(false);
    };
    task.last_run_ms = Some(now_ms);
    if let Some(interval) = task.interval_ms {
        task.due_at_ms = now_ms + interval;
    }
    save_tasks(store, &tasks)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(tag: &str) -> std::path::PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("m58-{}-{}-{}.json", tag, std::process::id(), stamp))
    }

    fn task(id: &str, due: i64) -> ScheduledTask {
        ScheduledTask {
            id: id.to_string(),
            name: format!("task {id}"),
            payload: "SELECT 1".to_string(),
            due_at_ms: due,
            interval_ms: None,
            enabled: true,
            last_run_ms: None,
        }
    }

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

    #[tokio::test]
    async fn query_registration_and_cancellation_signal_delivery() {
        let registry = ActiveQueryRegistry::new();
        assert!(!registry.cancel("missing").await);
        let rx = registry
            .register("q1".into(), "c1".into(), Some(123))
            .await
            .unwrap();
        assert_eq!(registry.ids().await, vec!["q1".to_string()]);
        let mut signals = registry.subscribe();
        assert!(registry.cancel("q1").await);
        assert!(rx.await.is_ok(), "cancel signal must reach the query task");
        let signal = signals.recv().await.unwrap();
        assert_eq!(signal.query_id, "q1");
        assert_eq!(
            signal.kill_sql.as_deref(),
            Some("SELECT pg_cancel_backend(123)")
        );
        assert!(
            !registry.cancel("q1").await,
            "duplicate cancellation must report false"
        );
    }

    #[tokio::test]
    async fn duplicate_registration_cancels_previous_query() {
        let registry = ActiveQueryRegistry::new();
        let first = registry
            .register("q1".into(), "c1".into(), None)
            .await
            .unwrap();
        let _second = registry
            .register("q1".into(), "c1".into(), None)
            .await
            .unwrap();
        assert!(first.await.is_ok(), "superseded query must be signalled");
        assert_eq!(registry.ids().await.len(), 1);
    }

    #[tokio::test]
    async fn invalid_query_ids_are_rejected() {
        let registry = ActiveQueryRegistry::new();
        assert!(
            registry
                .register("".into(), "c1".into(), None)
                .await
                .is_err()
        );
        assert!(
            registry
                .register("q\n1".into(), "c1".into(), None)
                .await
                .is_err()
        );
        assert!(
            registry
                .register("q1".into(), "".into(), None)
                .await
                .is_err()
        );
    }

    #[test]
    fn scheduled_task_crud_and_due_evaluation() {
        let path = temp_path("scheduler");
        let store = Store::open(path.clone()).unwrap();
        assert!(list_scheduled_tasks(&store).is_empty());

        upsert_scheduled_task(&store, task("a", 100)).unwrap();
        upsert_scheduled_task(&store, task("b", 200)).unwrap();
        assert_eq!(list_scheduled_tasks(&store).len(), 2);

        upsert_scheduled_task(
            &store,
            ScheduledTask {
                name: "renamed".into(),
                ..task("a", 100)
            },
        )
        .unwrap();
        assert_eq!(list_scheduled_tasks(&store).len(), 2);
        assert_eq!(list_scheduled_tasks(&store)[0].name, "renamed");

        let due = due_scheduled_tasks(&store, 150);
        assert_eq!(
            due.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            vec!["a"]
        );
        assert!(mark_task_run(&store, "a", 150).unwrap());
        assert!(due_scheduled_tasks(&store, 150).is_empty());

        assert!(remove_scheduled_task(&store, "a").unwrap());
        assert!(!remove_scheduled_task(&store, "a").unwrap());
        assert_eq!(list_scheduled_tasks(&store).len(), 1);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn invalid_scheduled_tasks_are_rejected() {
        let path = temp_path("invalid-task");
        let store = Store::open(path.clone()).unwrap();
        let bad = ScheduledTask {
            id: "".into(),
            ..task("x", 100)
        };
        assert!(upsert_scheduled_task(&store, bad).is_err());
        let bad = ScheduledTask {
            due_at_ms: 0,
            ..task("x", 100)
        };
        assert!(upsert_scheduled_task(&store, bad).is_err());
        let bad = ScheduledTask {
            interval_ms: Some(-1),
            ..task("x", 100)
        };
        assert!(upsert_scheduled_task(&store, bad).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn repeating_task_reschedules_after_run() {
        let path = temp_path("repeat");
        let store = Store::open(path.clone()).unwrap();
        let repeating = ScheduledTask {
            interval_ms: Some(1000),
            ..task("r", 100)
        };
        upsert_scheduled_task(&store, repeating).unwrap();
        assert_eq!(due_scheduled_tasks(&store, 150).len(), 1);
        mark_task_run(&store, "r", 150).unwrap();
        assert!(due_scheduled_tasks(&store, 150).is_empty());
        assert_eq!(due_scheduled_tasks(&store, 1200).len(), 1);
        let _ = std::fs::remove_file(path);
    }
}
