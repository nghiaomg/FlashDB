//! Versioned SQL migrations for `flashdb migrate`. A folder holds files named
//! `V<number>__<name>.sql`; each one runs once, in order, inside a transaction
//! together with the row that records it. A file that changes after it ran
//! stops the run: a new change is a new file.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::core::model::driver::Driver;
use crate::core::sql::split::split_sql_statements;

/// The table that records what ran.
pub const TABLE: &str = "flashdb_migrations";

/// One migration file as the folder holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Migration {
    pub version: u64,
    pub name: String,
    pub sql: String,
    pub checksum: String,
    pub file: PathBuf,
}

impl Migration {
    pub fn label(&self) -> String {
        format!("V{:03} {}", self.version, self.name)
    }
}

/// A row of [`TABLE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub version: u64,
    pub name: String,
    pub checksum: String,
}

/// The engines whose DDL and inserts can share one transaction.
pub fn check_supported(driver: Driver) -> Result<(), String> {
    match driver {
        Driver::Postgres | Driver::Sqlite | Driver::DuckDb => Ok(()),
        Driver::MySql => Err(
            "migrate does not run on MySQL: its DDL commits by itself, so a failed step would \
             leave the earlier ones applied"
                .to_string(),
        ),
        Driver::ClickHouse => Err(
            "migrate needs transactions, and ClickHouse has none: a failed step would leave \
             the earlier ones applied"
                .to_string(),
        ),
        other => Err(format!("migrate does not run on {other:?}")),
    }
}

/// `V<digits>__<name>.sql`, where the name is letters, digits, `_` or `-`.
pub fn parse_file_name(file_name: &str) -> Result<(u64, String), String> {
    let stem = file_name
        .strip_suffix(".sql")
        .ok_or_else(|| format!("{file_name}: a migration file ends in .sql"))?;
    let rest = stem
        .strip_prefix('V')
        .ok_or_else(|| format!("{file_name}: a migration file starts with V<number>__"))?;
    let (number, name) = rest
        .split_once("__")
        .ok_or_else(|| format!("{file_name}: expected V<number>__<name>.sql"))?;
    if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(format!("{file_name}: the version must be a number"));
    }
    let version: u64 = number
        .parse()
        .map_err(|_| format!("{file_name}: the version is too large"))?;
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
    {
        return Err(format!(
            "{file_name}: the name may hold only letters, digits, _ and -"
        ));
    }
    Ok((version, name.to_string()))
}

/// SHA-256 of the file's text, in hex. Line endings count as LF and a byte
/// order mark does not count: a checkout that rewrites line endings must not
/// look like an edited migration.
pub fn checksum(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let normalized = text.replace("\r\n", "\n");
    Sha256::digest(normalized.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Every migration in the folder, in version order. Two files with one
/// version, or a name that does not parse, stop the run.
pub fn read_folder(dir: &Path) -> Result<Vec<Migration>, String> {
    let entries = std::fs::read_dir(dir).map_err(|error| format!("{}: {error}", dir.display()))?;
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| error.to_string())?;
        let file_name = entry.file_name().to_string_lossy().to_string();
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        // A link would be followed to a file the folder does not hold, and a
        // migration named .SQL would be skipped silently: both stop the run.
        if kind.is_symlink() {
            return Err(format!(
                "{file_name}: a migration may not be a symbolic link"
            ));
        }
        if !kind.is_file() {
            continue;
        }
        if file_name.to_ascii_lowercase().ends_with(".sql") && !file_name.ends_with(".sql") {
            return Err(format!(
                "{file_name}: a migration file name ends in lower-case .sql"
            ));
        }
        let file = entry.path();
        if !file_name.ends_with(".sql") {
            continue;
        }
        let (version, name) = parse_file_name(&file_name)?;
        let sql =
            std::fs::read_to_string(&file).map_err(|error| format!("{file_name}: {error}"))?;
        let checksum = checksum(&sql);
        found.push(Migration {
            version,
            name,
            sql,
            checksum,
            file,
        });
    }
    found.sort_by_key(|migration| migration.version);
    for pair in found.windows(2) {
        if pair[0].version == pair[1].version {
            return Err(format!(
                "two files have version {}: {} and {}",
                pair[0].version,
                pair[0].file.display(),
                pair[1].file.display()
            ));
        }
    }
    Ok(found)
}

