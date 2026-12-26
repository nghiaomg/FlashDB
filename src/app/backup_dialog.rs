//! Backup and restore dialog for SQL connections. Port of
//! `BackupRestoreDialog.svelte`.

use super::{AppView, run_backend};
use crate::backend::backup::{self, Mode, Options};
use crate::backend::db::{ConnectionConfig, Driver};
use crate::backend::service::Backend;
use crate::i18n;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use std::sync::Arc;

/// A chosen backup file waiting for the user to confirm.
enum Pending {
    Script {
        statements: Vec<String>,
        drops: bool,
    },
    Dump(String),
}

struct BackupForm {
    app: WeakEntity<AppView>,
    backend: Arc<Backend>,
    config: ConnectionConfig,
    options: Options,
    pending: Option<(String, Pending)>,
    /// `pg_restore --clean`.
    clean: bool,
    busy: bool,
    message: Option<SharedString>,
    failed: bool,
}

fn directory() -> PathBuf {
    dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

impl BackupForm {
    fn finish(&mut self, result: Result<String, String>, cx: &mut Context<Self>) {
        self.busy = false;
        self.failed = result.is_err();
        self.message = Some(result.unwrap_or_else(|error| error).into());
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        self.busy = true;
        self.failed = false;
        self.message = Some(i18n::t("backup.working").into());
        cx.notify();
    }

    fn export_sql(&mut self, cx: &mut Context<Self>) {
        self.start(cx);
        let (config, options) = (self.config.clone(), self.options);
        let file = format!("{}.sql", config.name);
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { backup::export(&backend, &config.id, &config, options).await },
            move |this: &mut Self, result, cx| match result {
                Ok(backup) => {
                    let summary = i18n::tv(
                        "backup.ready",
                        &[
                            ("tables", backup.tables.to_string()),
                            ("rows", backup.rows.to_string()),
                        ],
                    );
                    let sql = backup.sql.into_bytes();
                    let _ = this.app.update(cx, |app, cx| app.save_file(&file, sql, cx));
                    this.finish(Ok(summary), cx);
                }
                Err(error) => this.finish(Err(error), cx),
            },
        );
    }

    fn export_dump(&mut self, cx: &mut Context<Self>) {
        let picked =
            cx.prompt_for_new_path(&directory(), Some(&format!("{}.dump", self.config.name)));
        let config = self.config.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.start(cx);
                let path = path.to_string_lossy().to_string();
                let done = format!("{} {path}", i18n::t("backup.saved"));
                run_backend(
                    cx,
                    this.backend.clone(),
                    move |_| async move { backup::pg_dump(&config, &path).await },
                    move |this: &mut Self, result: Result<(), String>, cx| {
                        this.finish(result.map(|()| done), cx)
                    },
                );
            });
        })
        .detach();
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update(cx, |this, cx| this.load(path, cx));
            }
        })
        .detach();
    }

    fn load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_default();
        self.message = None;
        self.pending = None;
        if name.to_ascii_lowercase().ends_with(".dump") {
            let path = path.to_string_lossy().to_string();
            self.pending = Some((name, Pending::Dump(path)));
        } else {
            match std::fs::read_to_string(&path) {
                Ok(sql) => {
                    let (statements, drops) = backup::plan_restore(self.config.driver, &sql);
                    self.pending = Some((name, Pending::Script { statements, drops }));
                }
                Err(error) => {
                    self.failed = true;
                    self.message = Some(error.to_string().into());
                }
            }
        }
        cx.notify();
    }

    fn restore(&mut self, cx: &mut Context<Self>) {
        let Some((_, pending)) = self.pending.take() else {
            return;
        };
        self.start(cx);
        let (config, clean) = (self.config.clone(), self.clean);
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                match pending {
                    Pending::Script { statements, .. } => {
                        backup::restore(&backend, &config.id, config.driver, &statements)
                            .await
                            .map(|count| i18n::tp("diff.ran", count as f64, &[]))
                    }
                    Pending::Dump(path) => backup::pg_restore(&config, &path, clean)
                        .await
                        .map(|()| i18n::t("backup.restored")),
                }
            },
            |this: &mut Self, result, cx| {
                // Tables may have appeared or gone, even after a failure.
                let id = this.config.id.clone();
                let _ = this
                    .app
                    .update(cx, |app, cx| app.reload_schema_cache(&id, cx));
                this.finish(result, cx);
            },
        );
    }
}

