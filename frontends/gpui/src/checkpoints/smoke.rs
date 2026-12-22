//! Drive the Sessions menu on an isolated owner. Run the relaunch half against the same history.
use super::*;
use graffitty_client_config::bindings::Action;

/// Test-only bounds probe registered during `--test-checkpoint-menu`.
#[derive(Clone, Copy, Default)]
pub(super) struct SaveGeometryProbe {
    viewport: Option<Size<Pixels>>,
    pub dialog: Option<Bounds<Pixels>>,
    pub title: Option<Bounds<Pixels>>,
    pub dropdown: Option<Bounds<Pixels>>,
    pub machines: Option<Bounds<Pixels>>,
    pub details: Option<Bounds<Pixels>>,
    pub details_text: Option<Bounds<Pixels>>,
    pub cancel: Option<Bounds<Pixels>>,
    pub save: Option<Bounds<Pixels>>,
}
impl Global for SaveGeometryProbe {}

pub(super) fn probe_bounds(
    set: fn(&mut SaveGeometryProbe, Bounds<Pixels>),
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, win, cx| {
            if cx.has_global::<SaveGeometryProbe>() {
                let probe = cx.global_mut::<SaveGeometryProbe>();
                probe.viewport = Some(win.viewport_size());
                set(probe, bounds);
            }
        },
    )
    .absolute()
    .inset_0()
}

#[derive(Clone, Copy)]
struct SaveBaseline {
    viewport: Size<Pixels>,
    dialog: Bounds<Pixels>,
    title: Bounds<Pixels>,
    dropdown: Bounds<Pixels>,
    details: Bounds<Pixels>,
    cancel: Bounds<Pixels>,
    save: Bounds<Pixels>,
}

#[derive(Default)]
struct SaveGeometryTrial {
    stage: u8,
    done: bool,
    saved_embedded: bool,
    baseline: Option<SaveBaseline>,
    pre_scroll_text_y: Option<Pixels>,
}

