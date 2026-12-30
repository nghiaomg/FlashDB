//! Writing all the rows of a read to a file the user picks, while the app
//! stays usable. One export runs at a time.

use crate::app::{AppView, run_backend};
use crate::core::export::FileFormat;
use crate::core::service::{self, ExportProgress, ExportRows};
use crate::i18n;
use crate::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::*;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

/// The key `query_cancel` stops an export by.
const RUN_KEY: &str = "export";
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
/// How much of the bar the sweep covers while the total is not known.
const SWEEP_WIDTH: f32 = 0.3;
const SWEEP_EVERY: Duration = Duration::from_millis(1400);

pub struct ExportJob {
    id: u64,
    pub file: SharedString,
    /// Rows read so far, kept or not.
    pub rows: u64,
    /// Rows the export writes, once they are counted. The rows of a query are
    /// not counted before they are written, so for those this stays `None`.
    pub total: Option<u64>,
    /// What came of it, once it has ended.
    pub outcome: Option<Result<SharedString, SharedString>>,
}

impl ExportJob {
    pub fn running(&self) -> bool {
        self.outcome.is_none()
    }

    /// The rows written as a share of the total, at most 1.
    fn share(&self) -> Option<f32> {
        self.total
            .map(|total| (self.rows as f32 / total.max(1) as f32).min(1.0))
    }

    /// The rows written as a percentage of the total, at most 100.
    fn percent(&self) -> Option<u64> {
        self.total
            .map(|total| (self.rows.saturating_mul(100) / total.max(1)).min(100))
    }

    /// What the banner says while the export runs.
    fn running_text(&self) -> SharedString {
        let file = self.file.to_string();
        let count = self.rows.to_string();
        match (self.total, self.percent()) {
            (Some(total), Some(percent)) => i18n::tv(
                "export.running_of",
                &[
                    ("file", file),
                    ("count", count),
                    ("total", total.to_string()),
                    ("percent", percent.to_string()),
                ],
            )
            .into(),
            _ => i18n::tv("export.running", &[("file", file), ("count", count)]).into(),
        }
    }
}

impl AppView {
    fn export_busy(&mut self, cx: &mut Context<Self>) -> bool {
        let busy = self.export.as_ref().is_some_and(ExportJob::running);
        if busy {
            self.set_status(i18n::t("export.busy"));
            cx.notify();
        }
        busy
    }

