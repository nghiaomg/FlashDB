//! PL/pgSQL debugger tab. Pick a function and give its arguments, one per line;
//! it stops on its first statement. Click a line number to set or clear a
//! breakpoint, then step, or continue to the next breakpoint. The stack and the
//! variables of the frame shown are beside the source.

use crate::app::{AppView, Tab, TabBody, run_backend};
use crate::core::model::driver::Driver;
use crate::core::service::debugger::{self, Reply, Snapshot};
use crate::core::sql::pldebug::{Routine, Step, VarClass};
use crate::i18n;
use crate::ui;
use gpui_kit::base::Disableable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::collections::BTreeSet;

pub struct DebuggerTab {
    pub connection_id: String,
    routines: Vec<Routine>,
    routine: Option<usize>,
    args: Entity<TextareaState>,
    /// The run that is stopped, while its routine waits for the user.
    run: Option<u64>,
    snapshot: Option<Snapshot>,
    /// The user's breakpoints, as (function, line).
    breakpoints: BTreeSet<(u32, u32)>,
    /// What the last run returned, once it has finished.
    outcome: Option<Result<String, String>>,
    error: Option<SharedString>,
    /// A request is in flight.
    busy: bool,
    /// Stop was pressed: answers still on their way are ignored.
    stopped: bool,
}

impl DebuggerTab {
    fn new(connection_id: String, args: Entity<TextareaState>) -> DebuggerTab {
        DebuggerTab {
            connection_id,
            routines: Vec::new(),
            routine: None,
            args,
            run: None,
            snapshot: None,
            breakpoints: BTreeSet::new(),
            outcome: None,
            error: None,
            busy: false,
            stopped: false,
        }
    }

    /// The run that is stopped, if any.
    pub fn run(&self) -> Option<u64> {
        self.run
    }

    fn selected(&self) -> Option<&Routine> {
        self.routine.and_then(|index| self.routines.get(index))
    }

    /// The breakpoints of the function shown, by line.
    fn lines_with_breakpoints(&self, oid: u32) -> BTreeSet<u32> {
        self.breakpoints
            .iter()
            .filter(|(function, _)| *function == oid)
            .map(|(_, line)| *line)
            .collect()
    }

    pub fn render(&self, tab_id: u64, cx: &mut Context<AppView>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        let danger = cx.theme().danger;
        let stopped = self.run.is_some() && self.snapshot.is_some();

        let header = h_flex()
            .gap_2()
            .items_center()
            .flex_wrap()
            .child(self.render_picker(tab_id, cx))
            .child(
                div()
                    .flex_1()
                    .min_w(px(220.))
                    .child(Textarea::new(&self.args)),
            )
            .child(
                Button::new("dbg-start")
                    .primary()
                    .small()
                    .label(i18n::t("debugger.start"))
                    .disabled(self.busy || stopped || self.selected().is_none())
                    .on_click(cx.listener(move |this, _, _, cx| this.start_debugging(tab_id, cx))),
            );

        let status = if self.busy {
            Some(i18n::t("debugger.running"))
        } else if let (true, Some(snapshot)) = (stopped, self.snapshot.as_ref()) {
            let name = snapshot
                .frames
                .iter()
                .find(|frame| frame.level == snapshot.level)
                .map(|frame| frame.name.clone())
                .unwrap_or_default();
            Some(i18n::tv(
                "debugger.stoppedAt",
                &[("name", name), ("line", snapshot.line.to_string())],
            ))
        } else {
            None
        };

        let body = if stopped {
            self.render_stopped(tab_id, cx)
        } else {
            self.render_idle(muted, danger)
        };

        v_flex()
            .size_full()
            .min_h_0()
            .gap_3()
            .p_3()
            .child(header)
            .when_some(self.error.clone(), |this, error| {
                this.child(div().text_sm().text_color(danger).child(error))
            })
            .when_some(status, |this, status| {
                this.child(div().text_sm().text_color(muted).child(status))
            })
            .child(body)
            .into_any_element()
    }

    fn render_picker(&self, tab_id: u64, cx: &mut Context<AppView>) -> AnyElement {
        let label = self
            .selected()
            .map(Routine::label)
            .unwrap_or_else(|| i18n::t("debugger.choose"));
        let options: Vec<String> = self.routines.iter().map(Routine::label).collect();
        let picker = ui::chooser(
            "dbg-routine",
            label,
            options,
            &cx.entity(),
            move |this: &mut AppView, index, cx| this.pick_routine(tab_id, index, cx),
        );
        if self.routines.is_empty() {
            return div()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(i18n::t("debugger.noRoutines"))
                .into_any_element();
        }
        picker
    }