impl SaveGeometryTrial {
    fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<bool> {
        if self.done {
            return Ok(true);
        }
        if ui.frames.is_empty() {
            return Ok(false);
        }
        // macOS may finish sizing the host after the first frame. Compare
        // positions only across frames painted in the same viewport.
        if self.stage >= 2 {
            let viewport = win.viewport_size();
            if self.baseline.is_some_and(|base| base.viewport != viewport) {
                ui.checkpoints.save.as_mut().unwrap().expanded = false;
                self.baseline = None;
                self.stage = 1;
                cx.notify();
                return Ok(false);
            }
            if cx.global::<SaveGeometryProbe>().viewport != Some(viewport) {
                win.refresh();
                return Ok(false);
            }
        }
        match self.stage {
            0 => {
                let template = Machine::all(Some(ui), cx)
                    .into_iter()
                    .next()
                    .context("missing machine for checkpoint save geometry check")?;
                let machines: Vec<Machine> = [
                    "This Computer",
                    "Alpha",
                    "Bravo",
                    "Charlie",
                    "Delta",
                    "Echo",
                ]
                .into_iter()
                .map(|label| {
                    let mut machine = template.clone();
                    machine.label = label.to_owned();
                    machine
                })
                .collect();
                let long_message = (1..=20)
                    .map(|i| format!("Line {i}: checkpoint save geometry overflow check"))
                    .collect::<Vec<_>>()
                    .join("\n");
                self.saved_embedded = ui.checkpoints.embedded;
                ui.checkpoints.embedded = true;
                ui.checkpoints.drag = Default::default();
                ui.checkpoints.menu = Some(List {
                    title: SAVE.into(),
                    body: None,
                    rows: Vec::new(),
                    selected: 0,
                });
                ui.checkpoints.save = Some(SaveForm {
                    machines,
                    selected: 0,
                    expanded: false,
                    preview: Some([1, 1, 1, 0]),
                    message: Some(long_message),
                });
                *cx.global_mut::<SaveGeometryProbe>() = Default::default();
                cx.notify();
                win.refresh();
                self.stage = 1;
            }
            1 => {
                // Wait for viewport measurement to settle so modal fit_scale is stable.
                if ui.checkpoints.viewport.get() != Some(win.viewport_size()) {
                    return Ok(false);
                }
                *cx.global_mut::<SaveGeometryProbe>() = Default::default();
                cx.notify();
                win.refresh();
                self.stage = 2;
            }
            2 => {
                let probe = *cx.global::<SaveGeometryProbe>();
                let (
                    Some(dialog),
                    Some(title),
                    Some(dropdown),
                    Some(details),
                    Some(details_text),
                    Some(cancel),
                    Some(save),
                ) = (
                    probe.dialog,
                    probe.title,
                    probe.dropdown,
                    probe.details,
                    probe.details_text,
                    probe.cancel,
                    probe.save,
                )
                else {
                    return Ok(false);
                };
                ensure!(
                    probe.machines.is_none(),
                    "server list should be closed before clicking dropdown: {:?}",
                    probe.machines
                );
                ensure!(
                    dialog.size.width > px(0.) && dialog.size.height > px(0.),
                    "invalid Save modal bounds: {dialog:?}"
                );
                ensure!(
                    title.top() >= dialog.top()
                        && cancel.bottom() <= dialog.bottom()
                        && save.bottom() <= dialog.bottom(),
                    "Save modal title/buttons out of dialog bounds: dialog={dialog:?} title={title:?} cancel={cancel:?} save={save:?}"
                );
                ensure!(
                    details_text.size.height > details.size.height + px(20.),
                    "Save details fixture did not overflow: details={details:?} text={details_text:?}"
                );
                self.baseline = Some(SaveBaseline {
                    viewport: win.viewport_size(),
                    dialog,
                    title,
                    dropdown,
                    details,
                    cancel,
                    save,
                });
                let click = dropdown.center();
                let window = win.window_handle();
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, win, cx| {
                        win.dispatch_event(
                            gpui::PlatformInput::MouseDown(MouseDownEvent {
                                position: click,
                                button: MouseButton::Left,
                                click_count: 1,
                                ..Default::default()
                            }),
                            cx,
                        );
                        win.dispatch_event(
                            gpui::PlatformInput::MouseUp(MouseUpEvent {
                                position: click,
                                button: MouseButton::Left,
                                click_count: 1,
                                ..Default::default()
                            }),
                            cx,
                        );
                        *cx.global_mut::<SaveGeometryProbe>() = Default::default();
                        win.refresh();
                    });
                });
                self.stage = 3;
            }
            3 => {
                let expanded = ui.checkpoints.save.as_ref().is_some_and(|f| f.expanded);
                let probe = *cx.global::<SaveGeometryProbe>();
                let (Some(dialog), Some(title), Some(machines), Some(cancel), Some(save)) = (
                    probe.dialog,
                    probe.title,
                    probe.machines,
                    probe.cancel,
                    probe.save,
                ) else {
                    return Ok(false);
                };
                ensure!(expanded, "clicking Server dropdown did not open list");
                let base = self.baseline.unwrap();
                ensure!(
                    machines.size.height > px(20.),
                    "opened Server list has zero/tiny height: {machines:?}"
                );
                // Only the list opens: it drops below the dropdown inside the
                // dialog, and the form behind it neither reflows nor scrolls.
                ensure!(
                    machines.top() >= base.dropdown.bottom() && machines.bottom() <= dialog.bottom(),
                    "opened Server list left the dialog: dropdown={:?} list={machines:?} dialog={dialog:?}",
                    base.dropdown
                );
                let (Some(dropdown), Some(details)) = (probe.dropdown, probe.details) else {
                    return Ok(false);
                };
                ensure!(
                    dropdown == base.dropdown && details == base.details,
                    "opening Server list reflowed the form: dropdown before={:?} after={dropdown:?}, details before={:?} after={details:?}",
                    base.dropdown,
                    base.details
                );
                ensure!(
                    dialog == base.dialog,
                    "opening Server list changed Save modal bounds: before={:?} after={dialog:?}",
                    base.dialog
                );
                ensure!(
                    title == base.title,
                    "opening Server list moved Save modal title: before={:?} after={title:?}",
                    base.title
                );
                ensure!(
                    cancel == base.cancel && save == base.save,
                    "opening Server list moved Save modal buttons: cancel before={:?} after={cancel:?}, save before={:?} after={save:?}",
                    base.cancel,
                    base.save
                );
                // Dismiss the server popup via the dismiss layer over the title bar.
                let dismiss = base.title.center();
                let window = win.window_handle();
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, win, cx| {
                        win.dispatch_event(
                            gpui::PlatformInput::MouseDown(MouseDownEvent {
                                position: dismiss,
                                button: MouseButton::Left,
                                click_count: 1,
                                ..Default::default()
                            }),
                            cx,
                        );
                        win.dispatch_event(
                            gpui::PlatformInput::MouseUp(MouseUpEvent {
                                position: dismiss,
                                button: MouseButton::Left,
                                click_count: 1,
                                ..Default::default()
                            }),
                            cx,
                        );
                        *cx.global_mut::<SaveGeometryProbe>() = Default::default();
                        win.refresh();
                    });
                });
                self.stage = 4;
            }
            4 => {
                if ui.checkpoints.save.as_ref().is_some_and(|f| f.expanded) {
                    return Ok(false);
                }
                let probe = *cx.global::<SaveGeometryProbe>();
                let (Some(details), Some(details_text)) = (probe.details, probe.details_text) else {
                    return Ok(false);
                };
                self.pre_scroll_text_y = Some(details_text.origin.y);
                let base = self.baseline.unwrap();
                let details_center = details.center();
                let title_center = base.title.center();
                let window = win.window_handle();
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, win, cx| {
                        for position in [details_center, title_center] {
                            win.dispatch_event(
                                gpui::PlatformInput::Scroll(gpui::ScrollEvent {
                                    position,
                                    delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-80.))),
                                    ..Default::default()
                                }),
                                cx,
                            );
                        }
                        *cx.global_mut::<SaveGeometryProbe>() = Default::default();
                        win.refresh();
                    });
                });
                self.stage = 5;
            }
            5 => {
                let probe = *cx.global::<SaveGeometryProbe>();
                let (Some(dialog), Some(title), Some(details_text), Some(cancel), Some(save)) = (
                    probe.dialog,
                    probe.title,
                    probe.details_text,
                    probe.cancel,
                    probe.save,
                ) else {
                    return Ok(false);
                };
                let base = self.baseline.unwrap();
                let before_y = self.pre_scroll_text_y.unwrap();
                ensure!(
                    details_text.origin.y < before_y - px(10.),
                    "scrolling Save details did not move content: before={before_y:?} after={:?}",
                    details_text.origin.y
                );
                ensure!(
                    title == base.title,
                    "scrolling Save modal moved title: before={:?} after={title:?}",
                    base.title
                );
                ensure!(
                    dialog == base.dialog,
                    "scrolling Save modal changed dialog bounds: before={:?} after={dialog:?}",
                    base.dialog
                );
                ensure!(
                    cancel == base.cancel && save == base.save,
                    "scrolling Save modal moved buttons: cancel before={:?} after={cancel:?}, save before={:?} after={save:?}",
                    base.cancel,
                    base.save
                );
                ui.close_checkpoints(cx);
                ui.checkpoints.embedded = self.saved_embedded;
                ui.checkpoints.drag = Default::default();
                self.done = true;
                println!("Checkpoint save geometry check passed");
                return Ok(true);
            }
            _ => unreachable!(),
        }
        Ok(false)
    }
}

