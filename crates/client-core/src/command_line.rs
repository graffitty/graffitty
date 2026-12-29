//! Completion semantics shared with the reference prefix command line.
//! Selection follows stable identity, never a tab's changing ordinal.
use graffitty_fuzzy_rank::Tier;
use graffitty_fuzzy_rank::rank;
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Serialize)]
pub struct Candidate {
    pub identity: String,
    pub label: String,
    pub title: String,
    pub action: Value,
    pub hidden: bool,
    pub alias: bool,
    /// Shortcut hint shown beside the title (CommandLineModel._shortcut_text).
    pub detail: String,
    /// Checked menu state, shown as "✓ " before the title.
    pub checked: bool,
    /// A session row's parts, for `$server/session` queries.
    pub session: Option<SessionName>,
}

/// CommandLineModel._sessions: what a `$server/session` query matches.
#[derive(Clone, Debug, Default, Serialize)]
pub struct SessionName {
    /// The server's name; empty when it has none.
    pub server: String,
    /// SessionLabel.display: "name  id", or the id alone.
    pub display: String,
    /// The session id ("$3").
    pub id: String,
    /// SessionLabel.name_of: the manual or automatic name.
    pub name: String,
}

/// One window's tabs for CommandLineModel._targets.
pub struct TargetTab {
    /// A populated tab's ID, or the family anchor of an empty slot.
    pub id: u64,
    pub empty_slot: Option<usize>,
    pub title: String,
    /// Layout.numbered_keys order: (key, title, shown).
    pub panes: Vec<(String, String, bool)>,
}

/// A tab row (`pane` None) or a pane row, in window `window`.
#[derive(Clone, Debug, PartialEq)]
pub struct TargetRow {
    pub window: usize,
    pub empty_slot: Option<usize>,
    pub tab: u64,
    pub pane: Option<String>,
    pub label: String,
    pub detail: String,
    pub title: String,
    pub hidden: bool,
}

/// CommandLineModel._targets: plain numbers list this window by position
/// (`1`, `1.2`); `t`/`c` list matching panes by key and `@` lists tab ids,
/// in every window. Other windows' rows say "other window".
pub fn targets(windows: &[Vec<TargetTab>], this: usize, query: &str) -> Vec<TargetRow> {
    let sigil = query.get(..1).filter(|s| matches!(*s, "t" | "c" | "@")).unwrap_or("");
    let mut rows = Vec::new();
    for (window, tabs) in windows.iter().enumerate() {
        if sigil.is_empty() && window != this {
            continue;
        }
        let elsewhere = || "other window".to_owned();
        for (index, tab) in tabs.iter().enumerate() {
            let position = index + 1;
            // Empty slots count for positions but have no explicit @ address.
            if let Some(slot) = tab.empty_slot {
                if sigil.is_empty() {
                    rows.push(TargetRow {
                        window, tab: tab.id, empty_slot: Some(slot), pane: None, title: tab.title.clone(),
                        hidden: false, label: position.to_string(), detail: String::new(),
                    });
                }
                continue;
            }
            let tab_id = format!("@{}", tab.id);
            if sigil != "t" && sigil != "c" {
                rows.push(TargetRow {
                    window, tab: tab.id, empty_slot: None, pane: None, title: tab.title.clone(), hidden: false,
                    label: if sigil == "@" { tab_id.clone() } else { position.to_string() },
                    detail: if sigil != "@" { tab_id.clone() } else if window == this { position.to_string() } else { elsewhere() },
                });
            }
            for (i, (key, title, shown)) in tab.panes.iter().enumerate() {
                let number = format!("{position}.{}", i + 1);
                let (label, detail) = match sigil {
                    "@" => (format!("{tab_id}.{}", i + 1), key.clone()),
                    "t" | "c" if !key.starts_with(sigil) => continue,
                    "t" | "c" => (key.clone(), if window == this { number } else { elsewhere() }),
                    _ => (number, key.clone()),
                };
                rows.push(TargetRow {
                    window, tab: tab.id, empty_slot: None, pane: Some(key.clone()), label, detail,
                    title: title.clone(), hidden: !shown,
                });
            }
        }
    }
    rows
}