    /// Asks where to save, then writes every row `rows` reads. `name` is the
    /// file name suggested, without its extension.
    pub fn export_all(
        &mut self,
        connection_id: String,
        rows: ExportRows,
        name: &str,
        format: FileFormat,
        cx: &mut Context<Self>,
    ) {
        if self.export_busy(cx) {
            return;
        }
        let directory = dirs::download_dir()
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("."));
        let suggested = format!("{name}.{}", format.extension());
        let picked = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(path))) = picked.await {
                let _ = this.update(cx, |this, cx| {
                    this.start_export(connection_id, rows, path, format, cx)
                });
            }
        })
        .detach();
    }

    pub(crate) fn start_export(
        &mut self,
        connection_id: String,
        rows: ExportRows,
        path: PathBuf,
        format: FileFormat,
        cx: &mut Context<Self>,
    ) {
        // Another may have started while the save dialog was open.
        if self.export_busy(cx) {
            return;
        }
        self.export_runs += 1;
        let id = self.export_runs;
        let file = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.export = Some(ExportJob {
            id,
            file: file.into(),
            rows: 0,
            total: None,
            outcome: None,
        });
        cx.notify();

        let progress = ExportProgress::default();
        let seen = progress.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PROGRESS_EVERY).await;
                let running = this.update(cx, |this, cx| {
                    let job = this
                        .export
                        .as_mut()
                        .filter(|job| job.id == id && job.running());
                    let running = job.is_some();
                    if let Some(job) = job {
                        job.rows = seen.written.load(Ordering::Relaxed);
                        job.total = match seen.total.load(Ordering::Relaxed) {
                            0 => None,
                            total => Some(total),
                        };
                        cx.notify();
                    }
                    running
                });
                if !matches!(running, Ok(true)) {
                    break;
                }
            }
        })
        .detach();

        let target = path.clone();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                service::query_export(
                    &backend,
                    RUN_KEY,
                    &connection_id,
                    &rows,
                    target,
                    format,
                    &progress,
                )
                .await
            },
            move |this, reply, cx| this.finish_export(id, path, reply, cx),
        );
    }

    fn finish_export(&mut self, id: u64, path: PathBuf, reply: Value, cx: &mut Context<Self>) {
        let outcome: Result<SharedString, SharedString> = match reply["ok"].as_bool() {
            Some(true) => Ok(i18n::tv(
                "export.done",
                &[
                    ("count", reply["rows"].as_u64().unwrap_or(0).to_string()),
                    ("path", path.display().to_string()),
                ],
            )
            .into()),
            _ => Err(Self::reply_error(&reply).into()),
        };
        let text = match &outcome {
            Ok(text) | Err(text) => text.clone(),
        };
        if let Some(job) = self.export.as_mut().filter(|job| job.id == id) {
            job.outcome = Some(outcome);
            self.set_status(text);
            cx.notify();
        }
    }

    pub fn cancel_export(&mut self, cx: &mut Context<Self>) {
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { service::query_cancel(&backend, RUN_KEY).await },
            |_, _, _| {},
        );
    }

    /// The strip under the toolbar that follows an export in either mode.
    pub fn render_export_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let job = self.export.as_ref()?;
        let (text, failed) = match &job.outcome {
            None => (job.running_text(), false),
            Some(Ok(text)) => (text.clone(), false),
            Some(Err(text)) => (text.clone(), true),
        };
        let button = match job.running() {
            true => Button::new("export-cancel")
                .outline()
                .xsmall()
                .label(i18n::t("common.cancel"))
                .on_click(cx.listener(|this, _, _, cx| this.cancel_export(cx))),
            false => Button::new("export-close")
                .ghost()
                .xsmall()
                .label(i18n::t("common.close"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.export = None;
                    cx.notify();
                })),
        };
        let bar = job
            .running()
            .then(|| progress_bar(job.share(), cx.theme().muted, cx.theme().primary));
        Some(
            v_flex()
                .flex_shrink_0()
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    h_flex()
                        .px_3()
                        .py_1()
                        .gap_3()
                        .items_center()
                        .child(
                            div()
                                .text_color(cx.theme().primary)
                                .child(ui::icon(IconName::Download)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_xs()
                                .text_color(match failed {
                                    true => cx.theme().danger,
                                    false => cx.theme().muted_foreground,
                                })
                                .child(text),
                        )
                        .child(button),
                )
                .children(bar),
        )
    }
}

/// The 2 px line under a running export: the share of its rows written or,
/// while the total is not known, a sweep back and forth.
fn progress_bar(share: Option<f32>, track: Hsla, fill: Hsla) -> AnyElement {
    let bar = div().relative().h(px(2.)).w_full().bg(track);
    let shown = div().absolute().top_0().left_0().h_full().bg(fill);
    match share {
        Some(share) => bar.child(shown.w(relative(share))).into_any_element(),
        None => bar
            .child(
                shown.w(relative(SWEEP_WIDTH)).with_animation(
                    "export-sweep",
                    Animation::new(SWEEP_EVERY)
                        .repeat()
                        .with_easing(bounce(ease_in_out)),
                    |this, delta| this.left(relative(delta * (1.0 - SWEEP_WIDTH))),
                ),
            )
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI has a `test` macro of its own.
    use super::ExportJob;
    use gpui_kit::SharedString;

    fn job(rows: u64, total: Option<u64>) -> ExportJob {
        ExportJob {
            id: 1,
            file: SharedString::from("out.csv"),
            rows,
            total,
            outcome: None,
        }
    }

    #[test]
    fn a_total_that_is_not_known_shows_no_share() {
        let unknown = job(40, None);
        assert_eq!(unknown.share(), None);
        assert_eq!(unknown.percent(), None);
    }

    #[test]
    fn the_share_follows_the_rows_written() {
        let quarter = job(1, Some(4));
        assert_eq!(quarter.share(), Some(0.25));
        assert_eq!(quarter.percent(), Some(25));
    }

    #[test]
    fn the_share_stops_at_the_whole_when_the_table_grew() {
        let grown = job(5, Some(4));
        assert_eq!(grown.share(), Some(1.0));
        assert_eq!(grown.percent(), Some(100));
    }
}
