// SPDX-License-Identifier: LGPL-2.1-or-later
//! Finding a stored thing by a name: [`find_named`] for a name typed on a
//! command line, [`find_stored`] for one the project wrote down itself.

/// The index of the one `name` means among `names`. Exact names come first,
/// then the typed `_`s read as spaces, then the same two ignoring case, and
/// last both sides with `_` read as spaces and case ignored, so a name with
/// a real underscore (`Main Road_offset_5`) is found from
/// `Main_Road_offset_5` too.
///
/// The literal spelling counts before the spaced one, so with both
/// `Old Ground` and `Old_Ground` stored, `OLD_GROUND` means `Old_Ground`
/// and `OLD GROUND` means `Old Ground`.
pub fn find_named<S: AsRef<str>>(names: &[S], name: &str) -> Option<usize> {
    let spaced = name.replace('_', " ");
    let find = |w: &str, same: fn(&str, &str) -> bool| names.iter().position(|n| same(n.as_ref(), w));
    let exact: fn(&str, &str) -> bool = |a, b| a == b;
    let fold: fn(&str, &str) -> bool = |a, b| a.eq_ignore_ascii_case(b);
    find(name, exact)
        .or_else(|| find(&spaced, exact))
        .or_else(|| find(name, fold))
        .or_else(|| find(&spaced, fold))
        .or_else(|| {
            let key = |n: &str| n.replace('_', " ").to_lowercase();
            let want = key(name);
            names.iter().position(|n| key(n.as_ref()) == want)
        })
}

/// The index of the one `name` means among `names` as stored: the exact
/// name first, then the same ignoring case. A stored name (a grading's
/// ground surface, a corridor's alignment, a point group's rule) was
/// written from the stored spelling, so `_` is not read as a space here:
/// where a stored `Old Ground` has gone, `Old Ground` does not mean a
/// later `Old_Ground`. New names are checked the same way, so a group
/// `A_B` can sit beside one named `A B`.
pub fn find_stored<S: AsRef<str>>(names: &[S], name: &str) -> Option<usize> {
    let exact = |a: &str, b: &str| a == b;
    let fold = |a: &str, b: &str| a.eq_ignore_ascii_case(b);
    let find = |same: fn(&str, &str) -> bool| names.iter().position(|n| same(n.as_ref(), name));
    find(exact).or_else(|| find(fold))
}

/// The kind tag of a profile view's default name (`L101 - PV 1`).
pub const PROFILE_VIEW: &str = "PV";
/// The kind tag of a sample line group's default name (`L101 - SL 1`).
pub const SAMPLE_LINES: &str = "SL";
/// The kind tag of a design profile's default name (`L101 - FG 1`): every
/// command that lays one out (RD_PVI, RD_PROFLAYOUT, RD_PROFBESTFIT, the
/// Profile Designer and the profile window) shares it, so their counters
/// run together on an alignment.
pub const DESIGN_PROFILE: &str = "FG";

/// The kind tag of an offset alignment's default name when `RD_OFFSET`
/// makes it (`L101 - OFF 1`); `RD_ALIGNOFFSET` keeps Road's
/// `<name>_offset_<offset>`.
pub const OFFSET_ALIGNMENT: &str = "OFF";

/// The default name of a new object that belongs to an alignment, Civil
/// 3D style: `<parent> - <kind> <n>` (`L101 - PV 2`), with `n` the lowest
/// number from 1 whose name is not in `used` (case ignored). `used` holds
/// the names of that kind in the scope the name must be unique in (the
/// alignment's profiles; every profile view of the project), so a gap left
/// by a deleted or renamed object is filled first. A typed name never
/// goes through here: only the default changes.
pub fn default_name<S: AsRef<str>>(parent: &str, kind: &str, used: &[S]) -> String {
    (1..).map(|n| format!("{parent} - {kind} {n}")).find(|c| find_stored(used, c).is_none()).unwrap()
}

