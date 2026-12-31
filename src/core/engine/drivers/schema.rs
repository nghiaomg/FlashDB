//! Listing schemas, tables, columns and keys, and reading a table's rows.

use super::{Conn, ConnKind};
use crate::core::model::driver::Driver;
use crate::core::model::query::QueryOutput;
use serde_json::{Map, Value, json};

fn aliased(driver: Driver, name: &str) -> String {
    format!(
        "{name} AS {}",
        crate::core::sql::quote::quote_ident(driver, name)
    )
}

fn clause(value: Option<&str>) -> Result<String, String> {
    match crate::core::sql::quote::validate_sql_fragment("joinClause", value)? {
        Some(text) => Ok(format!(" {text}")),
        None => Ok(String::new()),
    }
}

fn where_suffix(value: Option<&str>) -> Result<String, String> {
    match crate::core::sql::quote::validate_sql_fragment("whereClause", value)? {
        Some(text) => Ok(format!(" WHERE {text}")),
        None => Ok(String::new()),
    }
}

fn single_column_strings(out: &QueryOutput) -> Vec<String> {
    out.rows
        .iter()
        .filter_map(|row| row.values().next())
        .map(|value| match value {
            Value::String(text) => text.clone(),
            other => other.to_string(),
        })
        .collect()
}

/// The tables and views of a SQLite file, which all sit in its `main` schema.
/// Internal tables (`sqlite_*`) are left out.
const SQLITE_TABLES: &str = "SELECT 'main' AS table_schema, name AS table_name, \
    CASE type WHEN 'view' THEN 'VIEW' ELSE 'BASE TABLE' END AS table_type \
    FROM sqlite_master WHERE type IN ('table', 'view') AND substr(name, 1, 7) <> 'sqlite_' \
    ORDER BY table_type, table_name";