/// CommandLineModel._rank_qualified_sessions: `server/session`, each side
/// ranked on its own; a row takes the worse of the two tiers, an exact id or
/// name counts as exact, and ties keep list order.
fn rank_qualified(raw: &str, candidates: &[Candidate]) -> Vec<Row> {
    let (server_query, session_query) = raw.split_once('/').unwrap_or((raw, ""));
    let mut matched = Vec::new();
    for (order, candidate) in candidates.iter().enumerate() {
        let Some(session) = &candidate.session else { continue };
        if session.server.is_empty() {
            continue;
        }
        let (mut server_tier, mut indices) = (Tier::Prefix, Vec::new());
        if !server_query.is_empty() {
            let Some(found) = rank(server_query, &[session.server.as_str()], false).into_iter().next() else { continue };
            server_tier = found.tier;
            indices = found.indices;
        }
        let mut session_tier = Tier::Prefix;
        if !session_query.is_empty() {
            let Some(found) = rank(session_query, &[session.display.as_str()], false).into_iter().next() else { continue };
            session_tier = found.tier;
            let offset = session.server.chars().count() + 1;
            indices.extend(found.indices.into_iter().map(|i| i + offset));
            let id_target = format!("${}", session_query.trim_start_matches('$'));
            if session.id.eq_ignore_ascii_case(&id_target)
                || (!session.name.is_empty() && session.name.to_lowercase() == session_query.to_lowercase())
            {
                session_tier = Tier::Exact;
            }
        }
        matched.push((server_tier.max(session_tier), order, Row { candidate: candidate.clone(), tier: 0, indices }));
    }
    matched.sort_by_key(|(tier, order, _)| (*tier, *order));
    matched.into_iter().map(|(tier, _, mut row)| { row.tier = tier as usize; row }).collect()
}

#[derive(Clone, Debug, Serialize)]
pub struct Row {
    pub candidate: Candidate,
    pub tier: usize,
    pub indices: Vec<usize>,
}

#[derive(Clone, Default, Debug, Serialize)]
pub struct Model {
    pub open: bool,
    pub text: String,
    pub query: String,
    pub rows: Vec<Row>,
    pub selected: Option<usize>,
    pub status: String,
    /// The line's selection, in bytes: from `anchor` to `caret`. Showing new
    /// text puts both at its end (CommandLine._show_text).
    #[serde(skip)]
    pub anchor: usize,
    #[serde(skip)]
    pub caret: usize,
    #[serde(skip)]
    chosen: Option<(String, usize)>,
    #[serde(skip)]
    chosen_lost: bool,
    #[serde(skip)]
    cycling: bool,
}

pub fn number_mode(query: &str) -> bool {
    matches!(query, "t" | "c") || graffitty_protocol::pane_id::parse(query).is_some() || query.starts_with('@') || query.as_bytes().first().is_some_and(u8::is_ascii_digit)
}

/// `command_needle`: command names are typed with or without word
/// separators, so `Multi-Monitor` and `new pane right` find their commands.
pub fn command_needle(query: &str) -> String {
    query.replace([' ', '_', '-'], "")
}

impl Model {
    pub fn set_text(&mut self, text: String) {
        (self.anchor, self.caret) = (text.len(), text.len());
        self.text = text.clone();
        self.query = text;
        self.selected = None;
        self.chosen = None;
        self.chosen_lost = false;
        self.cycling = false;
    }

    pub fn refresh(&mut self, candidates: Vec<Candidate>) {
        let candidates: Vec<_> = candidates.into_iter()
            .filter(|candidate| !self.query.is_empty() || !candidate.alias).collect();
        let labels: Vec<_> = candidates.iter().map(|c| c.label.as_str()).collect();
        let sessions = self.query.strip_prefix('$');
        let targets = number_mode(&self.query);
        let needle = match sessions {
            Some(rest) => rest.to_owned(),
            None if targets => self.query.clone(),
            None => command_needle(&self.query),
        };
        let previous = self.selected.unwrap_or(0);
        self.rows = if let Some(rest) = sessions.filter(|rest| rest.contains('/')) {
            rank_qualified(rest, &candidates)
        } else {
            rank(&needle, &labels, !targets && sessions.is_none()).into_iter().map(|found| Row {
                candidate: candidates[found.index].clone(), tier: found.tier as usize, indices: found.indices,
            }).collect()
        };
        self.selected = None;
        if let Some((identity, tier)) = self.chosen.as_ref() {
            self.selected = self.rows.iter().position(|row| &row.candidate.identity == identity);
            if self.selected.is_none() {
                if let Some(candidate) = candidates.iter().find(|candidate| &candidate.identity == identity) {
                    let position = previous.min(self.rows.len());
                    self.rows.insert(position, Row {candidate: candidate.clone(), tier: *tier, indices: vec![]});
                    self.selected = Some(position);
                }
            }
            if self.selected.is_none() {
                self.chosen = None;
                self.chosen_lost = true;
            } else if self.cycling {
                self.show_text(self.rows[self.selected.unwrap()].candidate.label.clone());
            }
        }
        self.update_status();
    }

