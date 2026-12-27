//! The chart and the export of one script's result in the chat.

use crate::app::AppView;
use crate::core::export::{FileFormat, rows_to_csv, rows_to_json, rows_to_xlsx};
use crate::core::model::conversation::{Item, Query};
use crate::core::model::driver::Driver;
use crate::core::security::read_only::is_read_only;
use crate::core::sql::split::split_sql_statements;
use crate::features::query::chart_view::{ChartChoice, ChatCard};
use crate::i18n;
use gpui_kit::*;

/// The file name suggested, without its extension.
const FILE_NAME: &str = "chat-result";

/// Whether an export may run `sql` again to write all its rows: one statement
/// that only reads.
pub(crate) fn can_run_again(driver: Driver, sql: &str) -> bool {
    split_sql_statements(driver, sql).len() == 1 && is_read_only(driver, sql)
}

impl AppView {
    /// The script behind a card of the conversation on screen.
    fn chat_card(&self, card: &ChatCard) -> Option<&Query> {
        let (chat, item, query) = card;
        if *chat != self.chat.current.id {
            return None;
        }
        match self.chat.current.items.get(*item)? {
            Item::Assistant { queries, .. } => queries.get(*query),
            Item::User(_) => None,
        }
    }

    /// Shows or hides the chart of a result card.
    pub(crate) fn toggle_chat_chart(&mut self, card: ChatCard, cx: &mut Context<Self>) {
        if self.chat.charts.remove(&card).is_none() {
            let choice = self
                .chat_card(&card)
                .and_then(|query| ChartChoice::infer(&query.columns, &query.rows));
            if let Some(choice) = choice {
                self.chat.charts.insert(card, choice);
            }
        }
        cx.notify();
    }

    /// Saves a card's result: all of it where its script can run again, else
    /// the rows the card holds.
    pub(crate) fn export_chat_result(
        &mut self,
        card: ChatCard,
        format: FileFormat,
        cx: &mut Context<Self>,
    ) {
        let connection_id = self.chat.current.connection_id.clone();
        let driver = self.table_driver(&connection_id);
        let Some(query) = self.chat_card(&card) else {
            return;
        };
        // A reopened chat holds no rows, only how many there were.
        let partial = (query.rows.len() as u64) < query.row_count;
        if partial && can_run_again(driver, &query.sql) {
            let sql = query.sql.clone();
            return self.export_all(connection_id, sql, FILE_NAME, format, cx);
        }
        let (rows, columns) = (&query.rows, &query.columns);
        let content = match format {
            FileFormat::Csv => Ok(rows_to_csv(rows, columns).into_bytes()),
            FileFormat::Json => Ok(rows_to_json(rows).into_bytes()),
            FileFormat::Xlsx => rows_to_xlsx(rows, columns),
        };
        match content {
            Ok(bytes) => {
                let file = format!("{FILE_NAME}.{}", format.extension());
                self.save_file(&file, bytes, cx);
            }
            Err(error) => {
                self.chat.error = Some(error);
                cx.notify();
            }
        }
    }

    /// What to say when only the first rows of a result can be saved.
    pub(crate) fn chat_export_note(&self, query: &Query) -> Option<String> {
        let driver = self.table_driver(&self.chat.current.connection_id);
        let kept = query.rows.len();
        ((kept as u64) < query.row_count && !can_run_again(driver, &query.sql))
            .then(|| i18n::tv("chat.exportPartial", &[("count", kept.to_string())]))
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` would come with it.
    use super::can_run_again;
    use crate::core::model::driver::Driver;

    #[test]
    fn only_a_single_read_runs_again() {
        assert!(can_run_again(Driver::Postgres, "SELECT * FROM a;"));
        for sql in [
            "SELECT 1; SELECT 2",
            "UPDATE a SET b = 1 RETURNING *",
            "WITH x AS (DELETE FROM a RETURNING *) SELECT * FROM x",
        ] {
            assert!(!can_run_again(Driver::Postgres, sql), "{sql}");
        }
    }
}
