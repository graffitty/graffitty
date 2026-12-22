//! The effect gate: one-shot settles, holds (the user's switches, the Off
//! profile, the focused pane's effect holds, `[[rules]]` scopes) and each
//! effect's eased weight. Godot's EffectControl, PaneEffectHolds and
//! ContextRules.
use graffitty_client_config::config::{Names, Rule, RuleAction, RuleEvent};
use graffitty_protocol::osc::EFFECTS;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

pub type Name = &'static str;

/// Godot's graffitty/effects.gd GROUPS (`all` is every effect).
fn group(name: &str) -> Option<&'static [Name]> {
    Some(match name {
        "all" => &EFFECTS,
        "camera" => &["camera.zoom", "camera.tilt", "camera.drift", "camera.shake", "camera.dof"],
        "sheet" => &["sheet.curvature", "sheet.ripple", "sheet.splash", "sheet.gloss", "sheet.shadow"],
        // Existing bursts and trails keep aging.
        "typing" => &[
            "camera.zoom", "camera.tilt", "camera.drift", "camera.shake", "camera.dof",
            "sheet.curvature", "sheet.ripple", "sheet.splash", "lighting", "pane_zoom",
        ],
        _ => return None,
    })
}

fn expand<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<Name> {
    let mut selected = Vec::new();
    for name in names {
        let members = group(name).unwrap_or_else(|| {
            EFFECTS.iter().position(|known| *known == name).map_or(&[][..], |i| &EFFECTS[i..=i])
        });
        for member in members {
            if !selected.contains(member) {
                selected.push(*member);
            }
        }
    }
    selected
}

/// Godot's Effects.resolve: `include` (default `all`) minus `exclude`.
pub fn resolve(include: Option<&[String]>, exclude: Option<&[String]>) -> Vec<Name> {
    let excluded = expand(exclude.into_iter().flatten().map(String::as_str));
    let included = match include {
        Some(names) => expand(names.iter().map(String::as_str)),
        None => expand(["all"]),
    };
    included.into_iter().filter(|name| !excluded.contains(name)).collect()
}

/// PaneEffectHolds.resolve: every hold's `off`, minus every hold's `on`.
pub fn resolve_holds(holds: &Value) -> Vec<Name> {
    let names = |key: &str| -> Vec<String> {
        let mut out = Vec::new();
        for hold in holds.as_array().into_iter().flatten() {
            for name in hold[key].as_array().into_iter().flatten().filter_map(Value::as_str) {
                if !out.iter().any(|known| known == name) {
                    out.push(name.to_owned());
                }
            }
        }
        out
    };
    resolve(Some(&names("off")), Some(&names("on")))
}

/// The focused pane and the program in it (Godot's ContextRules context).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppContext {
    pub pane: String,
    pub app: String,
    pub pid: i64,
    pub started: String,
}

impl AppContext {
    /// `app` is the pane's topology `app` object; empty for browsers.
    pub fn new(pane: String, app: &Value) -> Self {
        Self {
            pane,
            app: app["id"].as_str().unwrap_or_default().to_owned(),
            pid: app["pid"].as_i64().unwrap_or(-1),
            started: match &app["started"] {
                Value::Null => String::new(),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            },
        }
    }
}

fn names_match(expected: &Option<Names>, actual: &str) -> bool {
    match expected {
        None => true,
        Some(Names::One(name)) => name == actual,
        Some(Names::Many(names)) => names.iter().any(|name| name == actual),
    }
}

/// graffitty/rule.gd:matches. Scoped (`active`) rules match any event.
fn rule_matches(rule: &Rule, event: Option<RuleEvent>, context: &AppContext) -> bool {
    (rule.event == RuleEvent::Active || event == Some(rule.event))
        && names_match(&rule.app, &context.app)
        && names_match(&rule.pane, &context.pane)
}

/// What a context change asks the host to do beyond the gate itself.
#[derive(Debug, Default, PartialEq)]
pub struct Expire {
    /// A settle or new hold covered `pane_zoom`.
    pub pane_zoom: bool,
    /// It covered the whole typing group (pane_zoom aside): typing activity ends.
    pub typing: bool,
}

