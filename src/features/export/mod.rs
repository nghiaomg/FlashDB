//! Writing all the rows of a read to a file the user picks, while the app
//! stays usable. One export runs at a time.

use crate::app::{AppView, run_backend};
use crate::core::export::FileFormat;
use crate::core::service;
use crate::i18n;
use crate::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex};
use gpui_kit::*;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// The key `query_cancel` stops an export by.
const RUN_KEY: &str = "export";
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

pub struct ExportJob {
    id: u64,
    pub file: SharedString,
    /// Rows written so far.
    pub rows: u64,
    /// What came of it, once it has ended.
    pub outcome: Option<Result<SharedString, SharedString>>,
}

impl ExportJob {
    pub fn running(&self) -> bool {
        self.outcome.is_none()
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

    /// Asks where to save, then writes every row `statement` reads. `name` is
    /// the file name suggested, without its extension.
    pub fn export_all(
        &mut self,
        connection_id: String,
        statement: String,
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
                    this.start_export(connection_id, statement, path, format, cx)
                });
            }
        })
        .detach();
    }

    pub(crate) fn start_export(
        &mut self,
        connection_id: String,
        statement: String,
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
            outcome: None,
        });
        cx.notify();

        let written = Arc::new(AtomicU64::new(0));
        let seen = written.clone();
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
                        job.rows = seen.load(Ordering::Relaxed);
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
                    &statement,
                    target,
                    format,
                    written,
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
            None => (
                i18n::tv(
                    "export.running",
                    &[
                        ("file", job.file.to_string()),
                        ("count", job.rows.to_string()),
                    ],
                )
                .into(),
                false,
            ),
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
        Some(
            h_flex()
                .flex_shrink_0()
                .px_3()
                .py_1()
                .gap_3()
                .items_center()
                .border_b_1()
                .border_color(cx.theme().border)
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
    }
}