/// File-safe stem for an object name, the same on every system so a
/// project folder can move between Linux and Windows. Letters, digits,
/// space, `-`, `_` and `.` stay; anything else (`/ \ : * ? " < > |`,
/// control characters) becomes `_`. Windows also refuses a name ending in a
/// dot or a space (it drops them, so `profile/<alignment>/` would land
/// elsewhere) and device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`,
/// `LPT1`-`LPT9`, before any extension): a trailing dot or space becomes
/// `_`, and a device name gets a `_` after it (`CON` -> `CON_`,
/// `nul.x` -> `nul_.x`). The display name is kept in the file itself.
pub fn file_stem(name: &str) -> String {
    let mut chars: Vec<char> = name.chars().map(|c| if c.is_alphanumeric() || " -_.".contains(c) { c } else { '_' }).collect();
    for c in chars.iter_mut().rev() {
        if *c != '.' && *c != ' ' {
            break;
        }
        *c = '_';
    }
    let base_len = chars.iter().position(|&c| c == '.').unwrap_or(chars.len());
    let base: String = chars[..base_len].iter().collect();
    if is_device_name(base.trim_end_matches(' ')) {
        chars.insert(base_len, '_');
    }
    chars.into_iter().collect()
}

/// Refuse to write the object `name` to `path` when the file there holds
/// another object whose name only shares its file stem (`A:B` and `A*B`
/// are both `A_B.json`, `CON` and `CON.` both `CON_`): the write would
/// silently replace it (hunt: a traverse `Q*1` overwrote `Q:1`, a feature
/// line `CON.` the graded line `CON`). The same name in other case is the
/// same object. `what` names the kind ("feature line").
pub fn check_file_free(path: &std::path::Path, name: &str, what: &str) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(()) };
    let Some(other) = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|v| v.get("name")?.as_str().map(str::to_owned)) else { return Ok(()) };
    if other.eq_ignore_ascii_case(name) {
        return Ok(());
    }
    Err(format!(
        "The {what} '{name}' would be saved in the same file as the {what} '{other}' ({}), since file names leave out characters such as : * ? and a final dot; give it another name",
        path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
    ))
}

/// What a name must keep to be its own file stem (for the refusals of
/// names that must read back exactly as typed).
pub const STEM_RULE: &str =
    "letters, digits, spaces, - _ and . only, may not end in a dot, and may not be a device name such as CON, NUL or COM1";

/// A Windows device name (`CON`, `PRN`, `AUX`, `NUL`, `COM0`-`COM9`,
/// `LPT0`-`LPT9`, also with superscript digits), case ignored. Windows
/// opens the device, not a file, for such a name with any extension.
pub fn is_device_name(base: &str) -> bool {
    let up = base.to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&up.as_str()) {
        return true;
    }
    let chars: Vec<char> = up.chars().collect();
    let head: String = chars.iter().take(3).collect();
    (head == "COM" || head == "LPT") && chars.len() == 4 && (chars[3].is_ascii_digit() || "\u{b9}\u{b2}\u{b3}".contains(chars[3]))
}

/// Why `name` cannot be a folder or file name on Windows (also checked on
/// Linux, so a project made here opens there): `None` when it can.
pub fn windows_name_problem(name: &str) -> Option<String> {
    if let Some(c) = name.chars().find(|c| r#"<>:"/\|?*"#.contains(*c) || c.is_control()) {
        return Some(format!("'{name}' holds '{}', which Windows refuses in a file name", c.escape_default()));
    }
    if name.ends_with(['.', ' ']) {
        return Some(format!("'{name}' ends in a dot or a space, which Windows drops from a file name"));
    }
    let base = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    if is_device_name(base) {
        return Some(format!("'{name}' is a Windows device name ({base}), which cannot name a file"));
    }
    None
}

/// The paths in `dir`, sorted by path. `read_dir` gives filesystem order,
/// which differs between machines and runs; anything the user sees or a
/// "first found" choice takes from a folder goes through this. A missing
/// or unreadable folder is empty.
pub fn sorted_paths(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut paths: Vec<std::path::PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    paths.sort();
    paths
}