impl Expire {
    fn add(&mut self, effects: &[Name]) {
        self.pane_zoom |= effects.contains(&"pane_zoom");
        self.typing |= group("typing").unwrap().iter().all(|name| *name == "pane_zoom" || effects.contains(name));
    }
}

#[derive(Default)]
pub struct Gate {
    settled: BTreeSet<Name>,
    holds: BTreeMap<u64, Vec<Name>>,
    weights: BTreeMap<Name, f32>,
    next_id: u64,
    last: Option<Instant>,
    /// PaneEffectHolds: the focused pane's selection and its hold.
    pane_selected: Vec<Name>,
    pane_hold: Option<u64>,
    /// ContextRules: the configured rules, the last context and the holds
    /// of `active` rules that match it, by rule index.
    rules: Vec<Rule>,
    context: Option<AppContext>,
    active: BTreeMap<usize, u64>,
}

impl Gate {
    /// EffectControl.settle: off until the next key.
    pub fn settle(&mut self, effects: &[Name], expire: &mut Expire) {
        self.settled.extend(effects.iter().copied());
        expire.add(effects);
    }

    /// EffectControl.hold: off until released.
    pub fn hold(&mut self, effects: &[Name], expire: &mut Expire) -> u64 {
        self.next_id += 1;
        self.holds.insert(self.next_id, effects.to_vec());
        expire.add(effects);
        self.next_id
    }

    pub fn release(&mut self, id: u64) {
        self.holds.remove(&id);
    }

    /// A keystroke: one-shot settles end.
    pub fn pulse(&mut self) {
        self.settled.clear();
    }

    pub fn held(&self, effect: &str) -> bool {
        self.holds.values().any(|effects| effects.contains(&effect))
    }

    pub fn allows(&self, effect: &str) -> bool {
        !self.settled.contains(effect) && !self.held(effect)
    }

    /// The eased weight, 1 while on, 0 once off.
    pub fn weight(&self, effect: &str) -> f32 {
        self.weights.get(effect).copied().unwrap_or(1.)
    }

    /// EffectControl.advance: ease each weight toward on (over `enter`) or
    /// off (over `leave`). `switch` is the user's switches and profile; the
    /// first frame starts at them. Returns whether a weight is still moving.
    pub fn advance(&mut self, now: Instant, enter: f32, leave: f32, switch: impl Fn(&str) -> bool) -> bool {
        let dt = self.last.replace(now).map_or(f32::INFINITY, |last| now.duration_since(last).as_secs_f32());
        self.step(dt, enter, leave, switch)
    }

    fn step(&mut self, dt: f32, enter: f32, leave: f32, switch: impl Fn(&str) -> bool) -> bool {
        let mut moving = false;
        for effect in EFFECTS {
            let current = self.weight(effect);
            let target = if self.allows(effect) && switch(effect) { 1. } else { 0. };
            if current == target {
                continue;
            }
            let duration = if target > current { enter } else { leave };
            let value = if dt.is_finite() {
                current + (target - current) * (1. - (-10. * dt / duration.max(0.001)).exp2())
            } else { target };
            let value = if (value - target).abs() < 0.00001 { target } else { value };
            self.weights.insert(effect, value);
            moving |= value != target;
        }
        moving
    }

    /// Godot's TerminalHost.refresh_app_context: apply the focused pane's
    /// holds, then run the rules for its context.
    pub fn update(&mut self, rules: &[Rule], context: AppContext, holds: &Value) -> Expire {
        let mut expire = Expire::default();
        self.update_pane_holds(resolve_holds(holds), &mut expire);
        if rules != self.rules.as_slice() {
            for (_, id) in std::mem::take(&mut self.active) {
                self.release(id);
            }
            self.rules = rules.to_vec();
        }
        let previous = self.context.replace(context.clone());
        self.sync_scopes(&context, &mut expire);
        if previous.as_ref() == Some(&context) {
            return expire;
        }
        if previous.as_ref().map_or("", |p| p.pane.as_str()) != context.pane {
            self.emit(RuleEvent::FocusChanged, &context, &mut expire);
        }
        self.emit(RuleEvent::AppChanged, &context, &mut expire);
        expire
    }

