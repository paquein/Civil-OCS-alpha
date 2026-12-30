// SPDX-License-Identifier: GPL-3.0-or-later
//! A point group is chosen from a list, never typed from memory (U5; user,
//! 2026-11-30: "it makes me remember the groups name i want to select from
//! a dropdown or something i dont remember the names").
//!
//! Three shapes, shared by every dialog that asks for a point group:
//! - [`which_options`]: *which points* in one dropdown: `All points`, each
//!   group, and `Point numbers (typed below)` (Point Table, Stakeout Report,
//!   the catch basins of the profile checks);
//! - [`join_controls`]: the group new points join: `None`, each group, or
//!   `A new group (typed below)` with a field for its name (Import Points, the New
//!   Points dialogs, Description Keys);
//! - [`ticks`]: several groups, a tick each (a point group's rule).
//!
//! The built-in All Points group is left out of the lists: `All points`
//! (or no group at all) already says it.

use ocs_plugin_api::dialog::{DialogControl, DialogValue};
use std::collections::HashMap;

/// The project's point groups a dialog offers: every group but the
/// built-in All Points, in file order.
pub(super) fn names(store: &civil_engine::points::PointStore) -> Vec<String> {
    store.groups.iter().filter(|g| !g.is_all_points()).map(|g| g.name.clone()).collect()
}

/// [`names`] of the project (none when its points can't be read: the
/// command's own check says why).
pub(super) fn names_in(p: &crate::project::Project) -> Vec<String> {
    p.points().map(|s| names(&s)).unwrap_or_default()
}

/// Which points a dialog acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Which {
    All,
    /// One of the offered groups, by its stored name.
    Group(String),
    /// Point numbers, typed in the field below the list.
    Numbers,
}

pub(super) const ALL_POINTS: &str = "All points";
pub(super) const NUMBERS: &str = "Point numbers (typed below)";

/// The option of a group in a *which points* list.
pub(super) fn group_option(name: &str) -> String {
    format!("Group: {name}")
}

/// The *which points* list: all, each group, numbers. `all` is false for a
/// dialog that has no "all points" (its list then starts with the groups).
pub(super) fn which_options(groups: &[String], all: bool) -> Vec<String> {
    all.then(|| ALL_POINTS.to_string()).into_iter().chain(groups.iter().map(|g| group_option(g))).chain(std::iter::once(NUMBERS.to_string())).collect()
}

/// The option [`which_options`] shows for `which` (a group no longer in
/// the list: the first option).
pub(super) fn which_index(groups: &[String], all: bool, which: &Which) -> usize {
    let lead = usize::from(all);
    match which {
        Which::All => 0,
        Which::Group(name) => groups.iter().position(|g| g.eq_ignore_ascii_case(name)).map_or(0, |i| lead + i),
        Which::Numbers => lead + groups.len(),
    }
}

/// What option `index` of [`which_options`] means.
pub(super) fn which_at(groups: &[String], all: bool, index: usize) -> Option<Which> {
    let lead = usize::from(all);
    if all && index == 0 {
        return Some(Which::All);
    }
    match index.checked_sub(lead)? {
        i if i < groups.len() => Some(Which::Group(groups[i].clone())),
        i if i == groups.len() => Some(Which::Numbers),
        _ => None,
    }
}

/// The id of [`one_control`].
pub(super) const ONE: &str = "pgroup";

/// One group from a list, for a dialog whose other dropdown says "a point
/// group": `All points`, then each group. `value` is the group as the
/// dialog holds it (`*` or blank: all points).
pub(super) fn one_control(label: &str, groups: &[String], value: &str) -> DialogControl {
    let index = groups.iter().position(|g| g.eq_ignore_ascii_case(value.trim())).map_or(0, |i| i + 1);
    DialogControl::Choice { id: ONE.into(), label: label.into(), options: std::iter::once(ALL_POINTS.to_string()).chain(groups.iter().cloned()).collect(), default_index: index }
}