impl Render for BackupForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let postgres = self.config.driver == Driver::Postgres;
        let mode = |id: &'static str, key: &str, mode: Mode| {
            Button::new(id)
                .small()
                .map(|button| {
                    if self.options.mode == mode {
                        button.primary()
                    } else {
                        button.outline()
                    }
                })
                .label(i18n::t(key))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.options.mode = mode;
                    cx.notify();
                }))
        };
        let heading = |key: &str| div().font_weight(FontWeight::SEMIBOLD).child(i18n::t(key));
        let hint = |key: &str| {
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(i18n::t(key))
        };
        let modes = h_flex()
            .gap_2()
            .child(mode("backup-full", "backup.full", Mode::Full))
            .child(mode("backup-schema", "backup.schemaOnly", Mode::SchemaOnly))
            .child(mode("backup-data", "backup.dataOnly", Mode::DataOnly));
        let export = v_flex()
            .gap_2()
            .child(heading("backup.backup"))
            .child(modes)
            .when(self.options.mode != Mode::DataOnly, |section| {
                section.child(
                    Checkbox::new("backup-drop")
                        .checked(self.options.drop_first)
                        .label(i18n::t("backup.dropFirst"))
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.options.drop_first = *checked;
                            cx.notify();
                        })),
                )
            })
            .child(hint("backup.sqlHint"))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("backup-sql")
                            .primary()
                            .small()
                            .disabled(self.busy)
                            .label(i18n::t("backup.saveSql"))
                            .on_click(cx.listener(|this, _, _, cx| this.export_sql(cx))),
                    )
                    .when(postgres, |row| {
                        row.child(
                            Button::new("backup-dump")
                                .outline()
                                .small()
                                .disabled(self.busy)
                                .label(i18n::t("backup.saveDump"))
                                .on_click(cx.listener(|this, _, _, cx| this.export_dump(cx))),
                        )
                    }),
            );
        let chosen = self.pending.as_ref().map(|(name, pending)| {
            let detail = match pending {
                Pending::Script { statements, drops } => {
                    let count = i18n::tv(
                        "backup.statements",
                        &[("count", statements.len().to_string())],
                    );
                    let warning = drops.then(|| i18n::t("backup.drops"));
                    v_flex()
                        .child(div().child(count))
                        .children(
                            warning.map(|text| div().text_color(cx.theme().danger).child(text)),
                        )
                        .when(self.config.driver == Driver::MySql, |view| {
                            view.child(div().child(i18n::t("backup.mysqlPartial")))
                        })
                }
                Pending::Dump(_) => v_flex().child(
                    Checkbox::new("backup-clean")
                        .checked(self.clean)
                        .label(i18n::t("backup.clean"))
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.clean = *checked;
                            cx.notify();
                        })),
                ),
            };
            v_flex()
                .gap_2()
                .text_xs()
                .child(div().child(name.clone()))
                .child(detail)
                .child(
                    h_flex().child(
                        Button::new("backup-run")
                            .danger()
                            .small()
                            .disabled(self.busy)
                            .label(i18n::tv(
                                "backup.restoreInto",
                                &[("name", self.config.name.clone())],
                            ))
                            .on_click(cx.listener(|this, _, _, cx| this.restore(cx))),
                    ),
                )
        });
        let restore = v_flex()
            .gap_2()
            .child(heading("backup.restore"))
            .child(hint("backup.restoreHint"))
            .child(
                h_flex().child(
                    Button::new("backup-choose")
                        .outline()
                        .small()
                        .disabled(self.busy)
                        .label(i18n::t("backup.choose"))
                        .on_click(cx.listener(|this, _, _, cx| this.choose(cx))),
                ),
            )
            .children(chosen);
        v_flex()
            .gap_4()
            .child(export)
            .child(div().h(px(1.)).bg(cx.theme().border))
            .child(restore)
            .children(self.message.clone().map(|message| {
                div()
                    .text_xs()
                    .when(self.failed, |text| text.text_color(cx.theme().danger))
                    .child(message)
            }))
    }
}

impl AppView {
    pub fn open_backup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = self
            .active_connection
            .as_ref()
            .and_then(|id| self.profile(id))
            .map(|profile| profile.config.clone())
        else {
            self.set_status(i18n::t("messages.noActiveConnection"));
            cx.notify();
            return;
        };
        if matches!(config.driver, Driver::MongoDb | Driver::Redis) {
            self.set_status(i18n::t("backup.unsupported"));
            cx.notify();
            return;
        }
        let app = cx.weak_entity();
        let form = cx.new(|_| BackupForm {
            app,
            backend: self.backend.clone(),
            config,
            options: Options::default(),
            pending: None,
            clean: false,
            busy: false,
            message: None,
            failed: false,
        });
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("backup.title"))
                .width(px(620.))
                .child(form.clone())
        });
    }
}
