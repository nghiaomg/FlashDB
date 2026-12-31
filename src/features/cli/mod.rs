//! `flashdb query` and `flashdb migrate`: database work from a terminal or a
//! script, with no window. The database is the URL in `FLASHDB_URL`, so the
//! password stays out of the command line and the process list.

pub mod migrations;

use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use crate::core::engine::drivers::Conn;
use crate::core::export::{FileFormat, RowWriter};
use crate::core::model::driver::{ConnectionConfig, Driver};
use crate::core::security::read_only;
use crate::core::sql::split::split_sql_statements;
use crate::features::connections::connection_url::url_to_profile;
use migrations::{Applied, Migration};
use serde_json::Value;

const USAGE: &str = "usage:
  flashdb query --file <script.sql> --out <rows.csv|rows.json|rows.xlsx>
  flashdb query --file <script.sql> --write
  flashdb migrate --dir <folder> [--status]

The database is the URL in FLASHDB_URL, for example postgresql://user@host/db.
Set the variable in the shell or in the CI secrets, not on the command line.";

/// Runs one command and returns the process exit code.
pub fn run(command: &str, args: &[String]) -> i32 {
    let result = match command {
        "query" => query(args),
        "migrate" => migrate(args),
        _ => {
            eprintln!("{USAGE}");
            return 2;
        }
    };
    match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("flashdb {command}: {}", redact(error));
            1
        }
    }
}

fn query(args: &[String]) -> Result<(), String> {
    check(args, &["--file", "--out", "--confirm"], &["--write"])?;
    let file = option(args, "--file").ok_or("query needs --file <script.sql>")?;
    let sql = std::fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))?;
    let config = connection()?;
    if flag(args, "--write") {
        confirmed(args, &config)?;
        let affected = block_on(run_write(&config, &sql))??;
        println!("{affected} row(s) affected");
        return Ok(());
    }
    let out = option(args, "--out").ok_or("query needs --out <file>, or --write")?;
    let written = block_on(query_to_file(&config, &sql, Path::new(out)))??;
    println!("{written} row(s) written to {out}");
    Ok(())
}

fn migrate(args: &[String]) -> Result<(), String> {
    check(args, &["--dir", "--confirm"], &["--status"])?;
    let dir = option(args, "--dir").ok_or("migrate needs --dir <folder>")?;
    let config = connection()?;
    migrations::check_supported(config.driver)?;
    let files = migrations::read_folder(Path::new(dir))?;
    if flag(args, "--status") {
        return block_on(print_status(&config, &files))?;
    }
    confirmed(args, &config)?;
    let applied = block_on(apply(&config, &files))??;
    if applied.is_empty() {
        println!(
            "nothing to apply: {} migration(s) are up to date",
            files.len()
        );
    }
    for label in applied {
        println!("applied {label}");
    }
    Ok(())
}

/// Runs a script that may write, and counts the rows it changed.
///
/// On an engine with transactions the whole script is one transaction, so a
/// failing statement leaves nothing of the script behind.
async fn run_write(config: &ConnectionConfig, sql: &str) -> Result<u64, String> {
    if !config.driver.is_sql() {
        return Err("query runs SQL: use a SQL connection".to_string());
    }
    let statements = split_sql_statements(config.driver, sql);
    let conn = Conn::open(config).await?;
    if config.driver == Driver::ClickHouse {
        let [statement] = statements.as_slice() else {
            return Err(
                "ClickHouse has no transactions, so a script cannot run as one: send one statement per run"
                    .to_string(),
            );
        };
        let results = conn.run_script(statement).await?;
        return Ok(results.iter().map(|result| result.output.affected).sum());
    }
    let affected = conn.transaction(&statements).await?;
    Ok(affected.iter().sum())
}

/// Streams the rows of one read into `out`. The connection is read-only, and
/// the statement is checked first so the refusal names the rule.
async fn query_to_file(config: &ConnectionConfig, sql: &str, out: &Path) -> Result<u64, String> {
    let format = format_for(out)?;
    if !read_only::sql_allowed(config.driver, sql) {
        return Err(read_only::REFUSED.to_string());
    }
    let conn = Conn::open_for_reading(config).await?;
    let writer = RowWriter::create(out, format, Arc::new(AtomicU64::new(0)))?;
    conn.export_rows(sql, writer).await
}