    pub fn select(&mut self, index: usize) {
        if let Some(row) = self.rows.get(index) {
            self.selected = Some(index);
            self.chosen = Some((row.candidate.identity.clone(), row.tier));
            self.chosen_lost = false;
            self.update_status();
        }
    }

    pub fn move_selection(&mut self, step: i32, cycle: bool) {
        if self.rows.is_empty() {return;}
        let length = self.rows.len() as i64;
        let index = self.selected.map_or(if step >= 0 {0} else {length - 1},
            |index| (index as i64 + step as i64).rem_euclid(length));
        self.select(index as usize);
        if cycle {
            self.cycling = true;
            self.show_text(self.rows[index as usize].candidate.label.clone());
        }
    }

    /// A Tab preview replaces the shown line, not the query.
    fn show_text(&mut self, text: String) {
        if text != self.text {
            (self.anchor, self.caret) = (text.len(), text.len());
            self.text = text;
        }
    }

    pub fn accepted(&self) -> Option<&Candidate> {
        if self.chosen_lost {return None;}
        if let Some(index) = self.selected {return self.rows.get(index).map(|row| &row.candidate);}
        self.rows.first().filter(|_| !self.query.is_empty())
            .map(|row| &row.candidate)
    }

    fn update_status(&mut self) {
        self.status = if self.chosen_lost {"The chosen row closed: choose again"}
            else if self.query.is_empty() {""}
            else if self.rows.is_empty() {"No matches"}
            else {""}.into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn candidate(id: &str, label: &str) -> Candidate {
        Candidate {identity:id.into(),label:label.into(),title:label.into(),action:json!({"id":id}),hidden:false,alias:false,detail:String::new(),checked:false,session:None}
    }
    #[test]
    fn enter_accepts_the_top_fuzzy_command_and_cycle_keeps_the_query() {
        let mut model=Model::default();
        model.set_text("npr".into());
        model.refresh(vec![candidate("split", "NewPaneRight"),candidate("tab", "NewTerminal")]);
        assert_eq!(model.accepted().unwrap().identity, "split");
        assert!(model.status.is_empty());
        model.move_selection(1,true);
        assert_eq!(model.text,"NewPaneRight");
        assert_eq!(model.query,"npr");
        assert_eq!(model.accepted().unwrap().identity,"split");
        model.set_text("new-pane-r".into());
        model.refresh(vec![candidate("split", "NewPaneRight")]);
        assert_eq!(model.accepted().unwrap().identity,"split");
    }
    #[test]
    fn separators_in_a_command_query_are_ignored() {
        let mut model=Model::default();
        for typed in ["Multi-Monitor", "multi monitor", "multi_monitor"] {
            model.set_text(typed.into());
            model.refresh(vec![candidate("monitor", "MultiMonitor"),candidate("resources", "ResourceMonitor")]);
            assert_eq!(model.accepted().unwrap().identity,"monitor","{typed}");
        }
    }
    #[test]
    fn renumbering_keeps_identity_and_a_closed_selection_never_falls_through() {
        let mut model=Model::default();
        model.set_text("2".into());
        model.refresh(vec![candidate("tab:8","2"),candidate("tab:9","3")]);
        model.move_selection(1,true);
        model.refresh(vec![candidate("tab:9","2"),candidate("tab:8","3")]);
        assert_eq!(model.text,"3");
        assert_eq!(model.accepted().unwrap().identity,"tab:8");
        model.refresh(vec![candidate("tab:9","2")]);
        assert!(model.accepted().is_none());
        assert!(model.status.contains("closed"));
        model.move_selection(1,false);
        assert_eq!(model.accepted().unwrap().identity,"tab:9");
    }
    #[test]
    fn empty_query_does_not_execute_and_hides_aliases() {
        let mut model=Model::default();
        let mut alias=candidate("split","split-right");alias.alias=true;
        model.refresh(vec![candidate("split","new-pane-right"),alias]);
        assert_eq!(model.rows.len(),1);
        assert!(model.accepted().is_none());
        assert!(number_mode("t18"));assert!(number_mode("@7.2"));assert!(number_mode("2.1"));
        assert!(!number_mode("$work"));
    }
    #[test]
    fn session_queries_drop_the_sigil_and_split_on_a_slash() {
        let session = |server: &str, id: &str, name: &str| {
            let mut c = candidate(id, &format!("{name}  {id}"));
            c.session = Some(SessionName { server: server.into(), display: format!("{name}  {id}"), id: id.into(), name: name.into() });
            c
        };
        let rows = vec![session("mac", "$1", "work"), session("linux", "$2", "work")];
        let mut model = Model::default();
        model.set_text("$work".into());
        model.refresh(rows.clone());
        assert_eq!(model.rows.len(), 2);
        assert_eq!(model.accepted().unwrap().identity, "$1");
        model.set_text("$lin/work".into());
        model.refresh(rows.clone());
        assert_eq!(model.rows.len(), 1);
        assert_eq!(model.rows[0].candidate.identity, "$2");
        // The worse side wins: a prefix server and an exact name rank as a prefix.
        assert_eq!(model.rows[0].tier, Tier::Prefix as usize);
    }
    #[test]
    fn empty_subtabs_count_for_numbers_but_do_not_alias_the_anchor() {
        let tabs = vec![vec![
            TargetTab { id: 8, empty_slot: Some(1), title: "-".into(), panes: vec![] },
            TargetTab { id: 9, empty_slot: None, title: "live".into(), panes: vec![("t1".into(), String::new(), true)] },
        ]];
        let rows = targets(&tabs, 0, "1");
        assert_eq!((rows[0].tab, rows[0].empty_slot), (8, Some(1)));
        assert!(rows[0].detail.is_empty());
        assert_eq!(rows[2].label, "2.1");
        assert_eq!(targets(&tabs, 0, "t")[0].detail, "2.1");
        assert_eq!(targets(&tabs, 0, "@").into_iter().map(|row| row.label).collect::<Vec<_>>(), ["@9", "@9.1"]);
    }

    #[test]
    fn targets_follow_reference_numbering_and_sigils() {
        let tab = |id, panes: &[&str]| TargetTab { id, empty_slot: None, title: format!("tab {id}"),
            panes: panes.iter().map(|k| (k.to_string(), String::new(), *k != "c1")).collect() };
        let windows = vec![vec![tab(8, &["t1", "c1"]), tab(9, &["t2"])], vec![tab(4, &["t3"])]];
        let plain = targets(&windows, 0, "2");
        let labels: Vec<_> = plain.iter().map(|r| (r.label.as_str(), r.detail.as_str())).collect();
        assert_eq!(labels, [("1", "@8"), ("1.1", "t1"), ("1.2", "c1"), ("2", "@9"), ("2.1", "t2")]);
        assert!(plain[2].hidden);
        let keys: Vec<_> = targets(&windows, 0, "t").into_iter().map(|r| (r.label, r.detail)).collect();
        assert_eq!(keys, [("t1".into(), "1.1".into()), ("t2".into(), "2.1".into()), ("t3".into(), "other window".into())]);
        let ids: Vec<_> = targets(&windows, 0, "@").into_iter().map(|r| r.label).collect();
        assert_eq!(ids, ["@8", "@8.1", "@8.2", "@9", "@9.1", "@4", "@4.1"]);
    }
    #[test]
    fn number_mode_ranks_exact_prefix_preserves_titles_and_reports_no_matches() {
        let mut tabs = vec![
            TargetTab {
                empty_slot: None,
                id: 9,
                title: "tab 9".into(),
                panes: vec![
                    ("t9".into(), "nvim".into(), true),
                    ("t12".into(), "Chromium · localhost:3000".into(), false),
                ],
            },
            TargetTab {
                empty_slot: None,
                id: 31,
                title: "tab 31".into(),
                panes: vec![("t31".into(), "t31".into(), true)],
            },
        ];
        for id in 40..48 {
            let key = format!("t{id}");
            tabs.push(TargetTab { id, empty_slot: None, title: format!("tab {id}"), panes: vec![(key.clone(), key, true)] });
        }
        let windows = vec![tabs];
        let to_candidates = |query: &str| -> Vec<Candidate> {
            targets(&windows, 0, query).into_iter().map(|row| Candidate {
                identity: row.pane.as_ref().map_or_else(|| format!("tab:{}", row.tab), |k| format!("pane:{k}")),
                label: row.label,
                title: row.title,
                action: json!({"tab": row.tab, "pane": row.pane}),
                hidden: row.hidden,
                alias: false,
                detail: row.detail,
                checked: false,
                session: None,
            }).collect()
        };

        let mut model = Model::default();
        model.set_text("1".into());
        model.refresh(to_candidates("1"));
        assert_eq!(model.rows[0].candidate.label, "1");
        assert_eq!(model.rows[0].tier, Tier::Exact as usize);
        assert_eq!(model.rows[0].candidate.detail, "@9");

        let mut prefixed: Vec<_> = model.rows[1..5].iter().map(|r| r.candidate.label.as_str()).collect();
        prefixed.sort_unstable();
        assert_eq!(prefixed, ["1.1", "1.2", "10", "10.1"]);
        assert!(model.rows[1..5].iter().all(|r| r.tier == Tier::Prefix as usize));

        let pane = &model.rows.iter().find(|r| r.candidate.label == "1.2").unwrap().candidate;
        assert_eq!(pane.identity, "pane:t12");
        assert_eq!(pane.detail, "t12");
        assert!(pane.hidden);
        assert_eq!(pane.title, "Chromium · localhost:3000");

        model.set_text("99".into());
        model.refresh(to_candidates("99"));
        assert!(model.rows.is_empty());
        assert_eq!(model.status, "No matches");
        assert!(model.accepted().is_none());

        model.set_text("12".into());
        model.refresh(to_candidates("12"));
        assert!(!model.rows.iter().any(|r| r.candidate.label == "13"));
    }
    #[test]
    fn selection_cycles_both_ways_arrows_keep_text_and_unmatched_renumbered_row_stays_selected() {
        let mut model = Model::default();
        let rows = || vec![candidate("a", "SplitA"), candidate("b", "SplitB"), candidate("c", "SplitC")];
        model.set_text("split".into());
        model.refresh(rows());
        model.move_selection(1, true);
        model.move_selection(1, true);
        assert_eq!((model.selected, model.text.as_str()), (Some(1), "SplitB"));
        model.move_selection(1, true);
        model.move_selection(1, true);
        assert_eq!((model.selected, model.text.as_str()), (Some(0), "SplitA"));
        model.move_selection(-1, true);
        assert_eq!((model.selected, model.text.as_str()), (Some(2), "SplitC"));
        model.move_selection(1, false);
        assert_eq!((model.selected, model.text.as_str()), (Some(0), "SplitC"));
        model.set_text("spl".into());
        assert_eq!(model.selected, None);

        // Renumbering keeps an explicitly chosen pane highlighted even when its new label no longer matches the query.
        model.set_text("1".into());
        model.refresh(vec![candidate("pane:t9", "1.1"), candidate("pane:t12", "1.2")]);
        model.select(1);
        assert_eq!(model.accepted().unwrap().label, "1.2");
        model.refresh(vec![candidate("pane:t9", "2.1"), candidate("pane:t12", "2.2")]);
        assert_eq!(model.accepted().unwrap().identity, "pane:t12");
        assert_eq!(model.accepted().unwrap().label, "2.2");
        assert_eq!(model.rows[model.selected.unwrap()].candidate.identity, "pane:t12");

        // Tab preview also tracks the renumbered label while keeping the original query.
        model.set_text("1".into());
        model.refresh(vec![candidate("pane:t9", "1.1"), candidate("pane:t12", "1.2")]);
        model.move_selection(1, true);
        model.move_selection(1, true);
        assert_eq!((model.text.as_str(), model.query.as_str()), ("1.2", "1"));
        model.refresh(vec![candidate("pane:t9", "2.1"), candidate("pane:t12", "2.2")]);
        assert_eq!((model.text.as_str(), model.query.as_str()), ("2.2", "1"));

        // Closing the chosen row reports the closure and typing restores the normal Enter rule.
        model.refresh(vec![candidate("pane:t9", "2.1")]);
        assert!(model.selected.is_none() && model.accepted().is_none());
        assert_eq!(model.status, "The chosen row closed: choose again");
        model.set_text("1".into());
        model.refresh(vec![candidate("tab:9", "1"), candidate("pane:t9", "1.1")]);
        assert_eq!(model.accepted().unwrap().label, "1");
        assert!(model.status.is_empty());
    }
    #[test]
    fn qualified_session_matches_numeric_and_dollar_id() {
        let mut remote = candidate("$4", "studio/Automation  $4");
        remote.session = Some(SessionName {
            server: "studio".into(),
            display: "Automation  $4".into(),
            id: "$4".into(),
            name: "Automation".into(),
        });
        let mut other = candidate("$1", "studio/build  $1");
        other.session = Some(SessionName {
            server: "studio".into(),
            display: "build  $1".into(),
            id: "$1".into(),
            name: "build".into(),
        });
        for query in ["$studio/Automation", "$studio/4", "$studio/$4"] {
            let mut model = Model::default();
            model.set_text(query.into());
            model.refresh(vec![other.clone(), remote.clone()]);
            assert_eq!(model.accepted().unwrap().identity, "$4", "{query}");
            assert_eq!(model.rows[0].tier, Tier::Exact as usize, "{query}");
        }
    }
}