    fn render_idle(&self, muted: Hsla, danger: Hsla) -> AnyElement {
        match &self.outcome {
            Some(Ok(value)) => div()
                .text_sm()
                .child(i18n::tv("debugger.returned", &[("value", value.clone())]))
                .into_any_element(),
            Some(Err(error)) => div()
                .text_sm()
                .text_color(danger)
                .child(error.clone())
                .into_any_element(),
            None => div()
                .text_sm()
                .text_color(muted)
                .child(i18n::t("debugger.hint"))
                .into_any_element(),
        }
    }

    fn render_stopped(&self, tab_id: u64, cx: &mut Context<AppView>) -> AnyElement {
        let Some(snapshot) = self.snapshot.as_ref() else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let accent = cx.theme().accent;
        let danger = cx.theme().danger;
        let oid = snapshot.oid;
        let breakpoints = self.lines_with_breakpoints(oid);

        let controls = h_flex()
            .gap_2()
            .child(
                Button::new("dbg-over")
                    .outline()
                    .small()
                    .label(i18n::t("debugger.stepOver"))
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.step_debugging(tab_id, Step::Over, cx)
                    })),
            )
            .child(
                Button::new("dbg-into")
                    .outline()
                    .small()
                    .label(i18n::t("debugger.stepInto"))
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.step_debugging(tab_id, Step::Into, cx)
                    })),
            )
            .child(
                Button::new("dbg-continue")
                    .primary()
                    .small()
                    .label(i18n::t("debugger.continue"))
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.step_debugging(tab_id, Step::Continue, cx)
                    })),
            )
            .child(
                Button::new("dbg-stop")
                    .ghost()
                    .small()
                    .label(i18n::t("debugger.stop"))
                    .on_click(cx.listener(move |this, _, _, cx| this.stop_debugging(tab_id, cx))),
            );

        let mut lines = v_flex()
            .id("dbg-source")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll();
        for (index, text) in snapshot.source.iter().enumerate() {
            let line = index as u32 + 1;
            let has_breakpoint = breakpoints.contains(&line);
            let current = line == snapshot.line;
            lines = lines.child(
                h_flex()
                    .id(("dbg-line", line as usize))
                    .gap_2()
                    .px_2()
                    .items_center()
                    .when(current, |this| this.bg(accent))
                    .child(
                        div()
                            .id(("dbg-bp", line as usize))
                            .w(px(12.))
                            .h(px(12.))
                            .flex_shrink_0()
                            .rounded_full()
                            .cursor_pointer()
                            .when(has_breakpoint, |this| this.bg(danger))
                            .when(!has_breakpoint, |this| this.border_1().border_color(muted))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_breakpoint(tab_id, oid, line, cx)
                            })),
                    )
                    .child(
                        div()
                            .w(px(40.))
                            .flex_shrink_0()
                            .text_right()
                            .text_color(muted)
                            .font_family(ui::MONO)
                            .child(line.to_string()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(ui::MONO)
                            .child(text.clone()),
                    ),
            );
        }

        let mut frames = v_flex().gap_1();
        for frame in &snapshot.frames {
            let level = frame.level;
            let selected = level == snapshot.level;
            frames = frames.child(
                v_flex()
                    .id(("dbg-frame", level as usize))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .when(selected, |this| this.bg(accent))
                    .cursor_pointer()
                    .child(div().text_sm().child(frame.name.clone()))
                    .child(div().text_xs().text_color(muted).child(i18n::tv(
                        "debugger.frameLine",
                        &[("line", frame.line.to_string())],
                    )))
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.show_frame(tab_id, level, cx)),
                    ),
            );
        }

        let mut vars = v_flex().gap_1();
        for var in &snapshot.vars {
            let class = match var.class {
                VarClass::Argument => i18n::t("debugger.argument"),
                VarClass::Local => i18n::t("debugger.local"),
            };
            vars = vars.child(
                v_flex()
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(var.name.clone()),
                            )
                            .child(div().text_xs().text_color(muted).child(class))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child(var.type_name.clone()),
                            ),
                    )
                    .child(
                        div().text_sm().font_family(ui::MONO).child(
                            var.value
                                .clone()
                                .unwrap_or_else(|| i18n::t("debugger.null")),
                        ),
                    ),
            );
        }

        v_flex()
            .flex_1()
            .min_h_0()
            .gap_3()
            .child(controls)
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .border_1()
                            .border_color(cx.theme().border)
                            .rounded_md()
                            .child(lines),
                    )
                    .child(
                        v_flex()
                            .w(px(300.))
                            .flex_shrink_0()
                            .gap_3()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(i18n::t("debugger.stack")),
                            )
                            .child(frames)
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(i18n::t("debugger.variables")),
                            )
                            .child(vars),
                    ),
            )
            .into_any_element()
    }
}