fn format_for(out: &Path) -> Result<FileFormat, String> {
    let extension = out
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("csv") => Ok(FileFormat::Csv),
        Some("json") => Ok(FileFormat::Json),
        Some("xlsx") => Ok(FileFormat::Xlsx),
        _ => Err(format!(
            "{}: the output must end in .csv, .json or .xlsx",
            out.display()
        )),
    }
}

/// The lock `migrate` takes on a server that can grant one, so two runs at
/// once cannot apply a file twice. SQLite and DuckDB lock their file already.
const LOCK_KEY: i64 = 727_001;

async fn lock(conn: &Conn, driver: Driver) -> Result<(), String> {
    match driver {
        Driver::Postgres => conn
            .run_query(&format!("SELECT pg_advisory_lock({LOCK_KEY}) AS locked"))
            .await
            .map(|_| ()),
        Driver::MySql => {
            let rows = conn
                .run_query("SELECT GET_LOCK('flashdb_migrations', 60) AS locked")
                .await?
                .rows;
            let granted = rows
                .first()
                .and_then(|row| row.get("locked"))
                .map(text_of)
                .unwrap_or_default();
            if granted == "1" {
                Ok(())
            } else {
                Err("another migrate run holds the lock: try again when it is done".to_string())
            }
        }
        _ => Ok(()),
    }
}

async fn unlock(conn: &Conn, driver: Driver) -> Result<(), String> {
    match driver {
        Driver::Postgres => conn
            .run_query(&format!(
                "SELECT pg_advisory_unlock({LOCK_KEY}) AS released"
            ))
            .await
            .map(|_| ()),
        Driver::MySql => conn
            .run_query("SELECT RELEASE_LOCK('flashdb_migrations') AS released")
            .await
            .map(|_| ()),
        _ => Ok(()),
    }
}

fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The record table, read: what ran before, as the database has it. Creates
/// the table when it is not there.
async fn history(conn: &Conn) -> Result<Vec<Applied>, String> {
    conn.run_script(&migrations::table_sql()).await?;
    let rows = conn.run_query(&migrations::select_sql()).await?.rows;
    migrations::applied_from_rows(&rows)
}

/// Runs every pending migration under the lock, each in one transaction with
/// its record, and returns their labels. A failure stops the run; the ones
/// before it stay.
async fn apply(config: &ConnectionConfig, files: &[Migration]) -> Result<Vec<String>, String> {
    let conn = Conn::open(config).await?;
    lock(&conn, config.driver).await?;
    let outcome = apply_locked(&conn, config.driver, files).await;
    let released = unlock(&conn, config.driver).await;
    let labels = outcome?;
    released?;
    Ok(labels)
}

async fn apply_locked(
    conn: &Conn,
    driver: Driver,
    files: &[Migration],
) -> Result<Vec<String>, String> {
    let applied = history(conn).await?;
    let pending = migrations::plan(files, &applied)?;
    let mut labels = Vec::new();
    for migration in pending {
        conn.transaction(&migrations::statements_for(driver, migration)?)
            .await
            .map_err(|error| format!("{}: {error}", migration.label()))?;
        labels.push(migration.label());
    }
    Ok(labels)
}

async fn print_status(config: &ConnectionConfig, files: &[Migration]) -> Result<(), String> {
    let conn = Conn::open(config).await?;
    lock(&conn, config.driver).await?;
    let applied = history(&conn).await;
    let released = unlock(&conn, config.driver).await;
    let applied = applied?;
    released?;
    migrations::plan(files, &applied)?;
    for migration in files {
        let state = if applied
            .iter()
            .any(|record| record.version == migration.version)
        {
            "applied"
        } else {
            "pending"
        };
        println!("{state:8} {}", migration.label());
    }
    Ok(())
}

/// The connection named by `FLASHDB_URL`, as a saved profile would hold it.
fn connection() -> Result<ConnectionConfig, String> {
    let url = std::env::var("FLASHDB_URL")
        .map_err(|_| "FLASHDB_URL is not set: give the database URL in it".to_string())?;
    url_to_profile(&url, None)
        .map(|import| import.profile.config)
        .map_err(|_| "FLASHDB_URL is not a connection string this build reads".to_string())
}

