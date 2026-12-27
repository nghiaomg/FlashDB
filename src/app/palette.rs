//! Command palette (Ctrl/Cmd+K): commands, connections and the tables of the
//! active connection. Port of `CommandPalette.svelte`.

use crate::app::AppView;
use crate::app::palette_rank::search;
use crate::i18n;
use gpui_kit::component::list::{List, ListDelegate, ListItem, ListState};
use gpui_kit::component::{ActiveTheme as _, IndexPath, WindowExt as _, h_flex};
use gpui_kit::*;

const LIMIT: usize = 50;

#[derive(Debug, Clone, PartialEq)]
pub enum PaletteAction {
    NewQuery,
    NewConnection,
    ToggleTheme,
    ToggleLanguage,
    ServerMonitor,
    Compare,
    ErDiagram,
    SchemaLint,
    Backup,
    Profile,
    Connect(String),
    OpenTable(String, String),
}

struct PaletteDelegate {
    app: WeakEntity<AppView>,
    actions: Vec<PaletteAction>,
    /// `(label, detail)` of each action, in the same order.
    entries: Vec<(String, String)>,
    matches: Vec<usize>,
    selected: Option<IndexPath>,
}

impl ListDelegate for PaletteDelegate {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &App) -> usize {
        self.matches.len()
    }

    fn perform_search(
        &mut self,
        query: &str,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Task<()> {
        self.matches = search(&self.entries, query, LIMIT);
        self.selected = (!self.matches.is_empty()).then(IndexPath::default);
        cx.notify();
        Task::ready(())
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let (label, detail) = self.entries.get(*self.matches.get(ix.row)?)?.clone();
        Some(
            ListItem::new(ix.row)
                .selected(self.selected == Some(ix))
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .justify_between()
                        .child(label)
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(detail),
                        ),
                ),
        )
    }

    fn set_selected_index(
        &mut self,
        ix: Option<IndexPath>,
        _: &mut Window,
        cx: &mut Context<ListState<Self>>,
    ) {
        self.selected = ix;
        cx.notify();
    }

    fn confirm(&mut self, _: bool, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        let Some(action) = self
            .selected
            .and_then(|ix| self.matches.get(ix.row))
            .and_then(|&index| self.actions.get(index))
            .cloned()
        else {
            return;
        };
        let app = self.app.clone();
        // Close first, so an action that opens a dialog is not closed with us.
        window.defer(cx, move |window, cx| {
            window.close_dialog(cx);
            let _ = app.update(cx, |app, cx| app.run_palette_action(action, window, cx));
        });
    }

    fn cancel(&mut self, window: &mut Window, cx: &mut Context<ListState<Self>>) {
        window.defer(cx, |window, cx| window.close_dialog(cx));
    }
}

impl AppView {
    fn palette_entries(&self) -> Vec<(PaletteAction, String, String)> {
        let workspace = i18n::t("commandPalette.groupWorkspace");
        let preferences = i18n::t("commandPalette.groupPreferences");
        let command = |action, key: &str, group: &String| (action, i18n::t(key), group.clone());
        let mut entries = vec![
            command(PaletteAction::NewQuery, "tabs.newQuery", &workspace),
            command(
                PaletteAction::NewConnection,
                "commandPalette.openConnections",
                &workspace,
            ),
            command(PaletteAction::ServerMonitor, "monitor.title", &workspace),
            command(PaletteAction::Compare, "diff.title", &workspace),
            command(PaletteAction::ErDiagram, "er.title", &workspace),
            command(PaletteAction::SchemaLint, "lint.title", &workspace),
            command(PaletteAction::Backup, "backup.title", &workspace),
            command(PaletteAction::Profile, "profile.title", &workspace),
            command(
                PaletteAction::ToggleTheme,
                "commandPalette.toggleTheme",
                &preferences,
            ),
            command(
                PaletteAction::ToggleLanguage,
                "commandPalette.toggleLanguage",
                &preferences,
            ),
        ];
        for profile in &self.profiles {
            entries.push((
                PaletteAction::Connect(profile.config.id.clone()),
                profile.config.name.clone(),
                profile.env_name(),
            ));
        }
        let cache = self
            .active_connection
            .as_ref()
            .and_then(|id| self.schemas.get(id));
        if let Some(cache) = cache {
            for (schema, table) in &cache.borrow().locations {
                entries.push((
                    PaletteAction::OpenTable(schema.clone(), table.clone()),
                    format!("{schema}.{table}"),
                    i18n::t("palette.table"),
                ));
            }
        }
        entries
    }

    pub fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Table names are read on first use of a connection.
        if let Some(id) = self.active_connection.clone() {
            self.schema_cache(&id, cx);
        }
        let mut actions = Vec::new();
        let mut entries = Vec::new();
        for (action, label, detail) in self.palette_entries() {
            actions.push(action);
            entries.push((label, detail));
        }
        let delegate = PaletteDelegate {
            app: cx.weak_entity(),
            matches: search(&entries, "", LIMIT),
            selected: Some(IndexPath::default()),
            actions,
            entries,
        };
        let list = cx.new(|cx| ListState::new(delegate, window, cx).searchable(true));
        let focused = list.clone();
        window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(i18n::t("palette.title"))
                .width(px(560.))
                .child(
                    div()
                        .h(px(360.))
                        .child(List::new(&list).search_placeholder(i18n::t("classic.search"))),
                )
        });
        // After the dialog takes focus itself.
        window.defer(cx, move |window, cx| {
            focused.update(cx, |list, cx| list.focus(window, cx));
        });
    }

    pub fn run_palette_action(
        &mut self,
        action: PaletteAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            PaletteAction::NewQuery => self.new_query_tab(None, window, cx),
            PaletteAction::NewConnection => self.open_connection_dialog(None, window, cx),
            PaletteAction::ToggleTheme => self.toggle_scheme(window, cx),
            PaletteAction::ToggleLanguage => self.toggle_language(cx),
            PaletteAction::ServerMonitor => self.open_server_monitor(window, cx),
            PaletteAction::Compare => self.open_diff(window, cx),
            PaletteAction::ErDiagram => self.open_er_diagram(window, cx),
            PaletteAction::SchemaLint => self.open_schema_lint(window, cx),
            PaletteAction::Backup => self.open_backup(window, cx),
            PaletteAction::Profile => self.open_profile(window, cx),
            PaletteAction::Connect(id) => self.connect(id, cx),
            PaletteAction::OpenTable(schema, table) => self.open_table(schema, table, window, cx),
        }
    }
}