    fn update_pane_holds(&mut self, selected: Vec<Name>, expire: &mut Expire) {
        if selected == self.pane_selected && (self.pane_hold.is_some() || selected.is_empty()) {
            return;
        }
        if let Some(id) = self.pane_hold.take() {
            self.release(id);
        }
        if !selected.is_empty() {
            self.pane_hold = Some(self.hold(&selected, expire));
        }
        self.pane_selected = selected;
    }

    fn emit(&mut self, event: RuleEvent, context: &AppContext, expire: &mut Expire) {
        for rule in self.rules.clone() {
            if rule.event != RuleEvent::Active && rule.action == RuleAction::SettleEffects && rule_matches(&rule, Some(event), context) {
                let selected = resolve(rule.include.as_deref(), rule.exclude.as_deref());
                self.settle(&selected, expire);
            }
        }
    }

    fn sync_scopes(&mut self, context: &AppContext, expire: &mut Expire) {
        let ended: Vec<usize> = self.active.keys().copied()
            .filter(|i| !rule_matches(&self.rules[*i], None, context)).collect();
        for i in ended {
            if let Some(id) = self.active.remove(&i) {
                self.release(id);
            }
        }
        for (i, rule) in self.rules.clone().iter().enumerate() {
            if rule.event == RuleEvent::Active && !self.active.contains_key(&i) && rule_matches(rule, None, context) {
                let selected = resolve(rule.include.as_deref(), rule.exclude.as_deref());
                let id = self.hold(&selected, expire);
                self.active.insert(i, id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule(event: RuleEvent, app: &str, action: RuleAction, exclude: &[&str]) -> Rule {
        Rule {
            event,
            app: Some(Names::One(app.into())),
            pane: None,
            action,
            include: None,
            exclude: Some(exclude.iter().map(|s| s.to_string()).collect()),
        }
    }

    fn context(pane: &str, app: &str) -> AppContext {
        AppContext::new(pane.into(), &json!({"id": app, "pid": 7, "started": "s"}))
    }

    #[test]
    fn resolve_expands_groups_and_exclude_wins() {
        let typing = resolve(Some(&["typing".into()]), Some(&["camera".into()]));
        assert_eq!(typing, ["sheet.curvature", "sheet.ripple", "sheet.splash", "lighting", "pane_zoom"]);
        assert_eq!(resolve(None, None).len(), EFFECTS.len());
        assert_eq!(resolve(Some(&["all".into()]), None), EFFECTS);
        assert!(resolve(Some(&[]), None).is_empty());
        let selected = resolve(Some(&["all".into(), "camera".into()]), Some(&["camera".into(), "sparks".into()]));
        assert_eq!(selected.len(), EFFECTS.len() - 6);
        assert!(!selected.iter().any(|name| name.starts_with("camera.") || *name == "sparks"));
    }

    #[test]
    fn pane_holds_are_off_minus_on() {
        let holds = json!([{"id": "a", "off": ["sheet"]}, {"id": "b", "off": ["sparks"], "on": ["sheet.gloss"]}]);
        assert_eq!(resolve_holds(&holds), ["sheet.curvature", "sheet.ripple", "sheet.splash", "sheet.shadow", "sparks"]);
        let mut gate = Gate::default();
        gate.update(&[], context("t1", ""), &holds);
        assert!(!gate.allows("sparks") && gate.allows("sheet.gloss"));
        // Focus moves to a pane without holds: they are released.
        gate.update(&[], context("t2", ""), &json!([]));
        assert!(gate.allows("sparks"));
    }

    #[test]
    fn pane_holds_reuse_the_same_selection_and_release_it_on_focus_change() {
        let mut gate = Gate::default();
        let selected = json!([{"id":"a", "off":["sparks", "pane_zoom"]}]);
        gate.update(&[], context("t1", ""), &selected);
        let id = gate.pane_hold.unwrap();
        assert!(!gate.allows("sparks") && !gate.allows("pane_zoom") && gate.allows("tab_switch"));
        gate.update(&[], context("t1", ""), &selected);
        assert_eq!(gate.pane_hold, Some(id));
        assert_eq!(gate.holds.len(), 1);
        gate.update(&[], context("t1", ""), &json!([{"off":["sparks"]}, {"off":["camera"]}]));
        assert!(!gate.holds.contains_key(&id));
        assert_eq!(gate.holds.len(), 1);
        assert!(gate.allows("pane_zoom") && !gate.allows("camera.tilt") && !gate.allows("sparks"));
        gate.update(&[], context("t2", ""), &json!([]));
        assert!(gate.pane_hold.is_none() && gate.pane_selected.is_empty() && gate.holds.is_empty());
        assert!(EFFECTS.iter().all(|name| gate.allows(name)));
        gate.update(&[], context("t2", ""), &json!([{"off":["unknown"]}, "junk", {"id":3}]));
        assert!(gate.pane_hold.is_none() && EFFECTS.iter().all(|name| gate.allows(name)));
        gate.update(&[], context("t2", ""), &json!([{"off":["all"]}, {"on":["cursor_trail", "camera.zoom"]}]));
        for name in EFFECTS {
            assert_eq!(gate.allows(name), matches!(name, "cursor_trail" | "camera.zoom"), "{name}");
        }
    }

    #[test]
    fn active_rules_hold_while_the_app_matches() {
        let rules = [rule(RuleEvent::Active, "nvim", RuleAction::DisableEffects, &["sparks"])];
        let mut gate = Gate::default();
        let expire = gate.update(&rules, context("t1", "nvim"), &json!([]));
        assert!(!gate.allows("camera.zoom") && gate.allows("sparks"));
        assert_eq!(expire, Expire { pane_zoom: true, typing: true });
        gate.update(&rules, context("t1", "zsh"), &json!([]));
        assert!(gate.allows("camera.zoom"));
        // Removing the rule releases its hold.
        gate.update(&rules, context("t1", "nvim"), &json!([]));
        gate.update(&[], context("t1", "nvim"), &json!([]));
        assert!(gate.allows("camera.zoom"));
    }

    #[test]
    fn event_rules_settle_until_the_next_key() {
        let rules = [Rule { include: Some(vec!["typing".into()]), exclude: None,
            ..rule(RuleEvent::AppChanged, "vim", RuleAction::SettleEffects, &[]) }];
        let mut gate = Gate::default();
        gate.update(&rules, context("t1", "zsh"), &json!([]));
        assert!(gate.allows("camera.zoom"));
        gate.update(&rules, context("t1", "vim"), &json!([]));
        assert!(!gate.allows("camera.zoom") && gate.allows("sparks"));
        // A repeated poll of the same context never settles again.
        gate.pulse();
        gate.update(&rules, context("t1", "vim"), &json!([]));
        assert!(gate.allows("camera.zoom"));
    }

    #[test]
    fn focus_rules_match_the_pane() {
        let rules = [Rule { pane: Some(Names::Many(vec!["t2".into()])), app: None,
            ..rule(RuleEvent::FocusChanged, "", RuleAction::SettleEffects, &[]) }];
        let mut gate = Gate::default();
        gate.update(&rules, context("t1", "zsh"), &json!([]));
        assert!(gate.allows("sparks"));
        gate.update(&rules, context("t2", "zsh"), &json!([]));
        assert!(!gate.allows("sparks"));
    }

    #[test]
    fn weights_ease_toward_the_gate() {
        let mut gate = Gate::default();
        let id = gate.hold(&["sheet.ripple"], &mut Expire::default());
        assert_eq!(gate.weight("sheet.ripple"), 1.);
        assert!(gate.step(0.1, 0.8, 1., |_| true));
        let half = gate.weight("sheet.ripple");
        assert!((half - 0.5).abs() < 1e-4, "{half}");
        gate.release(id);
        gate.step(0.1, 0.8, 1., |_| true);
        assert!(gate.weight("sheet.ripple") > half);
        // A user switch is a target too.
        gate.step(10., 0.8, 1., |name| name != "lighting");
        assert_eq!(gate.weight("lighting"), 0.);
        assert_eq!(gate.weight("sheet.ripple"), 1.);
    }

    /// Mirrors `frontends/godot/project/tests/foreground_effects.gd`: one-shot
    /// settle preserves weights and reactivates on keystroke without re-firing
    /// on repeated polls; `active` exclude + overlapping all-effects hold +
    /// one-shot exclude keep exact reference-counted hold semantics.
    #[test]
    fn foreground_settle_exclude_and_overlapping_holds_preserve_weights() {
        let mut gate = Gate::default();
        let settle_typing = [Rule {
            include: Some(vec!["typing".into()]),
            exclude: None,
            ..rule(RuleEvent::AppChanged, "nvim", RuleAction::SettleEffects, &[])
        }];
        gate.update(&settle_typing, context("t1", "zsh"), &json!([]));
        let prior_zoom = gate.weight("camera.zoom");
        let prior_tab = gate.weight("tab_switch");
        let expire = gate.update(&settle_typing, context("t1", "nvim"), &json!([]));
        assert!(expire.typing && expire.pane_zoom);
        assert!(!gate.allows("camera.zoom") && gate.allows("sparks"));
        assert_eq!(gate.weight("camera.zoom"), prior_zoom, "settle preserves displayed weight");
        assert_eq!(gate.weight("tab_switch"), prior_tab);
        gate.pulse();
        assert!(gate.allows("camera.zoom"), "keystroke reactivates settled effects");
        // Repeated foreground polls with unchanged context never re-settle typing.
        assert_eq!(gate.update(&settle_typing, context("t1", "nvim"), &json!([])), Expire::default());
        assert!(gate.allows("camera.zoom"));

        // `while_active` with `exclude = ["sparks"]` holds everything else without jumping weights.
        let scoped = [rule(RuleEvent::Active, "nvim", RuleAction::DisableEffects, &["sparks"])];
        let expire = gate.update(&scoped, context("t1", "nvim"), &json!([]));
        assert!(expire.typing && expire.pane_zoom);
        assert!(gate.allows("sparks") && !gate.allows("sheet.splash") && !gate.allows("camera.zoom"));
        assert_eq!(gate.weight("tab_switch"), prior_tab);

        // An overlapping all-effects hold also blocks excluded sparks and survives removing the app rule.
        let off = gate.hold(&resolve(None, None), &mut Expire::default());
        assert!(!gate.allows("sparks"));
        gate.update(&[], context("t1", "nvim"), &json!([]));
        assert!(!gate.allows("sparks") && !gate.allows("camera.zoom"));
        gate.release(off);
        assert!(gate.allows("sparks") && gate.allows("camera.zoom"));

        // One-shot settle uses identical exclusion semantics and clears on the next keystroke.
        gate.settle(&resolve(None, Some(&["sparks".into()])), &mut Expire::default());
        assert!(gate.allows("sparks") && !gate.allows("camera.zoom"));
        gate.pulse();
        assert!(gate.allows("camera.zoom"));
    }

    #[test]
    fn app_changed_tracks_started_identity_ignores_status_and_observes_shell_reentry() {
        let mut gate = Gate::default();
        let any_app = [Rule {
            event: RuleEvent::AppChanged,
            app: None,
            pane: None,
            action: RuleAction::SettleEffects,
            include: Some(vec!["typing".into()]),
            exclude: None,
        }];
        let ctx = |pane: &str, id: &str, pid: i64, started: &str, status: Option<&str>| {
            let mut app = json!({"id": id, "pid": pid, "started": started});
            if let Some(status) = status {
                app["status"] = json!(status);
            }
            AppContext::new(pane.into(), &app)
        };

        for app in ["nvim", "claude", "codex", "pi", "opencode"] {
            let expire = gate.update(&any_app, ctx("t1", app, 20, "now", None), &json!([]));
            assert_eq!(expire, Expire { pane_zoom: true, typing: true }, "{app} entry settles once");
            assert!(!gate.allows("camera.zoom"));
            gate.pulse();
            assert!(gate.allows("camera.zoom"));
            for status in ["busy", "idle", "waiting", "offline"] {
                assert_eq!(
                    gate.update(&any_app, ctx("t1", app, 20, "now", Some(status)), &json!([])),
                    Expire::default(),
                    "{app} status={status} must not settle again",
                );
                assert!(gate.allows("camera.zoom"));
            }
            gate.update(&any_app, ctx("t2", "bash", 2, "", None), &json!([]));
            gate.pulse();
        }

        // Entering nvim with started="now", then a fresh process with the same PID and started="later".
        assert_eq!(
            gate.update(&any_app, ctx("t1", "nvim", 20, "now", None), &json!([])),
            Expire { pane_zoom: true, typing: true },
        );
        gate.pulse();
        assert_eq!(
            gate.update(&any_app, ctx("t1", "nvim", 20, "later", None), &json!([])),
            Expire { pane_zoom: true, typing: true },
            "same PID with a new started stamp is a fresh app entry",
        );

        // An unconditional app_changed rule observes both the intervening shell and re-entering nvim.
        gate.pulse();
        assert_eq!(
            gate.update(&any_app, ctx("t1", "zsh", 10, "", None), &json!([])),
            Expire { pane_zoom: true, typing: true },
        );
        gate.pulse();
        assert_eq!(
            gate.update(&any_app, ctx("t1", "nvim", 20, "later", None), &json!([])),
            Expire { pane_zoom: true, typing: true },
        );
    }

    #[test]
    fn default_config_has_no_implicit_app_entry_rules() {
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};

        let resolved = resolve_documents(vec![], Platform::Linux).unwrap();
        assert!(resolved.rules.is_none());
        let rules = resolved.rules.unwrap_or_default();
        let mut gate = Gate::default();
        for app in ["nvim", "claude", "codex", "pi", "opencode", "zsh"] {
            for status in ["busy", "idle", "waiting"] {
                let context = AppContext::new("t1".into(), &json!({"id": app, "pid": 20, "status": status}));
                assert_eq!(gate.update(&rules, context, &json!([])), Expire::default(), "{app}/{status}");
                assert!(EFFECTS.iter().all(|name| gate.allows(name)), "{app}/{status}");
            }
        }
    }

    #[test]
    fn combined_app_pane_conditions_and_partial_expire_stay_independent() {
        let mut gate = Gate::default();
        let rules = [Rule {
            event: RuleEvent::AppChanged,
            app: Some(Names::Many(vec!["nvim".into()])),
            pane: Some(Names::One("t2".into())),
            action: RuleAction::SettleEffects,
            include: Some(vec!["camera".into(), "sheet".into(), "lighting".into()]),
            exclude: None,
        }];

        // Both app and pane must match.
        assert_eq!(gate.update(&rules, context("t1", "nvim"), &json!([])), Expire::default());
        assert!(EFFECTS.iter().all(|name| gate.allows(name)));
        assert_eq!(gate.update(&rules, context("t2", "zsh"), &json!([])), Expire::default());
        assert!(EFFECTS.iter().all(|name| gate.allows(name)));

        let expire = gate.update(&rules, context("t2", "nvim"), &json!([]));
        assert_eq!(expire, Expire { pane_zoom: false, typing: true });
        assert!(!gate.allows("camera.zoom") && !gate.allows("sheet.ripple") && !gate.allows("lighting"));
        assert!(gate.allows("pane_zoom") && gate.allows("sparks"));

        // Clearing rules disables automatic actions on subsequent matching entries.
        gate.pulse();
        gate.update(&[], context("t1", "zsh"), &json!([]));
        assert_eq!(gate.update(&[], context("t2", "nvim"), &json!([])), Expire::default());
        assert!(EFFECTS.iter().all(|name| gate.allows(name)));

        // Individual settle targets keep pane_zoom and world typing triggers independent.
        let mut workspace_only = Expire::default();
        gate.settle(&resolve(Some(&["pane_zoom".into()]), None), &mut workspace_only);
        assert_eq!(workspace_only, Expire { pane_zoom: true, typing: false });
        assert!(!gate.allows("pane_zoom") && gate.allows("camera.zoom") && gate.allows("sheet.ripple"));

        gate.pulse();
        let mut world_only = Expire::default();
        gate.settle(&resolve(Some(&["camera".into(), "sheet".into(), "lighting".into()]), None), &mut world_only);
        assert_eq!(world_only, Expire { pane_zoom: false, typing: true });
        assert!(gate.allows("pane_zoom") && !gate.allows("camera.zoom") && !gate.allows("sheet.ripple") && !gate.allows("lighting"));
    }
}