/// Keeps the password out of anything printed, errors from drivers included.
fn redact(text: String) -> String {
    let password = std::env::var("FLASHDB_URL")
        .ok()
        .and_then(|url| url_to_profile(&url, None).ok())
        .map(|import| import.profile.config.password)
        .unwrap_or_default();
    // The exact password is removed, and any URL or key=value secret in the
    // text too: a driver may quote a different spelling of the same password.
    let text = if password.is_empty() {
        text
    } else {
        text.replace(&password, "***")
    };
    crate::core::security::redact::redact_credentials(&text)
}

fn block_on<T>(future: impl Future<Output = T>) -> Result<T, String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| error.to_string())?;
    Ok(runtime.block_on(future))
}

/// Rejects an option the command does not know, and a value option left
/// without its value, so a typo does not pass silently.
fn check(args: &[String], values: &[&str], flags: &[&str]) -> Result<(), String> {
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        if values.contains(&arg.as_str()) {
            if rest.next().is_none() {
                return Err(format!("{arg} needs a value"));
            }
        } else if !flags.contains(&arg.as_str()) {
            return Err(format!("unknown option {arg}"));
        }
    }
    Ok(())
}

fn option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|arg| arg == name)
        .and_then(|at| args.get(at + 1))
        .map(String::as_str)
}

/// A write from the command line names the database it changes, and that
/// name must match the one in FLASHDB_URL. The URL carries no environment, so
/// this is the check that stops a write to the wrong database.
fn confirmed(args: &[String], config: &ConnectionConfig) -> Result<(), String> {
    let named = option(args, "--confirm").unwrap_or("");
    if config.database.is_empty() || named != config.database {
        return Err(format!(
            "a write needs --confirm {} : the database named in FLASHDB_URL",
            if config.database.is_empty() {
                "<database>"
            } else {
                config.database.as_str()
            }
        ));
    }
    Ok(())
}

