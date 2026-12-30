// SPDX-License-Identifier: GPL-3.0-only
//! The bridge between an edit session and the window: which mode the
//! window opens in, and the strokes, table rows and grips the session
//! currently shows. Everything is linked by element index.

use civil_engine::alignment::build::MoveRule;
use civil_engine::alignment::AlignmentData;
use civil_engine::edit_session::{round_trip, EditSession, GripInfo, RebuildMode, RoundTrip};
use civil_engine::view::{element_rows, element_strokes, plan_labels, ElementRow, ElementStroke, PlanLabel};

use crate::tangent_view;

/// How the window can open an alignment the PI round trip doesn't carry
/// exactly.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    /// What differs, or why the PI rebuild refuses, for the notice.
    pub reason: String,
    /// "Edit as it is" ([`edit_as_it_is`]) opens a session.
    pub edit_as_is: bool,
    /// The Rebuild as Tangent preview opens.
    pub tangent: bool,
}

/// How the window starts on an alignment. This is the one place the mode is
/// chosen.
pub enum Opened {
    /// The PI round trip is exact: edit with the full rebuild.
    Editing(Box<EditSession>),
    /// The alignment doesn't round-trip. The window asks how to open it,
    /// offering only the openings that work for it.
    Choice(Choice),
    /// No opening works: view-only with the reason.
    ViewOnly(String),
}

/// Decide how the window opens `data`.
pub fn open(data: &AlignmentData, name: &str) -> Opened {
    match round_trip(data) {
        RoundTrip::Exact => match EditSession::open(data) {
            Ok(session) => Opened::Editing(Box::new(session)),
            Err(e) => Opened::ViewOnly(format!("'{name}' could not open for editing, so it opens view-only: {e}")),
        },
        RoundTrip::Changes(changes) => Opened::Choice(Choice {
            reason: format!(
                "'{name}' doesn't survive the PI round trip exactly ({} {} at 1 mm).",
                civil_engine::format::plural(changes.len(), "element"),
                civil_engine::format::one_or(changes.len(), "differs", "differ")
            ),
            edit_as_is: true,
            tangent: true,
        }),
        RoundTrip::Refuses(reason) => refused(data, name, &reason),
    }
}

/// An alignment the full PI rebuild refuses. It may still have a PI table
/// (the rebuild's tangents don't fit) or not (a half circle); offer each
/// opening that works, and stay view-only only when none does. `reason` is
/// the engine's refusal of the full rebuild.
fn refused(data: &AlignmentData, name: &str, reason: &str) -> Opened {
    let edit = edit_as_it_is(data);
    let tangent = tangent_view::refusal(data);
    match (edit, tangent) {
        (Ok(_), tangent) => Opened::Choice(Choice {
            reason: format!("'{name}' can't be rebuilt exactly from its PIs: {reason}."),
            edit_as_is: true,
            tangent: tangent.is_none(),
        }),
        (Err(edit_reason), None) => Opened::Choice(Choice {
            reason: format!(
                "'{name}' can't be edited from its PIs: {edit_reason}. It can be rebuilt as tangent."
            ),
            edit_as_is: false,
            tangent: true,
        }),
        (Err(edit_reason), Some(tangent_reason)) => Opened::ViewOnly(format!(
            "'{name}' can't be edited ({edit_reason}), and it can't be rebuilt as tangent either \
             ({tangent_reason}), so it opens view-only."
        )),
    }
}

/// Edit an alignment that doesn't round-trip exactly as it is (option C,
/// #1092): only the elements around an edited PI are rebuilt, and a moved
/// PI's curve turns onto the new legs ([`MoveRule::FollowLegs`]).
pub fn edit_as_it_is(data: &AlignmentData) -> Result<EditSession, String> {
    EditSession::open_around_with(data, MoveRule::FollowLegs)
}