impl Conn {
    pub async fn schemas(&self) -> Result<Vec<String>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return session.databases().await,
            ConnKind::Redis(session) => return session.schemas().await,
            _ => {}
        }
        let sql = match self.driver() {
            Driver::Postgres => "SELECT schema_name FROM information_schema.schemata WHERE schema_name NOT IN ('pg_catalog', 'information_schema') AND schema_name NOT LIKE 'pg_toast%' ORDER BY schema_name".to_string(),
            Driver::MySql => "SELECT schema_name FROM information_schema.schemata WHERE schema_name NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys') ORDER BY schema_name".to_string(),
            // Every catalog has its own `main`: each name once.
            Driver::DuckDb => "SELECT DISTINCT schema_name FROM information_schema.schemata WHERE schema_name NOT IN ('information_schema', 'pg_catalog') ORDER BY schema_name".to_string(),
            // A SQLite file is one database, whose tables all sit in `main`.
            Driver::Sqlite => return Ok(vec!["main".to_string()]),
            // ClickHouse calls its schemas databases.
            Driver::ClickHouse => "SELECT name FROM system.databases ORDER BY name".to_string(),
            Driver::MongoDb | Driver::Redis => unreachable!(),
        };
        let out = self.run_query(&sql).await?;
        Ok(single_column_strings(&out))
    }

    /// The databases the server holds. Each one can be opened on the same server.
    pub async fn databases(&self) -> Result<Vec<String>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return session.databases().await,
            ConnKind::Redis(session) => return session.databases().await,
            _ => {}
        }
        let sql = match self.driver() {
            Driver::Postgres => {
                "SELECT datname FROM pg_database WHERE NOT datistemplate AND datallowconn ORDER BY datname"
            }
            Driver::MySql => {
                "SELECT schema_name FROM information_schema.schemata WHERE schema_name NOT IN ('information_schema', 'mysql', 'performance_schema', 'sys') ORDER BY schema_name"
            }
            // ClickHouse's databases are its schemas, which the tree already lists.
            Driver::ClickHouse => return self.schemas().await,
            // A DuckDB connection is one file: there is no server to switch databases on.
            Driver::DuckDb | Driver::Sqlite => {
                return Err(
                    "A file-based database has no other databases on its server to switch to"
                        .to_string(),
                );
            }
            Driver::MongoDb | Driver::Redis => unreachable!(),
        };
        let out = self.run_query(sql).await?;
        Ok(single_column_strings(&out))
    }

    pub async fn tables(&self, schema: &str) -> Result<Vec<Map<String, Value>>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return session.tables(schema).await,
            ConnKind::Redis(session) => return session.tables(schema).await,
            _ => {}
        }
        if self.driver() == Driver::Sqlite {
            if schema != "main" {
                return Ok(Vec::new());
            }
            return Ok(self.run_query(SQLITE_TABLES).await?.rows);
        }
        if self.driver() == Driver::ClickHouse {
            let sql = format!(
                "SELECT database AS table_schema, name AS table_name, \
                 if(engine LIKE '%View', 'VIEW', 'BASE TABLE') AS table_type \
                 FROM system.tables WHERE database = {} ORDER BY table_type, table_name",
                crate::core::sql::quote::string_literal(Driver::ClickHouse, schema)
            );
            return Ok(self.run_query(&sql).await?.rows);
        }
        let driver = self.driver();
        let columns = ["table_schema", "table_name", "table_type"]
            .iter()
            .map(|name| aliased(driver, name))
            .collect::<Vec<_>>()
            .join(", ");
        let sql = format!(
            "SELECT {columns} FROM information_schema.tables WHERE table_schema = {} ORDER BY table_type, table_name",
            crate::core::sql::quote::string_literal(driver, schema)
        );
        let out = self.run_query(&sql).await?;
        Ok(out.rows)
    }

    pub async fn columns(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return session.columns(schema, table).await,
            ConnKind::Redis(session) => return session.columns(schema, table).await,
            _ => {}
        }
        if self.driver() == Driver::Sqlite {
            if schema != "main" {
                return Ok(Vec::new());
            }
            let sql = format!(
                "SELECT name AS column_name, type AS data_type, \
                 CASE WHEN \"notnull\" = 0 THEN 'YES' ELSE 'NO' END AS is_nullable, \
                 dflt_value AS column_default, NULL AS character_maximum_length, \
                 cid + 1 AS ordinal_position FROM pragma_table_info({}) ORDER BY cid",
                crate::core::sql::quote::string_literal(Driver::Sqlite, table)
            );
            return Ok(self.run_query(&sql).await?.rows);
        }
        if self.driver() == Driver::ClickHouse {
            let sql = format!(
                "SELECT name AS column_name, type AS data_type, \
                 if(type LIKE 'Nullable(%', 'YES', 'NO') AS is_nullable, \
                 nullIf(default_expression, '') AS column_default, \
                 NULL AS character_maximum_length \
                 FROM system.columns WHERE database = {} AND table = {}",
                crate::core::sql::quote::string_literal(Driver::ClickHouse, schema),
                crate::core::sql::quote::string_literal(Driver::ClickHouse, table)
            );
            // The server keeps no column position, so the table's order is numbered here.
            let mut rows = self.run_query(&sql).await?.rows;
            for (index, row) in rows.iter_mut().enumerate() {
                row.insert("ordinal_position".to_string(), Value::from(index + 1));
            }
            return Ok(rows);
        }
        let driver = self.driver();
        let columns = [
            "column_name",
            "data_type",
            "is_nullable",
            "column_default",
            "character_maximum_length",
            "ordinal_position",
        ]
        .iter()
        .map(|name| aliased(driver, name))
        .collect::<Vec<_>>()
        .join(", ");
        let sql = format!(
            "SELECT {columns} FROM information_schema.columns WHERE table_schema = {} AND table_name = {} ORDER BY ordinal_position",
            crate::core::sql::quote::string_literal(driver, schema),
            crate::core::sql::quote::string_literal(driver, table)
        );
        let out = self.run_query(&sql).await?;
        Ok(out.rows)
    }

    /// Functions and procedures of a schema, as `name`, `kind` (`function` or
    /// `procedure`) and `arguments`. Engines without them list none.
    pub async fn routines(&self, schema: &str) -> Result<Vec<Map<String, Value>>, String> {
        let driver = self.driver();
        let sql = match driver {
            Driver::Postgres => format!(
                "SELECT p.proname AS name, CASE WHEN p.prokind = 'p' THEN 'procedure' ELSE 'function' END AS kind, \
                 pg_get_function_identity_arguments(p.oid) AS arguments \
                 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                 WHERE n.nspname = {} AND p.prokind IN ('f', 'p') ORDER BY name, arguments",
                crate::core::sql::quote::string_literal(driver, schema)
            ),
            Driver::MySql => format!(
                "SELECT routine_name AS name, LOWER(routine_type) AS kind, '' AS arguments \
                 FROM information_schema.routines WHERE routine_schema = {} ORDER BY name",
                crate::core::sql::quote::string_literal(driver, schema)
            ),
            _ => return Ok(Vec::new()),
        };
        Ok(self.run_query(&sql).await?.rows)
    }

    /// Triggers of a schema, as the `table_name` they are on and their `name`.
    pub async fn triggers(&self, schema: &str) -> Result<Vec<Map<String, Value>>, String> {
        let driver = self.driver();
        let sql = match driver {
            Driver::Postgres => format!(
                "SELECT c.relname AS table_name, t.tgname AS name \
                 FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
                 JOIN pg_namespace n ON n.oid = c.relnamespace \
                 WHERE n.nspname = {} AND NOT t.tgisinternal ORDER BY table_name, name",
                crate::core::sql::quote::string_literal(driver, schema)
            ),
            Driver::MySql => format!(
                "SELECT event_object_table AS table_name, trigger_name AS name \
                 FROM information_schema.triggers WHERE trigger_schema = {} ORDER BY table_name, name",
                crate::core::sql::quote::string_literal(driver, schema)
            ),
            Driver::Sqlite => "SELECT tbl_name AS table_name, name AS name FROM sqlite_master WHERE type = 'trigger' ORDER BY table_name, name".to_string(),
            _ => return Ok(Vec::new()),
        };
        Ok(self.run_query(&sql).await?.rows)
    }

    /// The definition of a view, function, procedure or trigger. A table's
    /// `CREATE TABLE` is read by the transfer module, which knows its layout.
    pub async fn object_source(
        &self,
        kind: &str,
        schema: &str,
        table: &str,
        name: &str,
    ) -> Result<String, String> {
        let driver = self.driver();
        let lit = |value: &str| crate::core::sql::quote::string_literal(driver, value);
        match driver {
            Driver::Postgres => {
                let sql = match kind {
                    "view" => format!(
                        "SELECT 'CREATE OR REPLACE VIEW ' || quote_ident(n.nspname) || '.' || quote_ident(c.relname) || ' AS' || chr(10) || pg_get_viewdef(c.oid, true) AS src \
                         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
                         WHERE n.nspname = {} AND c.relname = {} AND c.relkind = 'v'",
                        lit(schema),
                        lit(name)
                    ),
                    "function" | "procedure" => format!(
                        "SELECT pg_get_functiondef(p.oid) AS src \
                         FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace \
                         WHERE n.nspname = {} AND p.proname = {} ORDER BY p.oid",
                        lit(schema),
                        lit(name)
                    ),
                    "trigger" => format!(
                        "SELECT pg_get_triggerdef(t.oid) AS src \
                         FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid \
                         JOIN pg_namespace n ON n.oid = c.relnamespace \
                         WHERE n.nspname = {} AND c.relname = {} AND t.tgname = {} AND NOT t.tgisinternal",
                        lit(schema),
                        lit(table),
                        lit(name)
                    ),
                    other => return Err(format!("No source for a {other} here")),
                };
                let out = self.run_query(&sql).await?;
                let parts: Vec<&str> = out
                    .rows
                    .iter()
                    .filter_map(|row| row.get("src").and_then(Value::as_str))
                    .collect();
                if parts.is_empty() {
                    Err("The object was not found".to_string())
                } else {
                    Ok(parts.join("\n\n"))
                }
            }
            Driver::MySql => {
                let keyword = match kind {
                    "view" => "VIEW",
                    "function" => "FUNCTION",
                    "procedure" => "PROCEDURE",
                    "trigger" => "TRIGGER",
                    other => return Err(format!("No source for a {other} here")),
                };
                let target = crate::core::sql::quote::quote_qualified(driver, &[schema, name]);
                let out = self
                    .run_query(&format!("SHOW CREATE {keyword} {target}"))
                    .await?;
                out.rows
                    .first()
                    .and_then(|row| {
                        row.iter()
                            .find(|(key, _)| {
                                key.starts_with("Create ")
                                    || key.as_str() == "SQL Original Statement"
                            })
                            .and_then(|(_, value)| value.as_str().map(str::to_string))
                    })
                    .ok_or_else(|| "The object was not found".to_string())
            }
            Driver::Sqlite => {
                let kind = match kind {
                    "view" | "trigger" => kind,
                    other => return Err(format!("No source for a {other} here")),
                };
                let out = self
                    .run_query(&format!(
                        "SELECT sql AS src FROM sqlite_master WHERE type = {} AND name = {}",
                        lit(kind),
                        lit(name)
                    ))
                    .await?;
                out.rows
                    .first()
                    .and_then(|row| row.get("src"))
                    .and_then(|value| value.as_str().map(str::to_string))
                    .ok_or_else(|| "The object was not found".to_string())
            }
            Driver::ClickHouse => {
                if !matches!(kind, "table" | "view") {
                    return Err(format!("No source for a {kind} here"));
                }
                let ConnKind::ClickHouse(session) = &self.inner else {
                    return Err("This needs a ClickHouse connection".to_string());
                };
                let object = format!(
                    "{}.{}",
                    crate::core::sql::quote::quote_ident(driver, schema),
                    crate::core::sql::quote::quote_ident(driver, name)
                );
                session
                    .raw_text(&format!("SHOW CREATE TABLE {object} FORMAT TSVRaw"))
                    .await
            }
            _ => Err("This engine has no source for this object".to_string()),
        }
    }

    pub async fn indexes(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return session.indexes(schema, table).await,
            ConnKind::Redis(session) => return session.indexes(schema, table).await,
            _ => {}
        }
        let driver = self.driver();
        let sql = match driver {
            // A SQLite index is listed with the columns it covers, as CREATE INDEX would read.
            Driver::Sqlite => format!(
                "SELECT il.name AS indexname, \
                 'CREATE ' || CASE WHEN il.\"unique\" THEN 'UNIQUE ' ELSE '' END || 'INDEX ' || il.name \
                 || ' ON ' || {table} || ' (' || group_concat(ii.name, ', ') || ')' AS indexdef \
                 FROM pragma_index_list({table}) AS il JOIN pragma_index_info(il.name) AS ii \
                 GROUP BY il.name ORDER BY il.name",
                table = crate::core::sql::quote::string_literal(driver, table)
            ),
            // ClickHouse's index is its sorting key, which orders the rows on disk.
            Driver::ClickHouse => format!(
                "SELECT 'ORDER BY' AS indexname, sorting_key AS indexdef FROM system.tables \
                 WHERE database = {} AND name = {} AND sorting_key != ''",
                crate::core::sql::quote::string_literal(driver, schema),
                crate::core::sql::quote::string_literal(driver, table)
            ),
            Driver::Postgres => format!(
                "SELECT indexname, indexdef FROM pg_indexes WHERE schemaname = {} AND tablename = {} ORDER BY indexname",
                crate::core::sql::quote::string_literal(driver, schema),
                crate::core::sql::quote::string_literal(driver, table)
            ),
            Driver::MySql => format!(
                "SELECT index_name AS {}, CONCAT('CREATE ', IF(non_unique = 0, 'UNIQUE ', ''), 'INDEX ', index_name, ' ON ', table_name, ' (', GROUP_CONCAT(column_name ORDER BY seq_in_index SEPARATOR ', '), ')') AS {} FROM information_schema.statistics WHERE table_schema = {} AND table_name = {} GROUP BY index_name, non_unique, table_name ORDER BY index_name",
                crate::core::sql::quote::quote_ident(driver, "indexname"),
                crate::core::sql::quote::quote_ident(driver, "indexdef"),
                crate::core::sql::quote::string_literal(driver, schema),
                crate::core::sql::quote::string_literal(driver, table)
            ),
            Driver::DuckDb => format!(
                "SELECT index_name AS {}, sql AS {} FROM duckdb_indexes() WHERE schema_name = {} AND table_name = {} ORDER BY index_name",
                crate::core::sql::quote::quote_ident(driver, "indexname"),
                crate::core::sql::quote::quote_ident(driver, "indexdef"),
                crate::core::sql::quote::string_literal(driver, schema),
                crate::core::sql::quote::string_literal(driver, table)
            ),
            Driver::MongoDb | Driver::Redis => unreachable!(),
        };
        match self.run_query(&sql).await {
            Ok(out) => Ok(out.rows),
            Err(_) if driver == Driver::DuckDb => Ok(Vec::new()),
            Err(err) => Err(err),
        }
    }

    /// The keys of a Redis database that match `pattern`, up to the listing cap.
    pub async fn redis_keys(
        &self,
        schema: &str,
        pattern: Option<&str>,
    ) -> Result<crate::core::engine::redis_driver::KeyListing, String> {
        match &self.inner {
            ConnKind::Redis(session) => session.key_listing(schema, pattern).await,
            _ => Err("this connection is not a Redis server".to_string()),
        }
    }

    /// The type and expiry of one Redis key. Only Redis has key expiry as a
    /// property of a table row, so other drivers refuse.
    pub async fn redis_key_info(
        &self,
        schema: &str,
        key: &str,
    ) -> Result<crate::core::engine::redis_driver::KeyInfo, String> {
        match &self.inner {
            ConnKind::Redis(session) => session.key_info(schema, key).await,
            _ => Err("this connection is not a Redis server".to_string()),
        }
    }

    pub async fn redis_server_overview(
        &self,
    ) -> Result<crate::core::engine::redis_server::ServerOverview, String> {
        match &self.inner {
            ConnKind::Redis(session) => session.server_overview().await,
            _ => Err("this connection is not a Redis server".to_string()),
        }
    }

    pub async fn primary_keys(
        &self,
        schema: &str,
        table: &str,
    ) -> Result<Vec<Map<String, Value>>, String> {
        match &self.inner {
            ConnKind::Mongo(session) => return session.primary_keys(schema, table).await,
            ConnKind::Redis(session) => return session.primary_keys(schema, table).await,
            _ => {}
        }
        if self.driver() == Driver::Sqlite {
            if schema != "main" {
                return Ok(Vec::new());
            }
            let sql = format!(
                "SELECT name AS column_name FROM pragma_table_info({}) WHERE pk > 0 ORDER BY pk",
                crate::core::sql::quote::string_literal(Driver::Sqlite, table)
            );
            return Ok(self.run_query(&sql).await?.rows);
        }
        if self.driver() == Driver::ClickHouse {
            let sql = format!(
                "SELECT name AS column_name FROM system.columns \
                 WHERE database = {} AND table = {} AND is_in_primary_key = 1",
                crate::core::sql::quote::string_literal(Driver::ClickHouse, schema),
                crate::core::sql::quote::string_literal(Driver::ClickHouse, table)
            );
            return Ok(self.run_query(&sql).await?.rows);
        }
        let driver = self.driver();
        let sql = format!(
            "SELECT kcu.column_name AS {} FROM information_schema.table_constraints tc JOIN information_schema.key_column_usage kcu ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema AND tc.table_name = kcu.table_name WHERE tc.constraint_type = 'PRIMARY KEY' AND tc.table_schema = {} AND tc.table_name = {} ORDER BY kcu.ordinal_position",
            crate::core::sql::quote::quote_ident(driver, "column_name"),
            crate::core::sql::quote::string_literal(driver, schema),
            crate::core::sql::quote::string_literal(driver, table)
        );
        let mut rows = self.run_query(&sql).await?.rows;
        if rows.is_empty() && driver == Driver::Postgres {
            let type_sql = format!(
                "SELECT table_type AS {} FROM information_schema.tables WHERE table_schema = {} AND table_name = {}",
                crate::core::sql::quote::quote_ident(driver, "table_type"),
                crate::core::sql::quote::string_literal(driver, schema),
                crate::core::sql::quote::string_literal(driver, table)
            );
            if let Ok(out) = self.run_query(&type_sql).await {
                let table_type = out
                    .rows
                    .first()
                    .and_then(|row| row.get("table_type"))
                    .and_then(|value| value.as_str())
                    .unwrap_or_default();
                if table_type == "BASE TABLE" || table_type == "PARTITIONED TABLE" {
                    let mut map = Map::new();
                    map.insert("column_name".to_string(), json!("ctid"));
                    rows.push(map);
                }
            }
        }
        Ok(rows)
    }

    pub async fn count(
        &self,
        schema: &str,
        table: &str,
        where_clause: Option<&str>,
        join_clause: Option<&str>,
    ) -> Result<i64, String> {
        match &self.inner {
            ConnKind::Mongo(session) => {
                return session
                    .count(schema, table, where_clause, join_clause)
                    .await;
            }
            ConnKind::Redis(session) => {
                return session
                    .count(schema, table, where_clause, join_clause)
                    .await;
            }
            _ => {}
        }
        let driver = self.driver();
        let join = clause(join_clause)?;
        let filter = where_suffix(where_clause)?;
        let sql = format!(
            "SELECT COUNT(*) AS {} FROM {}{join}{filter}",
            crate::core::sql::quote::quote_ident(driver, "total"),
            crate::core::sql::quote::quote_qualified(driver, &[schema, table])
        );
        let out = self.run_query(&sql).await?;
        Ok(out
            .rows
            .first()
            .and_then(|row| row.get("total").or_else(|| row.values().next()))
            .map(crate::core::pg_values::parse_pg_count)
            .unwrap_or(0))
    }

    /// The `SELECT` behind a table's rows, filtered and sorted, without a page.
    #[allow(clippy::too_many_arguments)]
    pub fn preview_sql(
        &self,
        schema: &str,
        table: &str,
        order_by: Option<&str>,
        order_dir: &str,
        where_clause: Option<&str>,
        select_fields: Option<&[String]>,
        join_clause: Option<&str>,
        tie_breakers: &[String],
    ) -> Result<String, String> {
        let driver = self.driver();
        let select_clause = match select_fields {
            Some(fields) if !fields.is_empty() => fields
                .iter()
                .map(|field| {
                    if field.contains('.') {
                        let parts: Vec<&str> = field.split('.').collect();
                        format!(
                            "{} AS {}",
                            crate::core::sql::quote::quote_qualified(driver, &parts),
                            crate::core::sql::quote::quote_ident(driver, field)
                        )
                    } else {
                        crate::core::sql::quote::quote_ident(driver, field)
                    }
                })
                .collect::<Vec<_>>()
                .join(", "),
            _ => "*".to_string(),
        };
        let join = clause(join_clause)?;
        let filter = where_suffix(where_clause)?;
        let mut order = crate::core::sql::quote::order_by_clause(driver, order_by, order_dir)
            .unwrap_or_default();
        // The key settles ties, so that two pages never hold the same row.
        let direction = if order_dir.eq_ignore_ascii_case("DESC") {
            "DESC"
        } else {
            "ASC"
        };
        for column in tie_breakers {
            let parts: Vec<&str> = column.split('.').collect();
            let lead = if order.is_empty() { " ORDER BY" } else { "," };
            order.push_str(&format!(
                "{lead} {} {direction}",
                crate::core::sql::quote::quote_qualified(driver, &parts)
            ));
        }
        Ok(format!(
            "SELECT {select_clause} FROM {}{join}{filter}{order}",
            crate::core::sql::quote::quote_qualified(driver, &[schema, table])
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn preview(
        &self,
        schema: &str,
        table: &str,
        limit: i64,
        offset: i64,
        order_by: Option<&str>,
        order_dir: &str,
        where_clause: Option<&str>,
        select_fields: Option<&[String]>,
        join_clause: Option<&str>,
        tie_breakers: &[String],
    ) -> Result<QueryOutput, String> {
        match &self.inner {
            ConnKind::Mongo(session) => {
                return session
                    .preview(
                        schema,
                        table,
                        limit,
                        offset,
                        order_by,
                        order_dir,
                        where_clause,
                        select_fields,
                        join_clause,
                    )
                    .await;
            }
            ConnKind::Redis(session) => {
                return session
                    .preview(
                        schema,
                        table,
                        limit,
                        offset,
                        order_by,
                        order_dir,
                        where_clause,
                        select_fields,
                        join_clause,
                    )
                    .await;
            }
            _ => {}
        }
        let safe_limit = limit.clamp(1, 1000);
        let safe_offset = offset.max(0);
        let sql = self.preview_sql(
            schema,
            table,
            order_by,
            order_dir,
            where_clause,
            select_fields,
            join_clause,
            tie_breakers,
        )?;
        let sql = format!("{sql} LIMIT {safe_limit} OFFSET {safe_offset}");
        let mut out = self.run_query(&sql).await?;
        out.fields.retain(|field| field.name != "ctid");
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_fragment_helpers_reject_stacked_statements() {
        assert_eq!(clause(None).unwrap(), "");
        assert_eq!(where_suffix(None).unwrap(), "");
        assert_eq!(where_suffix(Some("id > 10")).unwrap(), " WHERE id > 10");
        assert!(clause(Some("JOIN t ON t.id = a.id")).is_ok());
        assert!(where_suffix(Some("1=1; DROP TABLE users")).is_err());
        assert!(clause(Some("JOIN t ON 1=1; DELETE FROM users")).is_err());
        assert!(where_suffix(Some("id = 1 -- comment")).is_err());
    }
}