/// The arguments the form gives: one per line, an empty line is NULL, and
/// missing lines are NULL too.
fn parse_args(text: &str, count: usize) -> Result<Vec<Option<String>>, String> {
    let text = text.trim_end_matches(['\r', '\n']);
    let lines: Vec<&str> = if text.is_empty() {
        Vec::new()
    } else {
        text.split('\n')
            .map(|line| line.trim_end_matches('\r'))
            .collect()
    };
    if lines.len() > count {
        return Err(i18n::tv(
            "debugger.tooManyArgs",
            &[("count", count.to_string())],
        ));
    }
    Ok((0..count)
        .map(|index| {
            lines
                .get(index)
                .filter(|line| !line.is_empty())
                .map(|line| line.to_string())
        })
        .collect())
}

impl AppView {
    /// Opens the PL/pgSQL debugger on the active PostgreSQL connection, or
    /// switches to the one already open.
    pub fn open_debugger(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(connection_id) = self.active_connection.clone() else {
            return;
        };
        if self.table_driver(&connection_id) != Driver::Postgres {
            return;
        }
        if let Some(id) = self
            .tabs
            .iter()
            .find(|tab| {
                matches!(&tab.body, TabBody::Debugger(debugger) if debugger.connection_id == connection_id)
            })
            .map(|tab| tab.id)
        {
            self.active_tab = Some(id);
            cx.notify();
            return;
        }
        let args = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder(i18n::t("debugger.argsHint"))
                .auto_grow(2, 6)
        });
        let id = self.next_id();
        self.tabs.push(Tab {
            id,
            title: i18n::t("tabs.debuggerTitle").into(),
            body: TabBody::Debugger(DebuggerTab::new(connection_id, args)),
        });
        self.active_tab = Some(id);
        self.load_routines(id, cx);
        cx.notify();
    }

    fn debugger_mut(&mut self, tab_id: u64) -> Option<&mut DebuggerTab> {
        match self
            .tabs
            .iter_mut()
            .find(|tab| tab.id == tab_id)
            .map(|tab| &mut tab.body)
        {
            Some(TabBody::Debugger(debugger)) => Some(debugger),
            _ => None,
        }
    }

    fn load_routines(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(debugger) = self.debugger_mut(tab_id) else {
            return;
        };
        let connection = debugger.connection_id.clone();
        debugger.busy = true;
        cx.notify();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { debugger::routines(&backend, &connection).await },
            move |this, outcome: Result<Vec<Routine>, String>, cx| {
                let Some(debugger) = this.debugger_mut(tab_id) else {
                    return;
                };
                debugger.busy = false;
                match outcome {
                    Ok(routines) => {
                        debugger.routines = routines;
                        debugger.error = None;
                    }
                    Err(error) => debugger.error = Some(error.into()),
                }
                cx.notify();
            },
        );
    }

    fn pick_routine(&mut self, tab_id: u64, index: usize, cx: &mut Context<Self>) {
        if let Some(debugger) = self.debugger_mut(tab_id) {
            debugger.routine = Some(index);
            debugger.error = None;
        }
        cx.notify();
    }

    fn start_debugging(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(debugger) = self.debugger_mut(tab_id) else {
            return;
        };
        let Some(routine) = debugger.selected().cloned() else {
            return;
        };
        let text = debugger.args.read(cx).value().to_string();
        let args = match parse_args(&text, routine.arg_names.len()) {
            Ok(args) => args,
            Err(error) => {
                debugger.error = Some(error.into());
                cx.notify();
                return;
            }
        };
        let connection = debugger.connection_id.clone();
        let breakpoints: Vec<(u32, u32)> = debugger.breakpoints.iter().copied().collect();
        debugger.busy = true;
        debugger.stopped = false;
        debugger.error = None;
        debugger.outcome = None;
        debugger.snapshot = None;
        debugger.run = None;
        cx.notify();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move {
                let reply = debugger::start(&backend, &connection, &routine, &args).await?;
                if let Reply::Paused { id, .. } = &reply {
                    for (oid, line) in breakpoints {
                        debugger::set_breakpoint(&backend, *id, oid, line, true).await?;
                    }
                }
                Ok::<Reply, String>(reply)
            },
            move |this, outcome: Result<Reply, String>, cx| this.apply_reply(tab_id, outcome, cx),
        );
    }

    fn step_debugging(&mut self, tab_id: u64, step: Step, cx: &mut Context<Self>) {
        let Some(debugger) = self.debugger_mut(tab_id) else {
            return;
        };
        let Some(id) = debugger.run else {
            return;
        };
        if debugger.busy {
            return;
        }
        debugger.busy = true;
        debugger.error = None;
        cx.notify();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { debugger::step(&backend, id, step).await },
            move |this, outcome: Result<Reply, String>, cx| this.apply_reply(tab_id, outcome, cx),
        );
    }

    fn show_frame(&mut self, tab_id: u64, level: u32, cx: &mut Context<Self>) {
        let Some(debugger) = self.debugger_mut(tab_id) else {
            return;
        };
        let Some(id) = debugger.run else {
            return;
        };
        if debugger.busy {
            return;
        }
        debugger.busy = true;
        cx.notify();
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { debugger::show_frame(&backend, id, level).await },
            move |this, outcome: Result<Reply, String>, cx| this.apply_reply(tab_id, outcome, cx),
        );
    }

    fn toggle_breakpoint(&mut self, tab_id: u64, oid: u32, line: u32, cx: &mut Context<Self>) {
        let Some(debugger) = self.debugger_mut(tab_id) else {
            return;
        };
        if debugger.busy {
            return;
        }
        let on = !debugger.breakpoints.contains(&(oid, line));
        if on {
            debugger.breakpoints.insert((oid, line));
        } else {
            debugger.breakpoints.remove(&(oid, line));
        }
        let run = debugger.run;
        cx.notify();
        let Some(id) = run else {
            return;
        };
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { debugger::set_breakpoint(&backend, id, oid, line, on).await },
            move |this, outcome: Result<(), String>, cx| {
                if let (Err(error), Some(debugger)) = (outcome, this.debugger_mut(tab_id)) {
                    debugger.error = Some(error.into());
                }
                cx.notify();
            },
        );
    }

    fn stop_debugging(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(debugger) = self.debugger_mut(tab_id) else {
            return;
        };
        let run = debugger.run.take();
        debugger.snapshot = None;
        debugger.stopped = true;
        debugger.busy = false;
        cx.notify();
        let Some(id) = run else {
            return;
        };
        run_backend(
            cx,
            self.backend.clone(),
            move |backend| async move { debugger::stop(&backend, id).await },
            move |_, _: Result<(), String>, cx| cx.notify(),
        );
    }

    /// Takes the answer of a run request. After Stop, the answers still on
    /// their way are dropped.
    fn apply_reply(&mut self, tab_id: u64, outcome: Result<Reply, String>, cx: &mut Context<Self>) {
        let Some(debugger) = self.debugger_mut(tab_id) else {
            return;
        };
        debugger.busy = false;
        if debugger.stopped {
            cx.notify();
            return;
        }
        match outcome {
            Ok(Reply::Paused { id, snapshot }) => {
                debugger.run = Some(id);
                debugger.snapshot = Some(snapshot);
                debugger.error = None;
                debugger.outcome = None;
            }
            Ok(Reply::Finished(result)) => {
                debugger.run = None;
                debugger.snapshot = None;
                debugger.outcome = Some(result);
            }
            Err(error) => debugger.error = Some(error.into()),
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::parse_args;

    #[test]
    fn one_argument_per_line_with_empty_as_null() {
        assert_eq!(
            parse_args("4\n\nx", 3).unwrap(),
            vec![Some("4".to_string()), None, Some("x".to_string())]
        );
    }

    #[test]
    fn missing_lines_are_null_and_a_trailing_newline_is_ignored() {
        assert_eq!(parse_args("4\n", 2).unwrap(), vec![Some("4".into()), None]);
        assert_eq!(parse_args("", 1).unwrap(), vec![None]);
    }

    #[test]
    fn too_many_lines_are_refused() {
        assert!(parse_args("1\n2\n3", 2).is_err());
    }

    #[test]
    fn crlf_line_endings_are_read() {
        assert_eq!(
            parse_args("1\r\n2\r\n", 2).unwrap(),
            vec![Some("1".into()), Some("2".into())]
        );
    }
}
