//! The banner that offers a new version, and the steps behind its buttons.

use crate::app::{AppView, TabBody, backend_runtime};
use crate::core::storage::prefs;
use crate::features::update::download;
use crate::features::update::install::{self, InstallKind};
use crate::features::update::release::{self, Release};
use crate::i18n;
use crate::ui;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::path::PathBuf;
use tokio::sync::mpsc::unbounded_channel;

/// Set while the user has turned the check at start off.
const NO_CHECK: &str = "preferences.noUpdateCheck";

#[derive(Debug, Clone, PartialEq)]
pub enum Stage {
    Idle,
    Checking,
    UpToDate,
    /// How much of the download has arrived, in percent.
    Downloading(u8),
    Installing,
    Failed(String),
}

pub struct UpdateState {
    pub stage: Stage,
    /// A published version newer than this one.
    pub available: Option<Release>,
    pub kind: InstallKind,
    /// "Later" hides the banner until the next start or manual check.
    dismissed: bool,
}

impl UpdateState {
    pub fn new() -> Self {
        Self {
            stage: Stage::Idle,
            available: None,
            kind: install::detect(),
            dismissed: false,
        }
    }

    fn busy(&self) -> bool {
        matches!(
            self.stage,
            Stage::Checking | Stage::Downloading(_) | Stage::Installing
        )
    }

    /// Takes the answer of a check. A check nobody asked for fails quietly.
    fn found(&mut self, reply: Result<Release, String>, asked: bool) {
        self.stage = Stage::Idle;
        match reply {
            Ok(release) if release.version > release::current() => {
                if asked {
                    self.dismissed = false;
                }
                self.available = Some(release);
            }
            Ok(_) => {
                self.available = None;
                self.stage = Stage::UpToDate;
            }
            Err(error) if asked => {
                self.stage = Stage::Failed(i18n::tv("update.checkFailed", &[("error", error)]));
            }
            Err(_) => {}
        }
    }

    /// Where things stand, in words, and whether that is a failure.
    pub fn summary(&self) -> Option<(String, bool)> {
        let version = || {
            let release = self.available.as_ref();
            release.map(|release| release.version.to_string())
        };
        match &self.stage {
            Stage::Checking => Some((i18n::t("update.checking"), false)),
            Stage::UpToDate => Some((i18n::t("update.upToDate"), false)),
            Stage::Downloading(percent) => Some((
                i18n::tv(
                    "update.downloading",
                    &[
                        ("version", version().unwrap_or_default()),
                        ("percent", percent.to_string()),
                    ],
                ),
                false,
            )),
            Stage::Installing => Some((i18n::t("update.installing"), false)),
            Stage::Failed(error) => Some((error.clone(), true)),
            Stage::Idle => version()
                .map(|version| (i18n::tv("update.available", &[("version", version)]), false)),
        }
    }
}

impl AppView {
    pub fn checks_for_updates(&self) -> bool {
        !prefs::flag(&self.backend.store, NO_CHECK)
    }

    pub fn set_update_check(&mut self, on: bool, cx: &mut Context<Self>) {
        prefs::set_flag(&self.backend.store, NO_CHECK, !on);
        cx.notify();
    }