/// The group chosen in [`one_control`]: `*` for all points, else the
/// group's name. `None` when the dialog was answered without the list.
pub(super) fn one_read(groups: &[String], values: &HashMap<String, DialogValue>) -> Option<String> {
    match values.get(ONE) {
        Some(DialogValue::Choice { index, .. }) => Some(index.checked_sub(1).and_then(|i| groups.get(i)).cloned().unwrap_or_else(|| "*".to_string())),
        _ => None,
    }
}

/// The id of the name field of [`join_controls`].
pub(super) const NEW_NAME: &str = "newgroup";
pub(super) const NO_GROUP: &str = "None";
pub(super) const NEW_GROUP: &str = "A new group (typed below)";

/// The name a new group is suggested: `Group <n>`, the first no group of
/// the project has (user, 2026-12-02: a name field shows its default).
pub(super) fn new_name(groups: &[String]) -> String {
    (1..).map(|k| format!("Group {k}")).find(|n| !groups.iter().any(|g| g.eq_ignore_ascii_case(n))).expect("a free name")
}

/// The group new points join, as two controls: the list `id` (`None`, each
/// group, a new one) and the new group's name ([`NEW_NAME`]). `value` is
/// the group as the dialog holds it: blank for none, a group's name, or a
/// name the project does not have yet.
pub(super) fn join_controls(id: &str, label: &str, groups: &[String], value: &str) -> Vec<DialogControl> {
    let value = value.trim();
    // As held: the stored name, or its typed spelling (`_` for a space).
    let existing = groups.iter().position(|g| g.eq_ignore_ascii_case(value)).or_else(|| groups.iter().position(|g| g.eq_ignore_ascii_case(&value.replace('_', " "))));
    let index = match (value.is_empty(), existing) {
        (true, _) => 0,
        (false, Some(i)) => 1 + i,
        (false, None) => 1 + groups.len(),
    };
    let options = std::iter::once(NO_GROUP.to_string()).chain(groups.iter().cloned()).chain(std::iter::once(NEW_GROUP.to_string())).collect();
    vec![
        DialogControl::Choice { id: id.into(), label: label.into(), options, default_index: index },
        // The field shows the name a new group would get; it counts only
        // with the list on `A new group`, or once it is typed over.
        DialogControl::Text { id: NEW_NAME.into(), label: "New group".into(), default: if existing.is_none() && !value.is_empty() { value.to_string() } else { new_name(groups) } },
    ]
}

/// The list of [`join_controls`], under the id `group`.
pub(super) fn join_list(groups: &[String], value: &str) -> DialogControl {
    join_controls("group", "Point group", groups, value).remove(0)
}

/// The name field of [`join_controls`].
pub(super) fn join_name(groups: &[String], value: &str) -> DialogControl {
    join_controls("group", "Point group", groups, value).remove(1)
}

/// Read [`join_controls`] back into `value`. A name typed with the list
/// left on `None` is a new group (the typing says what is meant; the host
/// also moves the list to `A new group` as it is typed, see
/// [`follow_new_name`]); the suggested name left as it is with the list
/// on `None` is no group. `A new group` with no name is refused. A plain
/// text under `id` is taken as the name itself.
pub(super) fn join_read(id: &str, groups: &[String], values: &HashMap<String, DialogValue>, value: &mut String) -> Result<(), String> {
    let typed = match values.get(NEW_NAME) {
        Some(DialogValue::Text(t)) => t.split_whitespace().collect::<Vec<_>>().join(" "),
        _ => String::new(),
    };
    match values.get(id) {
        Some(DialogValue::Text(t)) => *value = t.trim().to_owned(),
        Some(DialogValue::Choice { index, .. }) => match index.checked_sub(1) {
            None if typed.is_empty() || typed == new_name(groups) => value.clear(),
            None => *value = typed,
            Some(i) if i < groups.len() => *value = groups[i].clone(),
            Some(_) if typed.is_empty() => {
                // Kept as chosen, so the dialog opens again on it.
                return Err("Give the new group's name, or choose a group from the list.".into());
            }
            Some(_) => *value = typed,
        },
        _ => {}
    }
    Ok(())
}

