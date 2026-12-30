// SPDX-License-Identifier: GPL-3.0-or-later
//! A text that sends the user to another command names its button, not
//! the command to type (hunt pattern 5, a name the user must remember).
//!
//! The rule is here, without the ribbon: the engine does not know where a
//! button is. The plugin gives the ribbon's own lookup and the editor
//! windows the table they keep (`civil_editor/src/ocs_path.rs`), so both
//! programs word the engine's notes and errors the same way.

/// `text` with each command name that stands for the tool replaced by
/// what `path_of` gives for it (the button's ribbon path). `Make one with
/// RD_SURFCREATE.` reads `Make one with Survey & Ground › Surfaces › New
/// Surface › Create Surface.`
///
/// A command name is replaced only where it stands for the tool: at the
/// end of the text or before `.`, `,`, `;`, `)`, ` or `, ` first`,
/// ` makes` or ` fetches`. One followed by its arguments (`RD_POINTLOCK
/// OFF POINTS=3`, a usage line) is something to type and stays, and so
/// does a command `path_of` has nothing for (no button).
///
/// A name in brackets is the same "name to remember" and gets its path
/// too (`No design speeds (RD_ALIGNSPEED)`; user, 2026-12-01). Only the
/// brackets after a typed key (`change AT= (RD_PVIINSERT)`, `RIM=
/// (RD_STRUCTADD, RD_STRUCTEDIT)`) say which typed line the key belongs
/// to, and stay ([`after_a_key`]).
pub fn name_the_buttons(text: &str, path_of: &dyn Fn(&str) -> Option<String>) -> String {
    name_buttons(text, path_of, false)
}

/// [`name_the_buttons`] for a result line (what a command says it did, a
/// note, a warning): the same "name to remember" rule, read wider, because
/// such a line is written in the program and never repeats what the user
/// typed. `path_of` is also asked for a command with its own words (`RD_RESTORE LAST`).
///
/// - A command with the words of one of its own buttons becomes that
///   button: `RD_RESTORE LAST takes it back` reads `Civil-OCS › Project ›
///   Take Back Last Save takes it back`.
/// - A command followed by prose (a lower-case word) or by `:` stands for
///   the tool: `RD_ALIGNDRAW draws them again` reads `Road Design › … ›
///   Draw Alignments draws them again`. `Run RD_X to …` reads `Press …`.
///
/// What stays is a line to type: a command followed by its arguments
/// (`RD_POINTLOCK OFF POINTS=3`), the brackets after a typed key, and a
/// command with no button. The plugin's `result_lines_name_buttons` (hunt
/// test) reads every result line in its sources against this.
pub fn say_the_buttons(text: &str, path_of: &dyn Fn(&str) -> Option<String>) -> String {
    name_buttons(text, path_of, true)
}