#[cfg(test)]
mod tests {
    use super::{default_name, file_stem, find_named, find_stored, windows_name_problem, sorted_paths, DESIGN_PROFILE, PROFILE_VIEW, SAMPLE_LINES};

    #[test]
    fn default_names_count_from_one_per_parent_and_kind() {
        let none: [&str; 0] = [];
        assert_eq!(default_name("L101", PROFILE_VIEW, &none), "L101 - PV 1");
        assert_eq!(default_name("L101", SAMPLE_LINES, &["L101 - SL 1"]), "L101 - SL 2");
        assert_eq!(default_name("L101", DESIGN_PROFILE, &["L101 - FG 1", "L101 - FG 2"]), "L101 - FG 3");
        // Another kind or another parent does not count.
        assert_eq!(default_name("L101", PROFILE_VIEW, &["L101 - SL 1", "L102 - PV 1", "L101"]), "L101 - PV 1");
    }

    #[test]
    fn default_names_fill_the_lowest_gap() {
        assert_eq!(default_name("L101", DESIGN_PROFILE, &["L101 - FG 2", "L101 - FG 3"]), "L101 - FG 1");
        assert_eq!(default_name("L101", DESIGN_PROFILE, &["L101 - FG 1", "L101 - FG 3"]), "L101 - FG 2");
    }

    #[test]
    fn default_names_skip_a_name_used_in_another_case() {
        assert_eq!(default_name("L101", DESIGN_PROFILE, &["l101 - fg 1"]), "L101 - FG 2");
        assert_eq!(default_name("Main Road", PROFILE_VIEW, &["MAIN ROAD - PV 1", "Main road - PV 2"]), "Main Road - PV 3");
        // The typed `_` spelling is another name (as `find_stored` reads it).
        assert_eq!(default_name("Main Road", PROFILE_VIEW, &["Main_Road - PV 1"]), "Main Road - PV 1");
    }

    #[test]
    fn folder_paths_come_back_sorted() {
        let dir = crate::test_support::TempDir::new("sorted-paths");
        // Made out of order, many enough that filesystem order is not sorted.
        let names: Vec<String> = (0..40).map(|i| format!("f{:02}.json", (i * 17) % 40)).collect();
        for n in &names {
            std::fs::write(dir.path().join(n), "{}").unwrap();
        }
        let got: Vec<String> = sorted_paths(dir.path()).iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
        let mut want = names.clone();
        want.sort();
        assert_eq!(got, want);
        assert!(sorted_paths(&dir.path().join("none")).is_empty());
    }

    #[test]
    fn file_stems() {
        assert_eq!(file_stem("Main Road"), "Main Road");
        assert_eq!(file_stem("A/B: C*"), "A_B_ C_");
        assert_eq!(file_stem("Rte 66"), "Rte 66");
        assert_eq!(file_stem("v1.2"), "v1.2");
    }