/// The shared answer to typing in a [`NEW_NAME`] field of the open dialog
/// `def`: its list moves to `A new group` (the last option of the choice
/// before the field), or back to `None` when the field is emptied while
/// the list is on `A new group`. `None` when the event is not that.
pub(super) fn follow_new_name(def: &ocs_plugin_api::dialog::DialogDef, event: &ocs_plugin_api::dialog::DialogEvent) -> Option<HashMap<String, DialogValue>> {
    if event.control_id != NEW_NAME || event.action != "change" {
        return None;
    }
    fn flat<'a>(c: &'a DialogControl, out: &mut Vec<&'a DialogControl>) {
        match c {
            DialogControl::Row { controls, .. } | DialogControl::Column { controls, .. } | DialogControl::Fields { controls, .. } => controls.iter().for_each(|c| flat(c, out)),
            c => out.push(c),
        }
    }
    let mut controls = Vec::new();
    def.rows.iter().flat_map(|r| &r.controls).for_each(|c| flat(c, &mut controls));
    let at = controls.iter().position(|c| matches!(c, DialogControl::Text { id, .. } if id == NEW_NAME))?;
    let DialogControl::Choice { id, options, .. } = controls.get(at.checked_sub(1)?)? else { return None };
    let last = options.len().checked_sub(1).filter(|i| options[*i] == NEW_GROUP)?;
    let typed = matches!(&event.value, Some(DialogValue::Text(t)) if !t.trim().is_empty());
    let now = match event.current_values.get(id) {
        Some(DialogValue::Choice { index, .. }) => *index,
        _ => 0,
    };
    let to = match (typed, now == last) {
        (true, false) => last,
        (false, true) => 0,
        _ => return None,
    };
    Some(HashMap::from([(id.clone(), DialogValue::Choice { index: to, text: options[to].clone() })]))
}

/// Several groups, a tick each, in a group box titled `title`. Tick ids are
/// `<prefix><n>`, `n` the group's place in `groups`. `chosen` is the comma
/// list the dialog holds; a name in it that is no group (typed on the
/// command line once) is kept by [`ticks_read`].
pub(super) fn ticks(prefix: &str, title: &str, groups: &[String], chosen: &str) -> DialogControl {
    let on: Vec<&str> = chosen.split(',').map(str::trim).filter(|w| !w.is_empty()).collect();
    let ticked: Vec<bool> = groups.iter().map(|g| on.iter().any(|w| w.eq_ignore_ascii_case(g) || w.replace('_', " ").eq_ignore_ascii_case(g))).collect();
    // Tick All, Untick All and the filter of a long list, as every tick
    // list has them (user, 2026-12-02); their ids start with the prefix.
    let mut controls = super::ticklist::head(prefix, &ticked);
    controls.extend(groups.iter().zip(&ticked).enumerate().map(|(i, (g, on))| DialogControl::Checkbox { id: format!("{prefix}{i}"), label: g.clone(), default: *on }));
    DialogControl::Fields { id: format!("{prefix}S"), title: Some(title.into()), controls, collapsed: false }
}

/// The answer to a button, the filter or a tick of the [`ticks`] list
/// `prefix` in the open dialog; `chosen` is kept as the dialog now shows
/// it. `None` for an event that is not this list's.
pub(super) fn ticks_action(prefix: &str, groups: &[String], chosen: &mut String, event: &ocs_plugin_api::dialog::DialogEvent) -> Option<ocs_plugin_api::dialog::DialogActionResponse> {
    let rows: Vec<(String, String)> = groups.iter().enumerate().map(|(i, g)| (format!("{prefix}{i}"), g.clone())).collect();
    let held: Vec<&str> = chosen.split(',').map(str::trim).filter(|w| !w.is_empty()).collect();
    let mut on: Vec<bool> = groups.iter().map(|g| held.iter().any(|w| w.eq_ignore_ascii_case(g) || w.replace('_', " ").eq_ignore_ascii_case(g))).collect();
    let answer = super::ticklist::action_in(prefix, event, &rows, &mut on)?;
    *chosen = groups.iter().zip(&on).filter(|(_, on)| **on).map(|(g, _)| g.as_str()).collect::<Vec<_>>().join(", ");
    Some(answer)
}