fn name_buttons(text: &str, path_of: &dyn Fn(&str) -> Option<String>, said: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("RD_") {
        let (before, from) = rest.split_at(at);
        out.push_str(before);
        let len = from.char_indices().find(|(i, c)| *i >= 3 && !c.is_ascii_uppercase()).map_or(from.len(), |(i, _)| i);
        let (name, mut after) = from.split_at(len);
        let keyed = after_a_key(&text[..text.len() - rest.len() + at]);
        let starts_a_word = before.chars().next_back().is_none_or(|c| c == ' ' || c == '(');
        let mut path = None;
        if said && len > 3 && starts_a_word && !keyed {
            // The button of the command with its own words (`RD_REBUILD
            // CORRIDORS`), the longest line first.
            let mut words: Vec<&str> = Vec::new();
            for w in after.split(' ').skip(1).take(2) {
                let run = w.find(|c: char| !(c.is_ascii_uppercase() || c == '+' || c == '-')).unwrap_or(w.len());
                // `CORRIDORS).` is the word and the end of the line; `Main` is a name.
                if run == 0 || w[run..].starts_with(|c: char| c.is_alphanumeric() || c == '_') {
                    break;
                }
                words.push(&w[..run]);
                if run < w.len() {
                    break;
                }
            }
            for n in (1..=words.len()).rev() {
                let line = format!("{name} {}", words[..n].join(" "));
                if let Some(p) = path_of(&line) {
                    path = Some(p);
                    after = &after[line.len() - name.len()..];
                    break;
                }
            }
        }
        let prose = said && (after.starts_with(':') || after.strip_prefix(' ').and_then(|a| a.chars().next()).is_some_and(|c| c.is_lowercase()));
        let stands_alone = !keyed && (prose || after.is_empty() || after.starts_with(['.', ',', ';', ')']) || [" or ", " first", " makes", " fetches"].iter().any(|w| after.starts_with(w)));
        // `run RD_SUPERVIEW again` is a button to press again, not a line to
        // type (hunt 2): `press Road Design › … › Superelevation View again`.
        let run_again = len > 3 && after.starts_with(" again") && before.ends_with("run ") && !keyed;
        let run = len > 3 && said && !keyed && (before.ends_with("Run ") || before.ends_with("run "));
        match path.or_else(|| Some(name).filter(|_| len > 3 && starts_a_word && (stands_alone || run_again)).and_then(path_of)) {
            Some(path) if run_again || run => {
                let capital = out.ends_with("Run ");
                out.truncate(out.len() - "run ".len());
                out.push_str(if capital { "Press " } else { "press " });
                out.push_str(&path);
            }
            Some(path) => out.push_str(&path),
            None => out.push_str(name),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// True when `before` (the text up to a command name) ends inside brackets
/// that follow a typed key: `change AT= (`, `or RIM= (RD_STRUCTADD, `,
/// `give OFFZ=<rim elevation> for them (`. The key is looked for in the
/// clause the brackets close: back to the last `,`, `;`, `:`, `.`, `)` or
/// ` or `, so `change EQ= or the equation (` is not after a key.
pub fn after_a_key(before: &str) -> bool {
    let Some(open) = before.rfind('(') else { return false };
    if before[open..].contains(')') {
        return false;
    }
    let lead = &before[..open];
    let from = [lead.rfind([',', ';', ':', ')']).map(|i| i + 1), lead.rfind(". ").map(|i| i + 2), lead.rfind(" or ").map(|i| i + 4)].into_iter().flatten().max().unwrap_or(0);
    lead[from..].contains('=')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(name: &str) -> Option<String> {
        match name {
            "RD_PARCEL" => Some("Site › Parcels › Parcel".to_owned()),
            "RD_PIPERUN" => Some("Site › Pipes › Run".to_owned()),
            _ => None,
        }
    }

    #[test]
    fn a_name_that_stands_for_the_tool_takes_its_path_and_a_typed_one_stays() {
        let named = |t: &str| name_the_buttons(t, &path);
        assert_eq!(named("The project has no parcels (RD_PARCEL)."), "The project has no parcels (Site › Parcels › Parcel).");
        assert_eq!(named("computed (RD_PIPERUN, RD_PARCEL)"), "computed (Site › Pipes › Run, Site › Parcels › Parcel)");
        assert_eq!(named("Make one with RD_PARCEL first."), "Make one with Site › Parcels › Parcel first.");
        // Something to type, a key's own command, a command with no button.
        assert_eq!(named("RD_PARCEL AREA=500"), "RD_PARCEL AREA=500");
        assert_eq!(named("change AREA= (RD_PARCEL)"), "change AREA= (RD_PARCEL)");
        assert_eq!(named("see (RD_NOBUTTON)."), "see (RD_NOBUTTON).");
        assert_eq!(named("RD_"), "RD_");
        assert_eq!(named("MYRD_PARCEL."), "MYRD_PARCEL.");
        assert!(after_a_key("give OFFZ=<rim> for them (") && !after_a_key("change EQ= or the equation ("));
    }
}
