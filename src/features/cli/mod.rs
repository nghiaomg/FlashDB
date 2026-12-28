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
use crate::core::model::driver::ConnectionConfig;
use crate::core::security::read_only;
use crate::features::connections::connection_url::url_to_profile;
use migrations::{Applied, Migration};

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
    check(args, &["--file", "--out"], &["--write"])?;
    let file = option(args, "--file").ok_or("query needs --file <script.sql>")?;
    let sql = std::fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))?;
    let config = connection()?;
    if flag(args, "--write") {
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
    check(args, &["--dir"], &["--status"])?;
    let dir = option(args, "--dir").ok_or("migrate needs --dir <folder>")?;
    let config = connection()?;
    migrations::check_supported(config.driver)?;
    let files = migrations::read_folder(Path::new(dir))?;
    if flag(args, "--status") {
        return block_on(print_status(&config, &files))?;
    }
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
async fn run_write(config: &ConnectionConfig, sql: &str) -> Result<u64, String> {
    let conn = Conn::open(config).await?;
    let results = conn.run_script(sql).await?;
    Ok(results.iter().map(|result| result.output.affected).sum())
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

/// The record table, read: what ran before, as the database has it.
async fn history(config: &ConnectionConfig) -> Result<Vec<Applied>, String> {
    let conn = Conn::open(config).await?;
    conn.run_script(&migrations::table_sql()).await?;
    let rows = conn.run_query(&migrations::select_sql()).await?.rows;
    migrations::applied_from_rows(&rows)
}

/// Runs every pending migration, each in its own transaction with its record,
/// and returns their labels. A failure stops the run; the ones before it stay.
async fn apply(config: &ConnectionConfig, files: &[Migration]) -> Result<Vec<String>, String> {
    let applied = history(config).await?;
    let pending = migrations::plan(files, &applied)?;
    let conn = Conn::open(config).await?;
    let mut labels = Vec::new();
    for migration in pending {
        conn.transaction(&migrations::statements_for(config.driver, migration))
            .await
            .map_err(|error| format!("{}: {error}", migration.label()))?;
        labels.push(migration.label());
    }
    Ok(labels)
}

async fn print_status(config: &ConnectionConfig, files: &[Migration]) -> Result<(), String> {
    let applied = history(config).await?;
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
    if password.is_empty() {
        text
    } else {
        text.replace(&password, "***")
    }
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

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|arg| arg == name)
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let recorded = history(&config).await.unwrap();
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