/// Read [`ticks`] back into the comma list `chosen`: the ticked groups, in
/// list order. With no tick among the values (a dialog answered without
/// them), `chosen` stays.
pub(super) fn ticks_read(prefix: &str, groups: &[String], values: &HashMap<String, DialogValue>, chosen: &mut String) {
    let tick = |i: usize| match values.get(&format!("{prefix}{i}")) {
        Some(DialogValue::Bool(b)) => Some(*b),
        _ => None,
    };
    if !(0..groups.len()).any(|i| tick(i).is_some()) {
        return;
    }
    let on: Vec<&str> = groups.iter().enumerate().filter(|(i, _)| tick(*i) == Some(true)).map(|(_, g)| g.as_str()).collect();
    *chosen = on.join(", ");
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocs_plugin_api::dialog::{DialogDef, DialogEvent};

    fn groups() -> Vec<String> {
        ["Topo", "Kerb left"].map(String::from).to_vec()
    }

    fn choice(index: usize) -> DialogValue {
        DialogValue::Choice { index, text: String::new() }
    }

    #[test]
    fn which_points_is_one_list() {
        let g = groups();
        assert_eq!(which_options(&g, true), ["All points", "Group: Topo", "Group: Kerb left", "Point numbers (typed below)"]);
        assert_eq!(which_options(&g, false), ["Group: Topo", "Group: Kerb left", "Point numbers (typed below)"]);
        assert_eq!(which_options(&[], true), ["All points", "Point numbers (typed below)"]);
        for all in [true, false] {
            for (i, _) in which_options(&g, all).iter().enumerate() {
                let w = which_at(&g, all, i).unwrap();
                assert_eq!(which_index(&g, all, &w), i, "{w:?}");
            }
            assert_eq!(which_at(&g, all, 9), None);
        }
        assert_eq!(which_at(&g, true, 2), Some(Which::Group("Kerb left".into())));
        assert_eq!(which_index(&g, true, &Which::Group("kerb LEFT".into())), 2);
        assert_eq!(which_index(&g, true, &Which::Group("Gone".into())), 0);
    }

    #[test]
    fn the_group_to_join_is_none_a_group_or_a_new_name() {
        let g = groups();
        let shown = |value: &str| match &join_controls("group", "Point group", &g, value)[..] {
            [DialogControl::Choice { options, default_index, .. }, DialogControl::Text { id, default, .. }] => {
                assert_eq!(options, &["None", "Topo", "Kerb left", "A new group (typed below)"]);
                assert_eq!(id, NEW_NAME);
                (*default_index, default.clone())
            }
            other => panic!("{other:?}"),
        };
        // The name field shows the name a new group would get.
        assert_eq!(shown(""), (0, "Group 1".into()));
        assert_eq!(shown("kerb left"), (2, "Group 1".into()));
        assert_eq!(shown("Trees"), (3, "Trees".into()));
        assert_eq!(new_name(&["group 1".to_string(), "Group 3".into()]), "Group 2");
        let read = |index: usize, typed: &str| {
            let mut v = "was".to_string();
            let values = HashMap::from([("group".to_string(), choice(index)), (NEW_NAME.to_string(), DialogValue::Text(typed.into()))]);
            join_read("group", &g, &values, &mut v).map(|_| v)
        };
        assert_eq!(read(0, "").unwrap(), "");
        assert_eq!(read(1, "ignored").unwrap(), "Topo");
        assert_eq!(read(3, " New  one ").unwrap(), "New one");
        assert_eq!(read(0, "Typed").unwrap(), "Typed", "a typed name with the list on None is the new group");
        assert_eq!(read(0, "Group 1").unwrap(), "", "the suggestion left as it is with the list on None is no group");
        assert_eq!(read(3, "Group 1").unwrap(), "Group 1", "with the list on A new group it is the group");
        assert!(read(3, "  ").unwrap_err().contains("Give the new group's name"));
        // A plain text under the list's id is the name itself.
        let mut v = String::new();
        join_read("group", &g, &HashMap::from([("group".to_string(), DialogValue::Text(" Topo ".into()))]), &mut v).unwrap();
        assert_eq!(v, "Topo");
    }

    /// Typing a new group's name moves the list to `A new group`; emptying
    /// it moves the list back to `None`; a chosen group is left alone when
    /// the field is emptied.
    #[test]
    fn typing_a_new_name_chooses_a_new_group() {
        let g = groups();
        let def = join_controls("group", "Point group", &g, "").into_iter().fold(<DialogDef>::new("x"), |d, c| d.with_control(c));
        let event = |typed: &str, index: usize| DialogEvent {
            control_id: NEW_NAME.into(),
            action: "change".into(),
            value: Some(DialogValue::Text(typed.into())),
            current_values: HashMap::from([("group".to_string(), choice(index))]),
        };
        assert_eq!(follow_new_name(&def, &event("T", 0)).unwrap()["group"], DialogValue::Choice { index: 3, text: NEW_GROUP.into() });
        assert_eq!(follow_new_name(&def, &event("T", 1)).unwrap()["group"], DialogValue::Choice { index: 3, text: NEW_GROUP.into() });
        assert_eq!(follow_new_name(&def, &event("Tr", 3)), None, "already there");
        assert_eq!(follow_new_name(&def, &event("", 3)).unwrap()["group"], DialogValue::Choice { index: 0, text: NO_GROUP.into() });
        assert_eq!(follow_new_name(&def, &event("", 1)), None);
        let mut other = event("T", 0);
        other.control_id = "desc".into();
        assert_eq!(follow_new_name(&def, &other), None);
    }

    #[test]
    fn one_group_from_a_list() {
        let g = groups();
        let shown = |value: &str| match one_control("Point group", &g, value) {
            DialogControl::Choice { id, options, default_index, .. } => {
                assert_eq!((id.as_str(), options), (ONE, vec!["All points".to_string(), "Topo".into(), "Kerb left".into()]));
                default_index
            }
            other => panic!("{other:?}"),
        };
        assert_eq!((shown(""), shown("*"), shown("kerb left"), shown("1-5")), (0, 0, 2, 0));
        let read = |index: usize| one_read(&g, &HashMap::from([(ONE.to_string(), choice(index))]));
        assert_eq!((read(0).as_deref(), read(2).as_deref()), (Some("*"), Some("Kerb left")));
        assert_eq!(one_read(&g, &HashMap::new()), None);
    }

    #[test]
    fn several_groups_are_ticks() {
        let g = groups();
        let DialogControl::Fields { controls, title, .. } = ticks("G", "Points of these groups", &g, "kerb_left, Gone") else { panic!() };
        assert_eq!(title.as_deref(), Some("Points of these groups"));
        // (Above the ticks: the row of Tick All and Untick All.)
        assert!(matches!(&controls[0], DialogControl::Row { controls, .. } if controls.iter().filter_map(|c| c.id()).eq(["GTICK_ALL", "GUNTICK_ALL"])));
        let on: Vec<(String, bool)> = controls.iter().filter_map(|c| match c { DialogControl::Checkbox { id, default, .. } => Some((id.clone(), *default)), _ => None }).collect();
        assert_eq!(on, [("G0".to_string(), false), ("G1".to_string(), true)]);
        let mut chosen = "Kerb left".to_string();
        ticks_read("G", &g, &HashMap::from([("G0".to_string(), DialogValue::Bool(true)), ("G1".to_string(), DialogValue::Bool(true))]), &mut chosen);
        assert_eq!(chosen, "Topo, Kerb left");
        ticks_read("G", &g, &HashMap::from([("G0".to_string(), DialogValue::Bool(false)), ("G1".to_string(), DialogValue::Bool(false))]), &mut chosen);
        assert_eq!(chosen, "");
        let mut typed = "Gone".to_string();
        ticks_read("G", &g, &HashMap::new(), &mut typed);
        assert_eq!(typed, "Gone", "no ticks among the values: the list stays");
    }
}