    #[test]
    fn file_stems_are_windows_safe() {
        // Every character Windows refuses becomes `_`.
        assert_eq!(file_stem(r#"a<b>c:d"e/f\g|h?i*j"#), "a_b_c_d_e_f_g_h_i_j");
        assert_eq!(file_stem("tab\there\u{0}x"), "tab_here_x");
        // A trailing dot or space would be dropped by Windows.
        assert_eq!(file_stem("Road."), "Road_");
        assert_eq!(file_stem("Road. ."), "Road___");
        assert_eq!(file_stem("Road "), "Road_");
        // Device names, any case, also before an extension.
        assert_eq!(file_stem("CON"), "CON_");
        assert_eq!(file_stem("nul"), "nul_");
        assert_eq!(file_stem("Com1"), "Com1_");
        assert_eq!(file_stem("LPT9.old"), "LPT9_.old");
        assert_eq!(file_stem("aux .x"), "aux _.x");
        // Not device names.
        assert_eq!(file_stem("CONE"), "CONE");
        assert_eq!(file_stem("COM10"), "COM10");
        assert_eq!(file_stem("Main CON"), "Main CON");
        // Every result is a name Windows takes.
        for n in ["CON", "a:b", "x.", "PRN.txt", "  ", "...", "COM\u{b9}", "a?b "] {
            assert_eq!(windows_name_problem(&file_stem(n)), None, "{n} -> {}", file_stem(n));
        }
    }

    #[test]
    fn windows_name_problems() {
        assert_eq!(windows_name_problem("Job 12"), None);
        assert_eq!(windows_name_problem("v1.2"), None);
        for bad in ["a:b", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b", "a/b", "a\\b", "x.", "x ", "CON", "nul.txt", "com3", "LPT1"] {
            assert!(windows_name_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn exact_name_first() {
        // Both spellings stored: the literal one wins, whatever its case.
        let both = ["Old Ground", "Old_Ground"];
        assert_eq!(find_named(&both, "Old_Ground"), Some(1));
        assert_eq!(find_named(&both, "Old Ground"), Some(0));
        // Exact first, so a real underscore is not read as a space.
        let names = ["my road", "my_road"];
        assert_eq!(find_named(&names, "my_road"), Some(1));
        assert_eq!(find_named(&names, "my road"), Some(0));
    }

    #[test]
    fn underscore_read_as_space() {
        assert_eq!(find_named(&["Old Ground"], "Old_Ground"), Some(0));
        assert_eq!(find_named(&["West Side"], "west_side"), Some(0));
        assert_eq!(find_named(&["East Side"], "East_End"), None);
        // A literal `old_ground` does not beat the spaced exact name.
        assert_eq!(find_named(&["old_ground", "Old Ground"], "Old_Ground"), Some(1));
    }

    #[test]
    fn case_ignored_after_the_exact_spelling() {
        // `old_ground` exact (case-folded) wins over the spaced `Old Ground`.
        assert_eq!(find_named(&["old_ground", "Old Ground"], "OLD_GROUND"), Some(0));
        assert_eq!(find_named(&["Old Ground", "old_ground"], "OLD_GROUND"), Some(1));
        assert_eq!(find_named(&["West Side"], "WEST SIDE"), Some(0));
        assert_eq!(find_named(&["Old Ground"], "old_ground"), Some(0));
    }

    #[test]
    fn real_underscore_names() {
        let names = ["Main Road", "Main Road_offset_5", "Side_Road"];
        assert_eq!(find_named(&names, "Main_Road_offset_5"), Some(1));
        assert_eq!(find_named(&names, "Main Road_offset_5"), Some(1));
        assert_eq!(find_named(&names, "Main_Road"), Some(0));
        assert_eq!(find_named(&names, "Side_Road"), Some(2));
        assert_eq!(find_named(&names, "Main_Road_offset_6"), None);
    }

    #[test]
    fn stored_names_ignore_only_case() {
        // Exact first, then case.
        let both = ["Old Ground", "Old_Ground"];
        assert_eq!(find_stored(&both, "Old Ground"), Some(0));
        assert_eq!(find_stored(&both, "Old_Ground"), Some(1));
        assert_eq!(find_stored(&both, "OLD GROUND"), Some(0));
        assert_eq!(find_stored(&both, "OLD_GROUND"), Some(1));
        // `_` is not read as a space: where 'Old Ground' has gone, a stored
        // 'Old Ground' does not mean the later 'Old_Ground'.
        assert_eq!(find_stored(&["Old_Ground"], "Old Ground"), None);
        assert_eq!(find_stored(&["Old Ground"], "Old_Ground"), None);
        // A new name clashes only on the same spelling: A_B beside A B.
        assert_eq!(find_stored(&["A B"], "A_B"), None);
        assert_eq!(find_stored(&["A B"], "a b"), Some(0));
        assert_eq!(find_stored(&["A_B", "A B"], "A_B"), Some(0));
    }
}
