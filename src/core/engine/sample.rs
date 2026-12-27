//! The sample database offered to someone who has none yet: a small shop, in a
//! DuckDB file on this computer.

use std::path::Path;

const SCHEMA: &str = "
CREATE TABLE customers (
    id INTEGER PRIMARY KEY, name VARCHAR NOT NULL, email VARCHAR NOT NULL,
    city VARCHAR NOT NULL, joined_on DATE NOT NULL);
CREATE TABLE products (
    id INTEGER PRIMARY KEY, name VARCHAR NOT NULL, category VARCHAR NOT NULL,
    price DECIMAL(10, 2) NOT NULL);
CREATE TABLE orders (
    id INTEGER PRIMARY KEY, customer_id INTEGER NOT NULL REFERENCES customers(id),
    ordered_on DATE NOT NULL, status VARCHAR NOT NULL);
CREATE TABLE order_items (
    order_id INTEGER NOT NULL REFERENCES orders(id),
    product_id INTEGER NOT NULL REFERENCES products(id),
    quantity INTEGER NOT NULL, price DECIMAL(10, 2) NOT NULL);

INSERT INTO customers
SELECT i,
    (['An', 'Bình', 'Chi', 'Dũng', 'Emma', 'Liam', 'Mai', 'Noah'])[1 + i % 8]
        || ' ' || (['Nguyễn', 'Trần', 'Lê', 'Smith', 'Garcia'])[1 + i % 5],
    'customer' || i || '@example.com',
    (['Hà Nội', 'Đà Nẵng', 'TP. Hồ Chí Minh', 'Huế', 'Cần Thơ'])[1 + (i * 3) % 5],
    DATE '2025-01-01' + CAST((i * 11) % 360 AS INTEGER)
FROM range(1, 41) t(i);

INSERT INTO products VALUES
    (1, 'Cà phê rang xay', 'Đồ uống', 8.50), (2, 'Trà sen', 'Đồ uống', 6.00),
    (3, 'Sổ tay da', 'Văn phòng', 12.90), (4, 'Bút máy', 'Văn phòng', 24.00),
    (5, 'Đèn bàn', 'Nhà cửa', 31.50), (6, 'Cốc gốm', 'Nhà cửa', 9.75),
    (7, 'Balo du lịch', 'Du lịch', 45.00), (8, 'Bình giữ nhiệt', 'Du lịch', 18.20);

INSERT INTO orders
SELECT i, 1 + (i * 7) % 40, DATE '2026-01-01' + CAST((i * 13) % 330 AS INTEGER),
    (['paid', 'paid', 'paid', 'shipped', 'shipped', 'cancelled'])[1 + (i * 5) % 6]
FROM range(1, 201) t(i);

INSERT INTO order_items
SELECT o.id, p.id, 1 + (o.id + p.id) % 3, p.price
FROM orders o JOIN products p ON (o.id * 7 + p.id * 3) % 5 = 0;
";

/// Makes the sample database at `path`, unless it is there already, so that
/// changes tried on it stay.
pub fn create(path: &Path) -> Result<(), String> {
    if path.exists() {
        return Ok(());
    }
    // Built aside and moved in: a half-made file must not pass for the sample.
    let making = path.with_extension("making");
    let _ = std::fs::remove_file(&making);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|error| error.to_string())?;
    }
    let connection = duckdb::Connection::open(&making).map_err(|error| error.to_string())?;
    connection
        .execute_batch(&format!("{SCHEMA}\nCHECKPOINT;"))
        .map_err(|error| error.to_string())?;
    connection.close().map_err(|(_, error)| error.to_string())?;
    std::fs::rename(&making, path).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::create;

    #[test]
    fn the_sample_has_rows_and_is_not_made_twice() {
        let folder = std::env::temp_dir().join(format!("flashdb-sample-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        let path = folder.join("sample.duckdb");
        create(&path).expect("made");
        let count = |table: &str| -> i64 {
            let connection = duckdb::Connection::open(&path).expect("open");
            connection
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .expect("count")
        };
        assert_eq!(count("customers"), 40);
        assert_eq!(count("products"), 8);
        assert_eq!(count("orders"), 200);
        assert!(count("order_items") > 200);
        duckdb::Connection::open(&path)
            .expect("open")
            .execute_batch("DELETE FROM order_items")
            .expect("change");
        create(&path).expect("kept");
        assert_eq!(count("order_items"), 0);
        let _ = std::fs::remove_dir_all(folder);
    }
}
