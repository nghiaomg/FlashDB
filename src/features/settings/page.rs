//! The settings page. It takes over the window; choices apply at once, except
//! the model connection, which is saved as one.

use crate::app::{AppView, SHORTCUTS, backend_runtime, describe_keys};
use crate::core::llm::llm_client;
use crate::core::llm::{Config, Message, Provider};
use crate::core::model::ai_access::AiAccess;
use crate::core::model::theme as palettes;
use crate::core::sql::dialect::driver_label;
use crate::core::storage::prefs;
use crate::features::update::view::Stage;
use crate::i18n::{self, Language};
use crate::ui;
use gpui_kit::assets::IconName;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme as _, Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use tokio::sync::mpsc::unbounded_channel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    General,
    Agent,
    Mcp,
    Connections,
    Data,
    Shortcuts,
    About,
}

const SECTIONS: [(Section, &str, IconName); 7] = [
    (
        Section::General,
        "settings.general",
        IconName::SlidersHorizontal,
    ),
    (Section::Agent, "settings.agent", IconName::Bot),
    (Section::Mcp, "settings.mcp", IconName::Cable),
    (
        Section::Connections,
        "settings.connections",
        IconName::Database,
    ),
    (Section::Data, "settings.data", IconName::Archive),
    (Section::Shortcuts, "settings.shortcuts", IconName::Keyboard),
    (Section::About, "settings.about", IconName::Info),
];

/// Where the model connection stands since the last edit.
enum Status {
    Unchanged,
    Saved,
    Testing,
    Works,
    Failed(String),
}

/// How long a removal waits for its second click.
const ARMED_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// Something that cannot be undone and waits for a second click.
#[derive(Clone, PartialEq)]
enum Removal {
    Connection(String),
    Chats,
    Queries,
}

pub struct SettingsPage {
    pub section: Section,
    provider: Provider,
    base_url: Entity<InputState>,
    model: Entity<InputState>,
    api_key: Entity<InputState>,
    status: Status,
    /// Bumped on every edit, so that an old test result is dropped.
    edit: u64,
    confirm: Option<Removal>,
    /// Which of the MCP settings was last copied, to say so by its button.
    pub(crate) copied: Option<usize>,
    _subscriptions: Vec<Subscription>,
}

impl SettingsPage {
    fn config(&self, cx: &App) -> Config {
        let value = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        Config {
            provider: self.provider,
            base_url: value(&self.base_url),
            model: value(&self.model),
            api_key: value(&self.api_key),
            effort: String::new(),
        }
    }

    fn edited(&mut self) {
        self.edit += 1;
        self.status = Status::Unchanged;
    }
}

/// A titled group of rows.
pub(crate) fn card(title: &str, icon: IconName, cx: &App) -> Div {
    v_flex()
        .gap_3()
        .p_4()
        .rounded_lg()
        .border_1()
        .border_color(cx.theme().border)
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(ui::icon(icon)),
                )
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(i18n::t(title)),
                ),
        )
}

/// A name with its explanation on the left, the control on the right.
pub(crate) fn row(label: &str, hint: Option<&str>, control: impl IntoElement, cx: &App) -> Div {
    h_flex()
        .gap_4()
        .items_center()
        .justify_between()
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().child(i18n::t(label)))
                .children(hint.map(|hint| note(i18n::t(hint), cx))),
        )
        .child(control)
}

pub(crate) fn note(text: String, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text)
}

/// Two halves side by side, stacked when the window is too narrow.
pub(crate) fn columns(left: impl IntoElement, right: impl IntoElement) -> Div {
    let half = || div().flex_1().min_w(px(380.));
    h_flex()
        .flex_wrap()
        .items_start()
        .gap_4()
        .child(half().child(left))
        .child(half().child(right))
}

fn choice(id: &'static str, label: String, selected: bool) -> Button {
    Button::new(id)
        .outline()
        .small()
        .selected(selected)
        .label(label)
}