/// Reopen a saved alignment the way the window had it before the save: the
/// fresh session starts from the saved data, so it has nothing to undo and
/// nothing to save.
pub fn reopen(data: &AlignmentData, mode: RebuildMode) -> Result<EditSession, String> {
    match mode {
        RebuildMode::Full => EditSession::open(data),
        RebuildMode::AroundEdited => edit_as_it_is(data),
    }
}

/// What the session shows: the edited strokes, the element table rows, the
/// plan labels and the grips, all keyed by element index.
pub struct SessionView {
    pub strokes: Vec<ElementStroke>,
    pub rows: Vec<ElementRow>,
    pub labels: Vec<PlanLabel>,
    pub grips: Vec<GripInfo>,
}

/// Rebuild the session's strokes, rows, labels and grips from its current
/// alignment.
pub fn session_view(session: &EditSession) -> SessionView {
    let alignment = session.alignment();
    SessionView {
        strokes: element_strokes(alignment),
        rows: element_rows(alignment),
        labels: plan_labels(alignment),
        grips: session.grips(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use civil_engine::alignment::build::{self, Pi, Segment};
    use civil_engine::edit_session::{Grip, RebuildMode};
    use civil_engine::view::ElementKind;
    use civil_engine::Point;

    fn curve_pis() -> [Pi; 3] {
        [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 100.0), Some(50.0)),
            Pi::new(Point::new(100.0, 100.0), None),
        ]
    }

    fn data(pis: &[Pi]) -> AlignmentData {
        AlignmentData { name: Some("Test".into()), coord_geom: build::from_pis(pis).expect("test PIs build"), ..Default::default() }
    }

    /// [`data`]'s first line pulled 0.5 m sideways from the curve it meets,
    /// so the PI rebuild differs from the saved geometry.
    fn kinked_data() -> AlignmentData {
        let mut d = data(&curve_pis());
        let civil_engine::alignment::ElementData::Line(l) = &mut d.coord_geom[0] else {
            panic!("test data starts with a line")
        };
        l.end = Point::new(l.end.n + 0.5, l.end.e);
        d
    }

    #[test]
    fn exact_data_opens_for_editing_with_the_full_rebuild() {
        let Opened::Editing(session) = open(&data(&curve_pis()), "Test") else {
            panic!("an exact alignment opens for editing")
        };
        assert_eq!(session.mode(), RebuildMode::Full);
    }

    #[test]
    fn data_that_does_not_round_trip_offers_the_choice_including_option_c() {
        let Opened::Choice(choice) = open(&kinked_data(), "Kinked") else {
            panic!("a changed round trip offers the choice")
        };
        assert!(choice.reason.contains("'Kinked'"), "{}", choice.reason);
        assert!(choice.reason.contains("round trip"), "{}", choice.reason);
        assert!(choice.reason.contains("(1 element differs at 1 mm)"), "{}", choice.reason);
        assert!(choice.edit_as_is && choice.tangent, "both openings work here");

        // Option C opens the same alignment for editing as it is.
        let session = edit_as_it_is(&kinked_data()).expect("option C opens the kinked chain");
        assert_eq!(session.mode(), RebuildMode::AroundEdited);
        assert_eq!(session.move_rule(), MoveRule::FollowLegs);
        assert!(session.changed_elements().is_empty(), "opened as imported, nothing changed yet");
    }

    #[test]
    fn a_saved_around_edited_alignment_reopens_with_the_same_rule() {
        let data = kinked_data();
        let reopened = reopen(&data, RebuildMode::AroundEdited).expect("the saved chain reopens");
        assert_eq!(reopened.mode(), RebuildMode::AroundEdited);
        assert_eq!(reopened.move_rule(), MoveRule::FollowLegs);
        assert!(!reopened.can_undo() && !reopened.can_redo());
        assert!(reopened.changed_elements().is_empty(), "the record was reloaded, not edited");
    }

    /// A line, a 90° R40 curve and a short line heading back at it: the
    /// curve has a PI table, but its 40 m tangents don't fit the 31.6 m leg
    /// to the alignment's end, so the full PI rebuild refuses.
    fn refused_pi_data() -> AlignmentData {
        let pis = [
            Pi::new(Point::new(0.0, 0.0), None),
            Pi::new(Point::new(0.0, 100.0), Some(40.0)),
            Pi::new(Point::new(100.0, 100.0), None),
        ];
        let mut data = data(&pis);
        let civil_engine::alignment::data::ElementData::Line(last) =
            data.coord_geom.last_mut().expect("the chain ends with a line")
        else {
            panic!("the chain ends with a line")
        };
        last.end = Point::new(30.0, 90.0);
        data
    }

    #[test]
    fn a_refused_pi_rebuild_offers_the_choice_not_no_pi_form() {
        let data = refused_pi_data();
        let Opened::Choice(choice) = open(&data, "Refused") else {
            panic!("a refused PI rebuild offers the choice")
        };
        assert!(choice.edit_as_is, "the PI table opens for editing as it is");
        assert!(choice.tangent, "the tangent rebuild builds it");
        assert!(choice.reason.contains("'Refused'"), "{}", choice.reason);
        assert!(choice.reason.contains("can't be rebuilt exactly from its PIs"), "{}", choice.reason);
        assert!(!choice.reason.contains("no PI form"), "{}", choice.reason);

        // Option C opens the refused chain; the curve's PI is in the table.
        let session = edit_as_it_is(&data).expect("option C opens the refused chain");
        assert_eq!(session.mode(), RebuildMode::AroundEdited);
        assert_eq!(session.pis().len(), 3);
    }

    #[test]
    fn data_with_no_pi_form_opens_view_only_with_the_reason() {
        // A half circle has no PI to convert to, and no corner the tangent
        // rebuild can fit.
        let half = AlignmentData {
            coord_geom: build::from_segments(&[Segment {
                start: Point::new(0.0, 0.0),
                end: Point::new(0.0, 100.0),
                bulge: 1.0,
            }])
            .expect("the half circle builds"),
            ..Default::default()
        };
        let Opened::ViewOnly(message) = open(&half, "Half") else { panic!("a half circle is view-only") };
        assert!(message.contains("'Half'"), "{message}");
        assert!(message.contains("can't be edited"), "{message}");
        assert!(message.contains("180°"), "{message}");
        assert!(message.contains("can't be rebuilt as tangent either"), "{message}");
        assert!(message.contains("view-only"), "{message}");
        assert!(edit_as_it_is(&half).is_err(), "there is no PI table to edit");
    }

    #[test]
    fn session_view_follows_the_edited_alignment() {
        let mut session = match open(&data(&curve_pis()), "Test") {
            Opened::Editing(session) => session,
            _ => panic!("an exact alignment opens for editing"),
        };
        let first = session_view(&session);
        assert_eq!(first.rows.len(), session.alignment().elements.len());
        assert_eq!(first.strokes.len(), first.rows.len());
        assert!(!first.labels.is_empty(), "the plan has its labels");
        for (i, row) in first.rows.iter().enumerate() {
            assert_eq!(row.index, i);
            assert_eq!(first.strokes[i].element, i);
        }
        let curve = |view: &SessionView| {
            view.rows.iter().find(|r| r.kind == ElementKind::Curve).expect("a curve row").clone()
        };
        let radius = curve(&first).radius.expect("the curve has a radius");
        assert!((radius - 50.0).abs() < 1e-9, "{radius}");
        assert!(first.grips.iter().any(|g| matches!(g.grip, Grip::Radius { .. })));

        // An edit shows up in the next view, linked by the same index.
        session.set_radius(1, Some(75.0)).expect("the radius edit builds");
        let second = session_view(&session);
        let radius = curve(&second).radius.expect("the curve has a radius");
        assert!((radius - 75.0).abs() < 1e-9, "{radius}");
        assert_eq!(second.strokes[1].element, 1);
    }
}