/// The migrations still to run, in order. Refuses when an applied file has
/// changed or is gone, or when a file older than the newest applied one has
/// not run: the database would not match the folder's history.
pub fn plan<'a>(files: &'a [Migration], applied: &[Applied]) -> Result<Vec<&'a Migration>, String> {
    for record in applied {
        match files.iter().find(|file| file.version == record.version) {
            None => {
                return Err(format!(
                    "V{:03} {} ran, but its file is gone from the folder",
                    record.version, record.name
                ));
            }
            Some(file) if file.checksum != record.checksum => {
                return Err(format!(
                    "{} changed after it ran; put the change in a new migration",
                    file.label()
                ));
            }
            Some(_) => {}
        }
    }
    let newest = applied.iter().map(|record| record.version).max();
    let pending: Vec<&Migration> = files
        .iter()
        .filter(|file| !applied.iter().any(|record| record.version == file.version))
        .collect();
    if let Some(newest) = newest
        && let Some(late) = pending.iter().find(|file| file.version < newest)
    {
        return Err(format!(
            "{} is older than the newest applied migration (V{newest:03}); \
             renumber it or run the folder's history in order",
            late.label()
        ));
    }
    Ok(pending)
}

/// Creates the record table if it is not there.
pub fn table_sql() -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {TABLE} (\
         version VARCHAR(40) PRIMARY KEY, \
         name VARCHAR(200) NOT NULL, \
         checksum VARCHAR(64) NOT NULL, \
         applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP NOT NULL)"
    )
}

pub fn select_sql() -> String {
    format!("SELECT version, name, checksum FROM {TABLE} ORDER BY version")
}

/// The statements of one migration, its record included, for one transaction.
/// A file may not end or open the transaction itself: the run owns it, and a
/// COMMIT inside a file would leave the rest of it outside.
pub fn statements_for(driver: Driver, migration: &Migration) -> Result<Vec<String>, String> {
    let mut statements = split_sql_statements(driver, &migration.sql);
    for statement in &statements {
        let word = statement
            .trim_start()
            .split(|c: char| !c.is_ascii_alphabetic())
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        if [
            "BEGIN",
            "START",
            "COMMIT",
            "END",
            "ROLLBACK",
            "SAVEPOINT",
            "RELEASE",
        ]
        .contains(&word.as_str())
        {
            return Err(format!(
                "{}: a migration may not control its transaction ({word})",
                migration.label()
            ));
        }
    }
    statements.push(format!(
        "INSERT INTO {TABLE} (version, name, checksum) VALUES ('{:03}', '{}', '{}')",
        migration.version, migration.name, migration.checksum
    ));
    Ok(statements)
}