#[derive(Default)]
pub(in crate::checkpoints) struct Trial {
    phase: usize,
    geometry: SaveGeometryTrial,
    before: Vec<String>,
    windows: usize,
    workspace: String,
    expected: Vec<usize>,
}

impl Trial {
    fn select(&mut self, ui: &mut Desktop, tag: &str, cx: &mut Context<Desktop>) -> Result<bool> {
        let Some(menu) = &ui.checkpoints.menu else {
            return Ok(false);
        };
        let Some(index) = menu
            .rows
            .iter()
            .position(|(_, c)| matches!(c,Choice::Restore(t,..) if *t==tag))
        else {
            return Ok(false);
        };
        let Choice::Restore(_, path, _) = &menu.rows[index].1 else {
            unreachable!()
        };
        let saved: Value = serde_json::from_slice(&std::fs::read(path)?)?;
        self.expected = saved["windows"][0]["tabs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["tree"]["windows"].as_array().unwrap().len())
            .collect();
        let before = capture_local(&ui.connection.descriptor)?;
        self.before = before["windows"].as_array().context("missing sessions")?.iter()
            .filter_map(|w| w["workspace"].as_str().map(str::to_owned)).collect();
        self.windows = cx.windows().iter().filter(|w| w.downcast::<Desktop>().is_some()).count();
        self.workspace = ui.workspace.clone();
        ui.checkpoint_choose(index, cx);
        Ok(true)
    }

    fn restored(&mut self, ui: &Desktop, cx: &App) -> bool {
        if ui.checkpoints.busy || cx.windows().iter().filter(|w| w.downcast::<Desktop>().is_some()).count() != self.windows || ui.workspace != self.workspace {
            return false;
        }
        let Ok(saved) = capture_local(&ui.connection.descriptor) else { return false };
        saved["windows"].as_array().into_iter().flatten().any(|w| {
            let Some(id) = w["workspace"].as_str() else { return false };
            !self.before.iter().any(|old| old == id)
                && w["tabs"].as_array().into_iter().flatten()
                    .map(|tab| tab["tree"]["windows"].as_array().map_or(0, Vec::len))
                    .eq(self.expected.iter().copied())
        })
    }

    fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
        relaunch: bool,
    ) -> Result<bool> {
        let save_error = std::env::args().any(|a| a == "--test-checkpoint-save-error");
        if !relaunch && !save_error && !self.geometry.done {
            self.geometry.step(ui, win, cx)?;
            return Ok(false);
        }
        if let Some(form) = &ui.checkpoints.save {
            if !ui.checkpoint_embedded() && ui.checkpoints.window.is_none_or(|w|w.try_read(cx).is_none()) {
                return Ok(false);
            }
            if ui.checkpoints.busy { return Ok(false); }
            if let Some(message) = &form.message
                && !std::env::args().any(|a| a=="--test-checkpoint-save-error") {
                ensure!(message.starts_with(&ui.label("Checkpoint saved")), "save failed: {message}");
                ensure!(message.contains(&form.machines[form.selected].label) && message.contains(".json"), "missing machine or path");
            }
            if form.message.is_none() {
                if let Some(preview) = form.preview {
                    ensure!(preview[0] > 0 && preview[2] > 0, "empty checkpoint preview");
                    ensure!(form.machines[form.selected].local, "local machine is not the default");
                    ui.submit_checkpoint(cx);
                    if self.phase == 9 && !relaunch {
                        ui.close_checkpoints(cx);
                    }
                }
                return Ok(false);
            }
        }
        if std::env::args().any(|a| a == "--test-checkpoint-save-error") {
            match self.phase {
                0 if !ui.frames.is_empty() => {
                    ui.perform(Action::SaveCheckpoint, cx)?;
                    self.phase = 1;
                }
                1 if !ui.checkpoints.busy && !ui.frames.is_empty() => {
                    let body = ui.checkpoints.save.as_ref().and_then(|form| form.message.as_deref())
                        .context("missing checkpoint error")?;
                    ensure!(!body.is_empty() && !body.starts_with(&ui.label("Checkpoint saved")), "expected save failure");
                    println!("Save error returned to the live terminal: {body}");
                    return Ok(true);
                }
                _ => {}
            }
            return Ok(false);
        }
        if let Some(e) = ui.messages.latest() {
            anyhow::bail!("phase {}: {e}", self.phase)
        }
        let phase = self.phase;
        if relaunch {
            match phase {
                0 if !ui.frames.is_empty() => ui.checkpoint_history("manual", cx),
                1 if self.select(ui, "manual", cx)? => {}
                2 if self.restored(ui, cx) => return Ok(true),
                _ => return Ok(false),
            }
        } else {
            match phase {
                0 if !ui.frames.is_empty() => ui.checkpoint_menu(cx),
                1 => {
                    if !ui.checkpoint_embedded() && ui.checkpoints.window.is_none() {
                        return Ok(false);
                    }
                    let window = ui.checkpoints.window.map(|w| w.window_id());
                    ui.checkpoint_choose(0, cx);
                    ensure!(ui.checkpoints.window.map(|w| w.window_id()) == window, "Save replaced the checkpoint window");
                    ui.checkpoint_key(&Keystroke::parse("escape")?, cx);
                    ensure!(
                        ui.checkpoints.menu.is_none() && !ui.checkpoints.busy,
                        "cancel triggered a save"
                    );
                    ui.checkpoint_menu(cx);
                    ui.checkpoint_choose(0, cx);
                }
                2 if ui
                    .checkpoints
                    .save
                    .as_ref()
                    .is_some_and(|m| m.message.as_deref().is_some_and(|text| text.starts_with(&ui.label("Checkpoint saved")))) =>
                {
                    ui.close_checkpoints(cx);
                    ui.perform(Action::NewTab, cx)?;
                }
                3 if ui.state.order.len() == 2 && ui.pane.is_some() => {
                    ui.perform(Action::NewPaneRight, cx)?
                }
                4 if ui.state.order.len() == 2
                    && ui
                        .state
                        .layout
                        .tabs
                        .values()
                        .map(|t| t.windows.len())
                        .sum::<usize>()
                        == 3 =>
                {
                    cli(
                        &ui.connection.descriptor,
                        &["checkpoint", "save", "--tag", "auto"],
                    )?;
                    ui.checkpoint_menu(cx);
                    ui.checkpoint_choose(1, cx);
                }
                5 if self.select(ui, "manual", cx)? => {
                    ensure!(self.expected == [1], "manual layout")
                }
                6 if self.restored(ui, cx) => {
                    ui.checkpoint_menu(cx);
                    ui.checkpoint_choose(2, cx);
                }
                7 if self.select(ui, "auto", cx)? => {
                    ensure!(self.expected == [1, 2], "auto layout: {:?}", self.expected)
                }
                8 if self.restored(ui, cx) => ui.perform(Action::SaveCheckpoint, cx)?,
                9 if !ui.checkpoints.busy => {
                    ensure!(ui.checkpoints.menu.is_none(), "save reopened a closed dialog");
                    let (title, body) = cx.global::<notifications::History>().latest_message()
                        .context("missing save notification")?;
                    ensure!(title == "Checkpoint saved" && body.contains(".json"), "missing save receipt");
                    return Ok(true);
                }
                _ => return Ok(false),
            }
        }
        println!("Checkpoint phase {} passed", self.phase);
        self.phase += 1;
        Ok(false)
    }
}

pub(crate) fn run(handle: WindowHandle<Desktop>, relaunch: bool, cx: &mut App) {
    if !relaunch && !std::env::args().any(|a| a == "--test-checkpoint-save-error") {
        cx.set_global(SaveGeometryProbe::default());
    }
    cx.spawn(async move |cx| {
        let start = std::time::Instant::now();
        let mut trial = Trial::default();
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(100))
                .await;
            match handle.update(cx, |ui, win, cx| trial.step(ui, win, cx, relaunch)) {
                Ok(Ok(false)) if start.elapsed().as_secs() < 150 => continue,
                Ok(Ok(true)) => {
                    println!("Checkpoint verification passed");
                    cx.update(|cx| cx.quit());
                    break;
                }
                other => {
                    eprintln!(
                        "Checkpoint smoke failed in phase {} (save geometry stage {}, done={}): {other:?}",
                        trial.phase, trial.geometry.stage, trial.geometry.done
                    );
                    let _ = handle.update(cx, |ui, _, _| ui.connection.stop_owned());
                    std::process::exit(1)
                }
            }
        }
    })
    .detach();
}
