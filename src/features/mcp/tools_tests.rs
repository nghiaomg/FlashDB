use super::*;
use crate::core::model::profile::Profile;
use std::fs;

/// A folder of its own with a settings file, gone when dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(tag: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("flashdb-mcp-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Folder(path)
    }

    fn settings(&self) -> PathBuf {
        self.0.join("flashdb.json")
    }

    /// Saves `configs`, sharing those named in `shared`.
    fn save(&self, configs: &[ConnectionConfig], shared: &[&str], share_rows: bool) {
        let store = Store::open(self.settings()).unwrap();
        let profiles: Vec<Profile> = configs
            .iter()
            .map(|config| Profile {
                config: config.clone(),
                ..Profile::default()
            })
            .collect();
        prefs::set_connections(&store, &profiles);
        let access = McpAccess {
            connections: shared.iter().map(|id| id.to_string()).collect(),
            share_rows,
        };
        prefs::set_mcp(&store, &access);
    }

    fn tools(&self) -> Tools {
        Tools::new(self.settings(), false)
    }

    fn log(&self) -> Vec<Entry> {
        mcp_log::read(&mcp_log::path(&self.settings()))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn duck(folder: &Folder) -> ConnectionConfig {
    let file = folder.0.join("shop.duckdb");
    let database = duckdb::Connection::open(&file).unwrap();
    database
        .execute_batch(
            "CREATE TABLE users (id INTEGER PRIMARY KEY, email VARCHAR, password VARCHAR);
             INSERT INTO users VALUES (1, 'an@shop.test', 'hunter2-secret');",
        )
        .unwrap();
    ConnectionConfig {
        id: "duck".into(),
        name: "Shop".into(),
        driver: Driver::DuckDb,
        database: file.to_string_lossy().into_owned(),
        ..ConnectionConfig::default()
    }
}

fn other() -> ConnectionConfig {
    ConnectionConfig {
        id: "private".into(),
        name: "Payroll".into(),
        driver: Driver::Postgres,
        host: "127.0.0.1".into(),
        user: "payroll_admin".into(),
        password: "s3cret-payroll".into(),
        ..ConnectionConfig::default()
    }
}

async fn call(tools: &Tools, name: &str, arguments: Value) -> Result<String, String> {
    tools.call(name, &arguments).await
}

async fn run(tools: &Tools, connection: &str, query: &str) -> Result<String, String> {
    let arguments = json!({ "connection": connection, "query": query });
    call(tools, "run_query", arguments).await
}

#[tokio::test]
async fn only_shared_connections_are_known() {
    let folder = Folder::new("shared");
    let configs = [duck(&folder), other()];
    folder.save(&configs, &[], false);
    let tools = folder.tools();
    let none = call(&tools, "list_connections", json!({})).await.unwrap();
    assert_eq!(none, NOT_SHARED);
    assert_eq!(
        run(&tools, "Shop", "SELECT 1").await,
        Err(NOT_SHARED.into())
    );

    // What the app changes holds for the next call.
    folder.save(&configs, &["duck"], false);
    let list = call(&tools, "list_connections", json!({})).await.unwrap();
    assert!(
        list.starts_with(r#"[{"connection":"Shop","engine":"DuckDB"}]"#),
        "{list}"
    );
    for hidden in ["Payroll", "payroll_admin", "s3cret-payroll", "shop.duckdb"] {
        assert!(!list.contains(hidden), "{list}");
    }
    let refused = run(&tools, "Payroll", "SELECT 1").await.unwrap_err();
    assert!(refused.ends_with("Shared: Shop"), "{refused}");
}

#[tokio::test]
async fn values_go_only_when_the_user_allows_it_and_passwords_never() {
    let folder = Folder::new("rows");
    let config = duck(&folder);
    folder.save(std::slice::from_ref(&config), &["duck"], false);
    let tools = folder.tools();

    let schema = call(&tools, "describe_database", json!({ "connection": "shop" }))
        .await
        .unwrap();
    assert!(
        schema.contains("main.users (id INTEGER PK, email VARCHAR, password VARCHAR)"),
        "{schema}"
    );

    let saved = fs::read(folder.settings()).unwrap();
    let hidden = run(&tools, "Shop", "SELECT * FROM users").await.unwrap();
    assert!(
        hidden.contains("1 rows with columns: id, email, password"),
        "{hidden}"
    );
    assert!(!hidden.contains("an@shop.test"), "{hidden}");
    // Reading changes nothing of the app's.
    assert_eq!(fs::read(folder.settings()).unwrap(), saved);

    folder.save(std::slice::from_ref(&config), &["duck"], true);
    let shown = run(&tools, "Shop", "SELECT * FROM users").await.unwrap();
    assert!(
        shown.starts_with(r#"{"columns":["id","email","password"],"rows":[[1,"an@shop.test","#),
        "{shown}"
    );
    assert!(!shown.contains("hunter2-secret"), "{shown}");
}

#[tokio::test]
async fn nothing_is_written_and_no_other_file_is_read() {
    let folder = Folder::new("guard");
    let config = duck(&folder);
    let secret = folder.0.join("secret.csv");
    fs::write(&secret, "value\nfrom-another-file\n").unwrap();
    folder.save(std::slice::from_ref(&config), &["duck"], true);
    let tools = folder.tools();
    let secret = secret.to_string_lossy();

    for query in [
        "DELETE FROM users".to_string(),
        "DROP TABLE users".to_string(),
        "SELECT 1; UPDATE users SET email = 'x'".to_string(),
        "ATTACH ':memory:' AS other".to_string(),
        format!("SELECT * FROM read_csv('{secret}')"),
        format!("SELECT * FROM '{secret}'"),
    ] {
        let refused = run(&tools, "Shop", &query).await.unwrap_err();
        assert!(!refused.contains("from-another-file"), "{query}: {refused}");
    }
    let left = run(&tools, "Shop", "SELECT count(*) AS n FROM users")
        .await
        .unwrap();
    assert_eq!(left, r#"{"columns":["n"],"rows":[["1"]]}"#);

    // The engine refuses as well, should a check above ever miss one.
    let conn = Conn::open_for_reading(&config).await.unwrap();
    for query in [
        format!("SELECT * FROM read_csv('{secret}')"),
        "DELETE FROM users".to_string(),
    ] {
        let error = conn.run_query(&query).await.map(|_| ()).unwrap_err();
        assert!(!error.contains("from-another-file"), "{query}: {error}");
    }

    let log = folder.log();
    assert_eq!(log.len(), 7);
    assert_eq!(log[0].connection, "Shop · MCP");
    assert_eq!(log[0].rows, Some(1));
    assert!(log[1..].iter().all(|entry| entry.error.is_some()));
}

#[tokio::test]
async fn a_long_answer_is_cut() {
    let folder = Folder::new("long");
    let config = duck(&folder);
    folder.save(std::slice::from_ref(&config), &["duck"], true);
    let tools = folder.tools();
    let many = run(&tools, "Shop", "SELECT * FROM range(1000)")
        .await
        .unwrap();
    assert!(
        many.ends_with("Only the first 200 rows are here. Narrow the query to see others."),
        "{many}"
    );
    assert!(many.contains(r#"["199"]]}"#), "{many}");
    let wide = run(&tools, "Shop", "SELECT repeat('x', 5000) AS big")
        .await
        .unwrap();
    assert!(wide.len() < 600, "{}", wide.len());
}

/// The same against a server, whose errors quote values and account names.
#[tokio::test]
#[ignore = "needs PostgreSQL: set FLASHDB_TEST_PG"]
async fn a_server_tells_no_accounts_and_takes_no_writes() {
    let folder = Folder::new("pg");
    let config = ConnectionConfig {
        id: "pg".into(),
        name: "postgres at home".into(),
        driver: Driver::Postgres,
        host: std::env::var("FLASHDB_TEST_PG").expect("FLASHDB_TEST_PG"),
        port: 5432,
        database: "shop".into(),
        user: "postgres".into(),
        password: "test".into(),
        ..ConnectionConfig::default()
    };
    folder.save(std::slice::from_ref(&config), &["pg"], true);
    let tools = folder.tools();
    let list = call(&tools, "list_connections", json!({})).await.unwrap();
    // The account's name is cut out of the connection's.
    assert!(!list.contains("postgres at"), "{list}");
    let name = "[hidden] at home";
    assert!(list.contains(name), "{list}");

    let schema = call(&tools, "describe_database", json!({ "connection": name }))
        .await
        .unwrap();
    assert!(schema.starts_with("PostgreSQL."), "{schema}");
    for query in [
        "SELECT rolpassword FROM pg_authid",
        "SELECT * FROM pg_shadow",
        "CREATE TABLE mcp_probe (id int)",
        "SELECT pg_read_file('postgresql.conf')",
        "SELECT current_user AS me",
    ] {
        assert!(run(&tools, name, query).await.is_err(), "{query}");
    }
    // An account's name in a row is cut out as well.
    let note = run(&tools, name, "SELECT 'run by postgres' AS note")
        .await
        .unwrap();
    assert!(
        note.contains("run by") && !note.contains("postgres"),
        "{note}"
    );
    // A failure while running quotes the value it met; the app hears the kind.
    let query = "SELECT CAST(v AS int) FROM (VALUES ('card-4111')) AS t(v)";
    let failed = run(&tools, name, query).await.unwrap_err();
    assert!(
        failed.contains("SQLSTATE 22P02") && !failed.contains("card-4111"),
        "{failed}"
    );
    let unknown = run(&tools, name, "SELECT nope FROM pg_class")
        .await
        .unwrap_err();
    assert!(unknown.contains("nope"), "{unknown}");

    // A password that no longer works is not quoted back.
    let stale = ConnectionConfig {
        password: "wrong-password".into(),
        ..config
    };
    folder.save(&[stale], &["pg"], true);
    let error = run(&tools, name, "SELECT 1").await.unwrap_err();
    assert!(
        !error.contains("postgres") && !error.contains("wrong-password"),
        "{error}"
    );
}

#[tokio::test]
#[ignore = "needs Redis: set FLASHDB_TEST_REDIS"]
async fn redis_is_read_and_not_written() {
    let folder = Folder::new("redis");
    let config = ConnectionConfig {
        id: "redis".into(),
        name: "Cache".into(),
        driver: Driver::Redis,
        host: std::env::var("FLASHDB_TEST_REDIS").expect("FLASHDB_TEST_REDIS"),
        port: 6379,
        ..ConnectionConfig::default()
    };
    let setup = Conn::open(&config).await.unwrap();
    let key = format!("mcpprobe:{}", std::process::id());
    setup.run_query(&format!("SET {key} kept")).await.unwrap();
    folder.save(std::slice::from_ref(&config), &["redis"], true);
    let tools = folder.tools();

    let schema = call(
        &tools,
        "describe_database",
        json!({ "connection": "Cache" }),
    )
    .await
    .unwrap();
    assert!(
        schema.starts_with("Redis.") && schema.contains("mcpprobe:"),
        "{schema}"
    );
    let value = run(&tools, "Cache", &format!("GET {key}")).await.unwrap();
    assert!(value.contains("kept"), "{value}");
    for query in [
        format!("DEL {key}"),
        "CONFIG GET *".to_string(),
        "ACL LIST".to_string(),
    ] {
        assert!(run(&tools, "Cache", &query).await.is_err(), "{query}");
    }
    assert!(
        run(&tools, "Cache", &format!("GET {key}"))
            .await
            .unwrap()
            .contains("kept")
    );
    setup.run_query(&format!("DEL {key}")).await.unwrap();
}

#[tokio::test]
#[ignore = "needs MySQL or MariaDB: set FLASHDB_TEST_MYSQL"]
async fn mysql_is_read_and_its_accounts_stay_unknown() {
    let folder = Folder::new("mysql");
    let config = ConnectionConfig {
        id: "my".into(),
        name: "Orders".into(),
        driver: Driver::MySql,
        host: std::env::var("FLASHDB_TEST_MYSQL").expect("FLASHDB_TEST_MYSQL"),
        port: 3306,
        database: "shop".into(),
        user: "flash".into(),
        password: "test".into(),
        ..ConnectionConfig::default()
    };
    folder.save(std::slice::from_ref(&config), &["my"], true);
    let tools = folder.tools();
    let schema = call(
        &tools,
        "describe_database",
        json!({ "connection": "Orders" }),
    )
    .await
    .unwrap();
    assert!(schema.starts_with("MySQL."), "{schema}");
    let one = run(&tools, "Orders", "SELECT 1 AS one").await.unwrap();
    assert_eq!(one, r#"{"columns":["one"],"rows":[["1"]]}"#);
    for query in [
        "SELECT * FROM mysql.user",
        "SELECT User FROM information_schema.USER_PRIVILEGES",
        "CREATE TABLE mcp_probe (id int)",
        "SELECT LOAD_FILE('/etc/passwd')",
    ] {
        assert!(run(&tools, "Orders", query).await.is_err(), "{query}");
    }
    let note = run(&tools, "Orders", "SELECT 'made by flash' AS note")
        .await
        .unwrap();
    assert!(
        note.contains("made by") && !note.contains("by flash"),
        "{note}"
    );
}