/// Reads the rows of [`select_sql`].
pub fn applied_from_rows(rows: &[Map<String, Value>]) -> Result<Vec<Applied>, String> {
    rows.iter()
        .map(|row| {
            let text = |key: &str| {
                row.get(key)
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| format!("{TABLE} has no text in {key}"))
            };
            let version = text("version")?;
            Ok(Applied {
                version: version.parse().map_err(|_| {
                    format!("{TABLE} holds a version that is not a number: {version}")
                })?,
                name: text("name")?,
                checksum: text("checksum")?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(version: u64, name: &str, sql: &str) -> Migration {
        Migration {
            version,
            name: name.to_string(),
            sql: sql.to_string(),
            checksum: checksum(sql),
            file: PathBuf::from(format!("V{version}__{name}.sql")),
        }
    }

    fn record(migration: &Migration) -> Applied {
        Applied {
            version: migration.version,
            name: migration.name.clone(),
            checksum: migration.checksum.clone(),
        }
    }

    #[test]
    fn a_file_name_gives_its_version_and_name() {
        assert_eq!(
            parse_file_name("V001__create_users.sql"),
            Ok((1, "create_users".to_string()))
        );
        assert_eq!(parse_file_name("V12__add-index.sql").unwrap().0, 12);
        for bad in [
            "create_users.sql",
            "V1_create.sql",
            "Vx__name.sql",
            "V1__.sql",
            "V1__drop table.sql",
            "V1__name.txt",
        ] {
            assert!(parse_file_name(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn line_endings_and_a_byte_order_mark_do_not_change_the_checksum() {
        let lf = "CREATE TABLE a (x INT);\nINSERT INTO a VALUES (1);\n";
        let crlf = lf.replace('\n', "\r\n");
        let bom = format!("\u{feff}{lf}");
        assert_eq!(checksum(lf), checksum(&crlf));
        assert_eq!(checksum(lf), checksum(&bom));
        assert_ne!(checksum(lf), checksum("CREATE TABLE a (y INT);\n"));
    }

    #[test]
    fn a_checksum_is_the_sha256_of_the_text() {
        assert_eq!(
            checksum("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn pending_migrations_come_in_order_and_applied_ones_are_skipped() {
        let first = file(1, "one", "CREATE TABLE a (x INT);");
        let second = file(2, "two", "CREATE TABLE b (x INT);");
        let third = file(3, "three", "CREATE TABLE c (x INT);");
        let files = vec![first.clone(), second.clone(), third.clone()];
        let pending = plan(&files, &[record(&first)]).unwrap();
        let labels: Vec<String> = pending.iter().map(|m| m.label()).collect();
        assert_eq!(labels, ["V002 two", "V003 three"]);
        assert!(
            plan(&files, &[record(&first), record(&second), record(&third)])
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_changed_applied_file_stops_the_run() {
        let first = file(1, "one", "CREATE TABLE a (x INT);");
        let mut applied = record(&first);
        applied.checksum = checksum("CREATE TABLE a (y INT);");
        let error = plan(std::slice::from_ref(&first), &[applied]).unwrap_err();
        assert!(error.contains("changed after it ran"), "{error}");
    }

    #[test]
    fn a_missing_applied_file_stops_the_run() {
        let first = file(1, "one", "CREATE TABLE a (x INT);");
        let error = plan(&[], &[record(&first)]).unwrap_err();
        assert!(error.contains("file is gone"), "{error}");
    }

    #[test]
    fn a_file_older_than_the_applied_history_is_refused() {
        let one = file(1, "one", "SELECT 1;");
        let five = file(5, "five", "SELECT 5;");
        let three = file(3, "three", "SELECT 3;");
        let error = plan(
            &[one.clone(), three, five.clone()],
            &[record(&one), record(&five)],
        )
        .unwrap_err();
        assert!(error.contains("older than the newest"), "{error}");
    }

    #[test]
    fn a_migration_and_its_record_share_one_transaction() {
        let migration = file(
            7,
            "add_people",
            "CREATE TABLE p (x INT);\nINSERT INTO p VALUES (1);",
        );
        let statements = statements_for(Driver::Sqlite, &migration).expect("plain DDL");
        assert_eq!(statements.len(), 3);
        assert_eq!(
            statements[2],
            format!(
                "INSERT INTO {TABLE} (version, name, checksum) VALUES ('007', 'add_people', '{}')",
                migration.checksum
            )
        );
    }

    #[test]
    fn clickhouse_is_refused_for_migrations() {
        assert!(check_supported(Driver::ClickHouse).is_err());
        assert!(check_supported(Driver::Postgres).is_ok());
        assert!(check_supported(Driver::Redis).is_err());
    }
}

#[cfg(test)]
mod transaction_rules_tests {
    use super::*;

    fn migration(sql: &str) -> Migration {
        Migration {
            version: 1,
            name: "a".into(),
            sql: sql.into(),
            checksum: "x".into(),
            file: PathBuf::from("V001__a.sql"),
        }
    }

    #[test]
    fn a_file_cannot_commit_or_roll_back_on_its_own() {
        for sql in [
            "COMMIT;",
            "rollback;",
            "BEGIN; CREATE TABLE t (id int);",
            "START TRANSACTION;",
        ] {
            assert!(
                statements_for(Driver::Postgres, &migration(sql)).is_err(),
                "{sql}"
            );
        }
        assert!(statements_for(Driver::Postgres, &migration("CREATE TABLE t (id int);")).is_ok());
    }

    #[test]
    fn mysql_is_refused_because_its_ddl_commits() {
        assert!(check_supported(Driver::MySql).is_err());
        assert!(check_supported(Driver::Postgres).is_ok());
    }
}