    pub fn check_for_updates(&mut self, asked: bool, cx: &mut Context<Self>) {
        if self.update.busy() {
            return;
        }
        self.update.stage = Stage::Checking;
        let request = backend_runtime().spawn(release::latest());
        cx.spawn(async move |this, cx| {
            let reply = request.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |this, cx| {
                this.update.found(reply, asked);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Quitting would lose an open transaction, staged edits or a running query.
    fn has_unsaved_work(&self, cx: &App) -> bool {
        !self.transactions.is_empty()
            || self.tabs.iter().any(|tab| match &tab.body {
                TabBody::Query(query) => query.running,
                TabBody::Table(table) => !table.grid.read(cx).delegate().edits.is_empty(),
                TabBody::Diagnostics(_) | TabBody::ErDiagram(_) | TabBody::Debugger(_) => false,
            })
    }

    fn update_failed(&mut self, error: String, cx: &mut Context<Self>) {
        self.update.stage = Stage::Failed(i18n::tv("update.failed", &[("error", error)]));
        cx.notify();
    }

    /// Downloads the new version, checks it, installs it and quits. A copy
    /// that cannot replace itself opens the release page instead.
    pub fn start_update(&mut self, cx: &mut Context<Self>) {
        let Some(release) = self.update.available.clone() else {
            return;
        };
        let Some(name) = self.update.kind.asset() else {
            cx.open_url(&release.page);
            return;
        };
        if self.update.busy() {
            return;
        }
        if self.has_unsaved_work(cx) {
            self.update.stage = Stage::Failed(i18n::t("update.unsaved"));
            cx.notify();
            return;
        }
        let directory = self.backend.store.path().with_file_name("update");
        self.update.stage = Stage::Downloading(0);
        let (sender, mut progress) = unbounded_channel();
        let task = backend_runtime().spawn(async move {
            let mut shown = 0;
            download::download(&release, name, &directory, move |received, size| {
                let percent = (received * 100 / size.max(1)) as u8;
                if percent != shown {
                    shown = percent;
                    let _ = sender.send(percent);
                }
            })
            .await
        });
        cx.spawn(async move |this, cx| {
            while let Some(percent) = progress.recv().await {
                let _ = this.update(cx, |this, cx| {
                    this.update.stage = Stage::Downloading(percent);
                    cx.notify();
                });
            }
            let file = task.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |this, cx| this.install_update(file, cx));
        })
        .detach();
        cx.notify();
    }

    fn install_update(&mut self, file: Result<PathBuf, String>, cx: &mut Context<Self>) {
        let file = match file {
            Ok(file) => file,
            Err(error) => return self.update_failed(error, cx),
        };
        // Work may have been started while the download ran.
        if self.has_unsaved_work(cx) {
            self.update.stage = Stage::Failed(i18n::t("update.unsaved"));
            cx.notify();
            return;
        }
        self.update.stage = Stage::Installing;
        let kind = self.update.kind.clone();
        let task = backend_runtime().spawn_blocking(move || install::install(&kind, &file));
        cx.spawn(async move |this, cx| {
            let done = task.await.unwrap_or_else(|error| Err(error.to_string()));
            let _ = this.update(cx, |this, cx| match done {
                // Quitting saves the tabs; the new version restores them.
                Ok(()) => cx.quit(),
                Err(error) => this.update_failed(error, cx),
            });
        })
        .detach();
        cx.notify();
    }

    /// The label of the button that gets the new version.
    pub fn update_action_label(&self) -> String {
        i18n::t(match self.update.kind {
            InstallKind::Manual => "update.download",
            _ => "update.install",
        })
    }

    pub fn render_update_banner(&self, cx: &mut Context<Self>) -> Option<Div> {
        let state = &self.update;
        let release = state.available.as_ref()?;
        let quiet = matches!(state.stage, Stage::Idle | Stage::UpToDate | Stage::Checking);
        if state.dismissed && quiet {
            return None;
        }
        let title = i18n::tv(
            "update.available",
            &[("version", release.version.to_string())],
        );
        let (detail, failed) = match state.summary() {
            Some((text, failed)) if !quiet => (text, failed),
            _ => (
                i18n::tv(
                    "update.current",
                    &[("version", release::current().to_string())],
                ),
                false,
            ),
        };
        let working = matches!(state.stage, Stage::Downloading(_) | Stage::Installing);
        let page = release.page.clone();
        let progress = match state.stage {
            Stage::Downloading(percent) => Some(percent),
            _ => None,
        };
        let row = h_flex()
            .px_3()
            .py_2()
            .gap_3()
            .items_center()
            .child(
                div()
                    .text_color(cx.theme().primary)
                    .child(ui::icon(IconName::Download)),
            )
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_xs()
                    .text_color(if failed {
                        cx.theme().danger
                    } else {
                        cx.theme().muted_foreground
                    })
                    .child(detail),
            )
            .when(!working, |row| {
                row.child(
                    Button::new("update-notes")
                        .ghost()
                        .small()
                        .label(i18n::t("update.notes"))
                        .on_click(move |_, _, cx| cx.open_url(&page)),
                )
                .child(
                    Button::new("update-now")
                        .primary()
                        .small()
                        .label(self.update_action_label())
                        .on_click(cx.listener(|this, _, _, cx| this.start_update(cx))),
                )
                .child(
                    Button::new("update-later")
                        .ghost()
                        .small()
                        .icon(ui::icon(IconName::X))
                        .tooltip(i18n::t("update.later"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.update.dismissed = true;
                            this.update.stage = Stage::Idle;
                            cx.notify();
                        })),
                )
            });
        Some(
            v_flex()
                .flex_shrink_0()
                .border_b_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().primary.opacity(0.08))
                .child(row)
                .children(progress.map(|percent| {
                    div()
                        .h(px(2.))
                        .w(relative(f32::from(percent) / 100.))
                        .bg(cx.theme().primary)
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI has a `test` macro of its own.
    use super::{Stage, UpdateState};
    use crate::features::update::release::{self, Release, Version};

    fn release(version: Version) -> Release {
        Release {
            version,
            page: String::new(),
            assets: Vec::new(),
        }
    }

    #[test]
    fn only_a_newer_version_is_offered() {
        let mut state = UpdateState::new();
        state.found(Ok(release(release::current())), false);
        assert_eq!((&state.stage, &state.available), (&Stage::UpToDate, &None));
        state.found(Err("offline".into()), false);
        assert_eq!(state.stage, Stage::Idle);
        state.found(Err("offline".into()), true);
        assert!(matches!(&state.stage, Stage::Failed(_)));

        state.dismissed = true;
        state.found(Ok(release(Version(999, 0, 0))), false);
        assert!(state.available.is_some() && state.dismissed);
        state.found(Ok(release(Version(999, 0, 0))), true);
        assert!(!state.dismissed);
    }
}