impl AppView {
    pub fn open_settings(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = &mut self.settings {
            page.section = section;
            page.confirm = None;
            cx.notify();
            return;
        }
        let config = self.chat.config.clone();
        let mut subscriptions = Vec::new();
        let mut input = |value: &str, masked: bool| {
            let value = value.to_string();
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(masked)
                    .default_value(value)
            });
            subscriptions.push(cx.subscribe(&input, |this: &mut Self, _, event, cx| {
                if matches!(event, InputEvent::Change)
                    && let Some(page) = &mut this.settings
                {
                    page.edited();
                    cx.notify();
                }
            }));
            input
        };
        let base_url = input(&config.base_url, false);
        let model = input(config.model(), false);
        let api_key = input(&config.api_key, true);
        self.settings = Some(SettingsPage {
            section,
            provider: config.provider,
            base_url,
            model,
            api_key,
            status: Status::Unchanged,
            edit: 0,
            confirm: None,
            copied: None,
            _subscriptions: subscriptions,
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn close_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.take().is_some() {
            self.set_mode(self.mode, window, cx);
        }
    }

    fn set_provider(&mut self, provider: Provider, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self.chat.config.clone();
        let Some(page) = &mut self.settings else {
            return;
        };
        if page.provider == provider {
            return;
        }
        page.provider = provider;
        page.edited();
        // The other server has other names and another key; going back to
        // the saved one brings its values back.
        let config = if saved.provider == provider {
            saved
        } else {
            Config {
                provider,
                ..Config::default()
            }
        };
        let values = [
            (&page.base_url, config.base_url.clone()),
            (&page.model, config.model().to_string()),
            (&page.api_key, config.api_key.clone()),
        ];
        for (input, value) in values {
            input.update(cx, |input, cx| input.set_value(value, window, cx));
        }
        cx.notify();
    }

    fn save_model(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.settings else {
            return;
        };
        // The settings page does not edit effort: keep the one already chosen.
        let config = Config {
            effort: prefs::llm(&self.backend.store).effort,
            ..page.config(cx)
        };
        if config.leaks_key() {
            page.status = Status::Failed(i18n::t("chat.plainHttp"));
            cx.notify();
            return;
        }
        page.status = Status::Saved;
        prefs::set_llm(&self.backend.store, &config);
        if let Some(text) = prefs::take_storage_notice() {
            eprintln!("{text}");
        }
        self.chat.config = config;
        self.chat.error = None;
        cx.notify();
    }

    /// Asks the model for one word, with the values in the form.
    fn test_model(&mut self, cx: &mut Context<Self>) {
        let Some(page) = &mut self.settings else {
            return;
        };
        let config = page.config(cx);
        if !config.is_ready() {
            page.status = Status::Failed(i18n::t("settings.incomplete"));
            cx.notify();
            return;
        }
        page.status = Status::Testing;
        let edit = page.edit;
        let request = backend_runtime().spawn(async move {
            let (sender, _pieces) = unbounded_channel();
            let messages = [Message::User("Reply with: OK".to_string())];
            llm_client::stream(&config, "This is a connection test.", &messages, sender).await
        });
        cx.spawn(async move |this, cx| {
            let result = request.await;
            let _ = this.update(cx, |this, cx| {
                let Some(page) = this.settings.as_mut().filter(|page| page.edit == edit) else {
                    return;
                };
                page.status = match result {
                    Ok(Ok(_)) => Status::Works,
                    Ok(Err(error)) => Status::Failed(error),
                    Err(error) => Status::Failed(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_removal(&mut self, removal: Removal, cx: &mut Context<Self>) {
        let Some(page) = &mut self.settings else {
            return;
        };
        if page.confirm.as_ref() != Some(&removal) {
            page.confirm = Some(removal.clone());
            cx.notify();
            // An armed removal does not stay armed: it is dropped after a while.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(ARMED_FOR).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(page) = &mut this.settings
                        && page.confirm.as_ref() == Some(&removal)
                    {
                        page.confirm = None;
                        cx.notify();
                    }
                });
            })
            .detach();
            return;
        }
        page.confirm = None;
        match removal {
            Removal::Connection(id) => self.delete_profile(&id, cx),
            Removal::Chats => self.clear_chats(cx),
            Removal::Queries => prefs::clear_query_history(&self.backend.store),
        }
        cx.notify();
    }

    fn removal_button(
        &self,
        id: impl Into<ElementId>,
        label: &str,
        removal: Removal,
        cx: &mut Context<Self>,
    ) -> Button {
        let armed = self
            .settings
            .as_ref()
            .is_some_and(|page| page.confirm.as_ref() == Some(&removal));
        // Each removal says what the second click does.
        let armed_label = match removal {
            Removal::Connection(_) => "settings.confirm",
            Removal::Chats | Removal::Queries => "settings.confirmClear",
        };
        Button::new(id)
            .small()
            .icon(ui::icon(IconName::Trash))
            .map(|button| {
                if armed {
                    button.danger().label(i18n::t(armed_label))
                } else {
                    button.ghost().label(i18n::t(label))
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.confirm_removal(removal.clone(), cx);
            }))
    }

    pub fn render_settings(&self, page: &SettingsPage, cx: &mut Context<Self>) -> Div {
        let nav = SECTIONS.map(|(section, label, icon)| {
            Button::new(label)
                .ghost()
                .selected(page.section == section)
                .child(
                    h_flex()
                        .w_full()
                        .gap_2()
                        .items_center()
                        .child(ui::icon(icon))
                        .child(i18n::t(label)),
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_settings(section, window, cx);
                }))
        });
        let body = match page.section {
            Section::General => self.render_general(page, cx),
            Section::Agent => self.render_agent(page, cx),
            Section::Mcp => self.render_mcp(page, cx),
            Section::Connections => self.render_connection_settings(cx),
            Section::Data => self.render_data(cx),
            Section::Shortcuts => render_shortcuts(cx),
            Section::About => self.render_about(cx),
        };
        let title = SECTIONS
            .iter()
            .find(|(section, ..)| *section == page.section)
            .map(|(_, label, icon)| (i18n::t(label), *icon));
        h_flex()
            .flex_1()
            .min_h_0()
            .child(
                v_flex()
                    .w(px(220.))
                    .h_full()
                    .flex_shrink_0()
                    .p_2()
                    .gap_1()
                    .border_r_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().sidebar)
                    .child(
                        Button::new("settings-back")
                            .outline()
                            .icon(ui::icon(IconName::ArrowLeft))
                            .label(i18n::t("settings.back"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.close_settings(window, cx);
                            })),
                    )
                    .child(div().h(px(8.)))
                    .children(nav),
            )
            .child(
                div()
                    .id(("settings-body", page.section as usize))
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .w_full()
                            .max_w(px(1040.))
                            .mx_auto()
                            .p_6()
                            .gap_4()
                            .children(title.map(|(title, icon)| {
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(gpui_kit::component::Icon::new(icon).large())
                                    .child(
                                        div()
                                            .text_xl()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(title),
                                    )
                            }))
                            .child(body),
                    ),
            )
    }

    fn render_general(&self, page: &SettingsPage, cx: &mut Context<Self>) -> Div {
        // Each language is named in its own script, so it can be found at a glance.
        let languages = h_flex()
            .flex_wrap()
            .gap_2()
            .children(Language::ALL.into_iter().map(|value| {
                choice(
                    value.code(),
                    value.native_name().to_string(),
                    self.language == value,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.language != value {
                        this.set_language_choice(value, cx);
                    }
                }))
            }));
        // Each choice is drawn as it looks, so it is picked by sight.
        let current = self.theme.clone();
        let themes = palettes::choices().map(|id| {
            let selected = current == id;
            let name = i18n::t(&format!("theme.{id}"));
            v_flex()
                .gap_1()
                .items_center()
                .child(
                    // A button, so the keyboard picks a theme too.
                    Button::new(SharedString::from(format!("theme-{id}")))
                        .ghost()
                        .h_auto()
                        .px_0()
                        .py_0()
                        .rounded_lg()
                        .child(ui::theme::preview(id, selected))
                        .tooltip(name.clone())
                        .accessibility_label(name.clone())
                        .on_click(cx.listener(move |this, _, _, cx| this.set_theme(id, cx))),
                )
                .child(
                    div()
                        .text_sm()
                        .when(selected, |label| label.font_weight(FontWeight::SEMIBOLD))
                        .child(name),
                )
        });
        let schemes = h_flex().flex_wrap().gap_4().children(themes);
        const FONT_SIZES: [u32; 9] = [12, 13, 14, 15, 16, 17, 18, 19, 20];
        let text_size = ui::chooser(
            "settings-font-size",
            format!("{:.0} px", ui::font_size()),
            FONT_SIZES.iter().map(|size| format!("{size} px")).collect(),
            &cx.entity(),
            |this, index, cx| {
                if let Some(size) = FONT_SIZES.get(index) {
                    this.set_font_size(*size as f32, cx);
                }
            },
        );
        let appearance = card("settings.appearance", IconName::Palette, cx)
            .child(row("settings.language", None, languages, cx))
            .child(row("settings.fontSize", None, text_size, cx))
            .child(
                v_flex()
                    .gap_2()
                    .child(div().child(i18n::t("settings.theme")))
                    .child(schemes),
            );

        // Where the other sections stand, with a way into each.
        let config = page.config(cx);
        let model = if config.is_ready() {
            config.model().to_string()
        } else {
            i18n::t("settings.incomplete")
        };
        let saved = self.profiles.len().to_string();
        let open = self.connected.len().to_string();
        let chats = self.chat.history.len().to_string();
        let queries = prefs::query_history(&self.backend.store).len().to_string();
        let overview = card("settings.overview", IconName::LayoutDashboard, cx)
            .child(self.summary_row(Section::Agent, model, cx))
            .child(self.summary_row(Section::Mcp, self.mcp_summary(), cx))
            .child(self.summary_row(
                Section::Connections,
                i18n::tv(
                    "settings.connectionCount",
                    &[("saved", saved), ("open", open)],
                ),
                cx,
            ))
            .child(self.summary_row(
                Section::Data,
                format!(
                    "{} · {}",
                    i18n::tv("settings.chatCount", &[("count", chats)]),
                    i18n::tv("settings.queryCount", &[("count", queries)])
                ),
                cx,
            ));
        columns(appearance, overview)
    }

    /// One line of the overview: a section, what it holds, and a way in.
    fn summary_row(&self, section: Section, text: String, cx: &mut Context<Self>) -> Div {
        let Some((_, label, icon)) = SECTIONS.iter().find(|(entry, ..)| *entry == section) else {
            return div();
        };
        h_flex()
            .gap_3()
            .items_center()
            .child(ui::icon(*icon))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().child(i18n::t(label)))
                    .child(note(text, cx)),
            )
            .child(
                Button::new(("summary", section as usize))
                    .ghost()
                    .small()
                    .icon(ui::icon(IconName::ChevronRight))
                    .tooltip(i18n::t("settings.openSection"))
                    .accessibility_label(i18n::t("settings.openSection"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_settings(section, window, cx);
                    })),
            )
    }

    fn render_agent(&self, page: &SettingsPage, cx: &mut Context<Self>) -> Div {
        let config = page.config(cx);
        let field = |label: &str, input: &Entity<InputState>, cx: &App| {
            v_flex()
                .gap_1()
                .child(note(i18n::t(label), cx))
                .child(Input::new(input))
        };
        let provider = |id, label: String, value: Provider| {
            choice(id, label, page.provider == value).on_click(
                cx.listener(move |this, _, window, cx| this.set_provider(value, window, cx)),
            )
        };
        let providers = h_flex()
            .gap_2()
            .child(provider(
                "anthropic",
                "Anthropic".to_string(),
                Provider::Anthropic,
            ))
            .child(provider(
                "openai",
                i18n::t("chat.openAiCompatible"),
                Provider::OpenAi,
            ));
        let status = match &page.status {
            Status::Unchanged => None,
            Status::Saved => Some((i18n::t("settings.saved"), false)),
            Status::Testing => Some((i18n::t("settings.testing"), false)),
            Status::Works => Some((i18n::t("settings.works"), false)),
            Status::Failed(error) => Some((error.clone(), true)),
        };
        let testing = matches!(page.status, Status::Testing);
        let model = card("settings.model", IconName::Cpu, cx)
            .child(providers)
            .child(field("chat.apiKey", &page.api_key, cx))
            .child(field("chat.model", &page.model, cx))
            .child(field("chat.baseUrl", &page.base_url, cx))
            .child(note(
                i18n::tv(
                    "chat.defaultUrl",
                    &[("url", page.provider.default_base_url().to_string())],
                ),
                cx,
            ))
            .children(config.leaks_key().then(|| {
                div()
                    .text_xs()
                    .text_color(cx.theme().danger)
                    .child(i18n::t("chat.plainHttp"))
            }))
            .children(status.map(|(text, failed)| {
                div()
                    .text_xs()
                    .when(failed, |text| text.text_color(cx.theme().danger))
                    .child(text)
            }))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("test-llm")
                            .outline()
                            .icon(ui::icon(IconName::PlugZap))
                            .label(i18n::t("settings.test"))
                            .disabled(testing)
                            .on_click(cx.listener(|this, _, _, cx| this.test_model(cx))),
                    )
                    .child(
                        Button::new("save-llm")
                            .primary()
                            .icon(ui::icon(IconName::Save))
                            .label(i18n::t("chat.save"))
                            .on_click(cx.listener(|this, _, _, cx| this.save_model(cx))),
                    ),
            );
        let access = ui::chooser(
            "settings-access",
            i18n::t(self.chat.access.label_key()),
            AiAccess::ALL
                .iter()
                .map(|choice| i18n::t(choice.label_key()))
                .collect(),
            &cx.entity(),
            |this, index, cx| {
                if let Some(choice) = AiAccess::ALL.get(index).copied() {
                    this.set_access(choice, cx);
                }
            },
        );
        let share_rows = Switch::new("settings-share-rows")
            .checked(self.chat.share_rows)
            .on_click(cx.listener(|this, on: &bool, _, cx| this.set_share_rows(*on, cx)));
        let behaviour = card("settings.behaviour", IconName::Zap, cx)
            .child(row("chat.access", Some("chat.accessHint"), access, cx))
            .child(row(
                "chat.shareRows",
                Some("chat.shareRowsHint"),
                share_rows,
                cx,
            ));
        let privacy = card("settings.privacy", IconName::ShieldCheck, cx)
            .child(note(
                i18n::t(match self.backend.store.vault() {
                    Some(_) => "chat.privacyKeychain",
                    None => "chat.privacy",
                }),
                cx,
            ))
            .child(note(i18n::t("settings.credentials"), cx));
        columns(model, v_flex().gap_4().child(behaviour).child(privacy))
    }

    fn render_connection_settings(&self, cx: &mut Context<Self>) -> Div {
        let mut list = card("settings.savedConnections", IconName::Server, cx);
        if self.profiles.is_empty() {
            list = list.child(note(i18n::t("settings.noConnections"), cx));
        }
        for (index, profile) in self.profiles.iter().enumerate() {
            let config = &profile.config;
            let id = config.id.clone();
            let connected = self.connected.contains(&id);
            let mut details = format!("{} · {}", driver_label(config.driver), profile.env_name());
            if !config.host.is_empty() {
                details.push_str(&format!(" · {}", config.host));
            }
            let toggle = id.clone();
            let edit = profile.clone();
            list = list.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(ui::icon(IconName::Database)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().child(config.name.clone()))
                            .child(note(details, cx)),
                    )
                    .child(
                        Button::new(("settings-connect", index))
                            .outline()
                            .small()
                            .icon(ui::icon(if connected {
                                IconName::Unplug
                            } else {
                                IconName::Plug
                            }))
                            .label(i18n::t(if connected {
                                "settings.disconnect"
                            } else {
                                "settings.connect"
                            }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.connected.contains(&toggle) {
                                    this.disconnect(toggle.clone(), cx);
                                } else {
                                    this.connect(toggle.clone(), cx);
                                }
                            })),
                    )
                    .child(
                        Button::new(("settings-edit", index))
                            .ghost()
                            .small()
                            .icon(ui::icon(IconName::Pencil))
                            .label(i18n::t("settings.edit"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_connection_dialog(Some(edit.clone()), window, cx);
                            })),
                    )
                    .child(self.removal_button(
                        ("settings-delete", index),
                        "settings.delete",
                        Removal::Connection(id),
                        cx,
                    )),
            );
        }
        v_flex().gap_4().child(list).child(
            h_flex().child(
                Button::new("settings-add-connection")
                    .primary()
                    .icon(ui::icon(IconName::Plus))
                    .label(i18n::t("chat.addConnection"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_connection_dialog(None, window, cx);
                    })),
            ),
        )
    }

    fn set_backup_before_run(&mut self, on: bool, cx: &mut Context<Self>) {
        prefs::set_flag(&self.backend.store, crate::core::service::backup::FLAG, on);
        cx.notify();
    }

    fn render_data(&self, cx: &mut Context<Self>) -> Div {
        let chats = self.chat.history.len().to_string();
        let queries = prefs::query_history(&self.backend.store).len().to_string();
        let count = |key: &str, count: String, cx: &App| {
            note(i18n::tv(key, &[("count", count)]), cx).flex_1()
        };
        let history = card("settings.histories", IconName::Archive, cx)
            .child(
                h_flex()
                    .items_center()
                    .child(count("settings.chatCount", chats, cx))
                    .child(self.removal_button(
                        "clear-chats",
                        "settings.clear",
                        Removal::Chats,
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .items_center()
                    .child(count("settings.queryCount", queries, cx))
                    .child(self.removal_button(
                        "clear-queries",
                        "settings.clear",
                        Removal::Queries,
                        cx,
                    )),
            );
        let backup = Switch::new("settings-backup-before-run")
            .checked(prefs::flag(
                &self.backend.store,
                crate::core::service::backup::FLAG,
            ))
            .on_click(cx.listener(|this, on: &bool, _, cx| this.set_backup_before_run(*on, cx)));
        let backups = card("settings.backups", IconName::ShieldCheck, cx).child(row(
            "settings.backupBeforeRun",
            Some("settings.backupBeforeRunHint"),
            backup,
            cx,
        ));
        let path = self.backend.store.path().display().to_string();
        let file = card("settings.file", IconName::FileCog, cx)
            .child(div().text_xs().child(path))
            .child(note(
                i18n::t(match self.backend.store.vault() {
                    Some(_) => "settings.fileNoteKeychain",
                    None => "settings.fileNote",
                }),
                cx,
            ));
        columns(history, v_flex().gap_4().child(backups).child(file))
    }

    fn render_about(&self, cx: &mut Context<Self>) -> Div {
        let about = card("settings.about", IconName::Info, cx)
            .child(div().child(format!("FlashDB {}", env!("CARGO_PKG_VERSION"))))
            .child(note(i18n::t("settings.aboutText"), cx));
        let databases = card("settings.databases", IconName::Database, cx).children(
            [
                "PostgreSQL",
                "MySQL / MariaDB",
                "DuckDB",
                "MongoDB",
                "Redis",
            ]
            .map(|name| div().child(name)),
        );
        columns(
            v_flex().gap_4().child(about).child(self.render_updates(cx)),
            databases,
        )
    }

    fn render_updates(&self, cx: &mut Context<Self>) -> Div {
        let summary = self.update.summary().map(|(text, failed)| {
            div()
                .text_xs()
                .when(failed, |text| text.text_color(cx.theme().danger))
                .child(text)
        });
        let automatic = Switch::new("settings-update-check")
            .checked(self.checks_for_updates())
            .on_click(cx.listener(|this, on: &bool, _, cx| this.set_update_check(*on, cx)));
        card("settings.updates", IconName::Download, cx)
            .child(row("update.auto", Some("update.autoHint"), automatic, cx))
            .children(summary)
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("settings-check-updates")
                            .outline()
                            .label(i18n::t("update.check"))
                            .disabled(matches!(self.update.stage, Stage::Checking))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.check_for_updates(true, cx)),
                            ),
                    )
                    .children(self.update.available.is_some().then(|| {
                        Button::new("settings-update-now")
                            .primary()
                            .label(self.update_action_label())
                            .on_click(cx.listener(|this, _, _, cx| this.start_update(cx)))
                    })),
            )
    }
}

fn render_shortcuts(cx: &App) -> Div {
    let mut list = card("settings.shortcuts", IconName::Keyboard, cx);
    for shortcut in SHORTCUTS {
        let keys = div()
            .text_xs()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .child(describe_keys(shortcut.keys()));
        list = list.child(row(shortcut.label, None, keys, cx));
    }
    v_flex().child(list)
}