/// Whether `name` is given as a switch. A word that is the value of an option,
/// such as `--out --write`, is a value and does not count as the switch.
fn flag(args: &[String], name: &str) -> bool {
    const VALUE_OPTIONS: [&str; 4] = ["--file", "--out", "--dir", "--confirm"];
    args.iter()
        .enumerate()
        .any(|(at, arg)| arg == name && !(at > 0 && VALUE_OPTIONS.contains(&args[at - 1].as_str())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_must_name_the_database_it_changes() {
        let config = ConnectionConfig {
            database: "shop".into(),
            ..ConnectionConfig::default()
        };
        let argv = |items: &[&str]| {
            items
                .iter()
                .map(|item| item.to_string())
                .collect::<Vec<_>>()
        };
        assert!(confirmed(&argv(&["--write"]), &config).is_err());
        assert!(confirmed(&argv(&["--write", "--confirm", "other"]), &config).is_err());
        assert!(confirmed(&argv(&["--write", "--confirm", "shop"]), &config).is_ok());
        // A value that looks like the switch is not the switch.
        assert!(!flag(&argv(&["--out", "--write"]), "--write"));
        assert!(flag(&argv(&["--file", "a.sql", "--write"]), "--write"));
    }
    use crate::core::model::driver::Driver;
    use serde_json::json;
    use std::path::PathBuf;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("flashdb-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sqlite_config(path: &Path) -> ConnectionConfig {
        ConnectionConfig {
            id: "cli".into(),
            driver: Driver::Sqlite,
            database: path.display().to_string(),
            ..ConnectionConfig::default()
        }
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn unknown_and_unvalued_options_are_refused() {
        let args = |list: &[&str]| list.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        assert!(
            check(
                &args(&["--file", "a.sql", "--write"]),
                &["--file"],
                &["--write"]
            )
            .is_ok()
        );
        assert!(check(&args(&["--fiel", "a.sql"]), &["--file"], &[]).is_err());
        assert!(check(&args(&["--file"]), &["--file"], &[]).is_err());
    }

    #[test]
    fn the_output_format_comes_from_the_extension() {
        assert_eq!(format_for(Path::new("rows.CSV")), Ok(FileFormat::Csv));
        assert_eq!(format_for(Path::new("rows.json")), Ok(FileFormat::Json));
        assert!(format_for(Path::new("rows.txt")).is_err());
    }

    #[test]
    fn a_password_is_never_printed() {
        // Set and unset `FLASHDB_URL` only in this test's own process state.
        // SAFETY: tests here do not read the variable concurrently.
        unsafe { std::env::set_var("FLASHDB_URL", "postgresql://app:s3cret@db/shop") };
        let shown = redact("login failed for app with s3cret".to_string());
        unsafe { std::env::remove_var("FLASHDB_URL") };
        assert_eq!(shown, "login failed for app with ***");
    }

    #[tokio::test]
    async fn migrations_apply_once_and_in_order() {
        let dir = scratch("apply");
        let folder = dir.join("migrations");
        write(
            &folder.join("V001__create_people.sql"),
            "CREATE TABLE people (id INTEGER PRIMARY KEY, name TEXT);\nINSERT INTO people VALUES (1, 'Ann');",
        );
        write(
            &folder.join("V002__add_city.sql"),
            "ALTER TABLE people ADD COLUMN city TEXT;",
        );
        let config = sqlite_config(&dir.join("data.db"));
        let files = migrations::read_folder(&folder).unwrap();

        assert_eq!(
            apply(&config, &files).await.unwrap(),
            ["V001 create_people", "V002 add_city"]
        );
        assert!(apply(&config, &files).await.unwrap().is_empty());

        let conn = Conn::open(&config).await.unwrap();
        let count = conn
            .run_query("SELECT count(*) AS n FROM people")
            .await
            .unwrap();
        assert_eq!(count.rows[0]["n"], json!(1));
    }

    #[tokio::test]
    async fn a_failing_migration_leaves_nothing_of_its_own() {
        let dir = scratch("rollback");
        let folder = dir.join("migrations");
        write(
            &folder.join("V001__first.sql"),
            "CREATE TABLE first (x INTEGER);",
        );
        write(
            &folder.join("V002__broken.sql"),
            "CREATE TABLE ghost (x INTEGER);\nSELECT * FROM no_such_table;",
        );
        let config = sqlite_config(&dir.join("data.db"));
        let files = migrations::read_folder(&folder).unwrap();

        let error = apply(&config, &files).await.unwrap_err();
        assert!(error.starts_with("V002 broken"), "{error}");

        let conn = Conn::open(&config).await.unwrap();
        let ghost = conn
            .run_query("SELECT count(*) AS n FROM sqlite_master WHERE name = 'ghost'")
            .await
            .unwrap();
        assert_eq!(ghost.rows[0]["n"], json!(0));
        let recorded = history(&conn).await.unwrap();
        assert_eq!(
            recorded
                .iter()
                .map(|record| record.version)
                .collect::<Vec<_>>(),
            vec![1]
        );
    }

    #[tokio::test]
    async fn an_edited_applied_migration_stops_the_run() {
        let dir = scratch("edited");
        let folder = dir.join("migrations");
        let file = folder.join("V001__first.sql");
        write(&file, "CREATE TABLE first (x INTEGER);");
        let config = sqlite_config(&dir.join("data.db"));
        apply(&config, &migrations::read_folder(&folder).unwrap())
            .await
            .unwrap();

        write(&file, "CREATE TABLE first (y INTEGER);");
        let error = apply(&config, &migrations::read_folder(&folder).unwrap())
            .await
            .unwrap_err();
        assert!(error.contains("changed after it ran"), "{error}");
    }

    /// Needs a PostgreSQL server: set `FLASHDB_TEST_PG` (password `test`,
    /// database `shop`).
    #[tokio::test]
    #[ignore = "needs a PostgreSQL server"]
    async fn postgres_migrate_lock_excludes_a_second_run() {
        use crate::core::engine::drivers::Conn;
        let config = ConnectionConfig {
            id: "lock".into(),
            driver: Driver::Postgres,
            host: std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG"),
            port: 5432,
            user: "postgres".into(),
            password: "test".into(),
            database: "shop".into(),
            ..ConnectionConfig::default()
        };
        let first = Conn::open(&config).await.unwrap();
        let second = Conn::open(&config).await.unwrap();
        let probe = format!("SELECT pg_try_advisory_lock({LOCK_KEY}) AS locked");

        lock(&first, Driver::Postgres).await.unwrap();
        let held = second.run_query(&probe).await.unwrap().rows;
        assert_eq!(
            text_of(&held[0]["locked"]),
            "false",
            "the lock must be held"
        );

        unlock(&first, Driver::Postgres).await.unwrap();
        let free = second.run_query(&probe).await.unwrap().rows;
        assert_eq!(
            text_of(&free[0]["locked"]),
            "true",
            "the lock must be released"
        );
    }

    /// Needs a MySQL or MariaDB server: set `FLASHDB_TEST_MYSQL`, with user
    /// `flash`, password `test` and database `shop`.
    #[tokio::test]
    #[ignore = "needs a MySQL or MariaDB server"]
    async fn mysql_migrate_lock_excludes_a_second_run() {
        use crate::core::engine::drivers::Conn;
        let config = ConnectionConfig {
            id: "lock".into(),
            driver: Driver::MySql,
            host: std::env::var("FLASHDB_TEST_MYSQL").expect("FLASHDB_TEST_MYSQL"),
            port: 3306,
            user: "flash".into(),
            password: "test".into(),
            database: "shop".into(),
            ..ConnectionConfig::default()
        };
        let first = Conn::open(&config).await.unwrap();
        let second = Conn::open(&config).await.unwrap();
        let probe = "SELECT GET_LOCK('flashdb_migrations', 0) AS locked";

        lock(&first, Driver::MySql).await.unwrap();
        let held = second.run_query(probe).await.unwrap().rows;
        assert_eq!(text_of(&held[0]["locked"]), "0", "the lock must be held");

        unlock(&first, Driver::MySql).await.unwrap();
        let free = second.run_query(probe).await.unwrap().rows;
        assert_eq!(
            text_of(&free[0]["locked"]),
            "1",
            "the lock must be released"
        );
    }

    #[tokio::test]
    async fn a_write_script_is_all_or_nothing() {
        let dir = scratch("atomic");
        let config = sqlite_config(&dir.join("data.db"));
        let setup = Conn::open(&config).await.unwrap();
        setup
            .run_script("CREATE TABLE t (x INTEGER); INSERT INTO t VALUES (1);")
            .await
            .unwrap();
        drop(setup);

        let error = run_write(
            &config,
            "INSERT INTO t VALUES (2);\nINSERT INTO missing VALUES (3);",
        )
        .await
        .unwrap_err();
        assert!(error.contains("missing"), "{error}");

        let conn = Conn::open(&config).await.unwrap();
        let count = conn.run_query("SELECT count(*) AS n FROM t").await.unwrap();
        assert_eq!(
            count.rows[0]["n"],
            json!(1),
            "the first insert must be undone"
        );

        let affected = run_write(
            &config,
            "INSERT INTO t VALUES (2); INSERT INTO t VALUES (3);",
        )
        .await
        .unwrap();
        assert_eq!(affected, 2);
    }

    #[tokio::test]
    async fn a_read_writes_its_rows_and_a_write_is_refused() {
        let dir = scratch("query");
        let config = sqlite_config(&dir.join("data.db"));
        let setup = Conn::open(&config).await.unwrap();
        setup
            .run_script("CREATE TABLE people (id INTEGER, name TEXT); INSERT INTO people VALUES (1, 'Ann'), (2, 'Bình');")
            .await
            .unwrap();
        drop(setup);

        let out = dir.join("rows.csv");
        let written = query_to_file(&config, "SELECT id, name FROM people ORDER BY id", &out)
            .await
            .unwrap();
        assert_eq!(written, 2);
        let text = std::fs::read_to_string(&out).unwrap();
        assert!(text.contains("Ann") && text.contains("Bình"), "{text}");

        let refused = query_to_file(&config, "DELETE FROM people", &dir.join("none.csv"))
            .await
            .unwrap_err();
        assert_eq!(refused, read_only::REFUSED);
    }
}
