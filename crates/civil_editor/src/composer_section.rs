// SPDX-License-Identifier: GPL-3.0-only
//! The composer's name for the shared window building blocks: they began
//! here and now live in `ui_kit`, used by every window. The tests below
//! check them in the composer's right column.

pub(crate) use crate::ui_kit::*;

#[cfg(test)]
mod tests {
    use super::super::{ComposerApp, Selection, TOOLS_MIN_WIDTH};
    use crate::control;
    use civil_engine::corridor::Side;
    use civil_engine::subassembly::{
        LinkTemplate, Mark, ParamValue, Parameter, ParameterValue, PointTemplate, RuleTemplate, Subassembly, TargetDef, TargetKind, VERSION,
    };
    use civil_engine::test_support::TempDir;
    use eframe::egui;

    const SCREEN: egui::Rect = egui::Rect { min: egui::Pos2::ZERO, max: egui::pos2(1200.0, 2400.0) };

    fn point(name: &str, from: Option<&str>, dx: f64) -> PointTemplate {
        PointTemplate { rme: Vec::new(),
            name: name.to_owned(),
            codes: Vec::new(),
            line_by_name: false,
            from: from.map(str::to_owned),
            rule: RuleTemplate::DeltaXY { dx: ParamValue::Number(dx), dy: ParamValue::Number(0.0) },
            reverse: false,
            superelevation: false,
            shoulder: false,
            target: None,
            elevation_target: None,
            mark: Mark::Always,
            auxiliary: false,
        }
    }

    /// A piece with long names everywhere a name is shown in the column.
    fn piece(name: &str) -> Subassembly {
        Subassembly {
            version: VERSION,
            name: name.to_owned(),
            side: Side::Right,
            parameters: vec![
                Parameter::new("Width".to_owned(), ParameterValue::Number(1.2)),
                Parameter::new("AVeryLongSubassemblyParameterNameIndeed".to_owned(), ParameterValue::Number(3.0)),
            ],
            targets: vec![
                TargetDef { name: "BOW".to_owned(), kind: TargetKind::Offset },
                TargetDef { name: "ALongTargetNameThatGoesOnAndOn".to_owned(), kind: TargetKind::Elevation },
            ],
            geometry: Vec::new(),
            points: vec![point("P1", None, 0.0), point("P2", Some("P1"), 1.0)],
            links: vec![LinkTemplate { rme: Vec::new(), from: "P1".to_owned(), to: "P2".to_owned(), codes: Vec::new(), mark: Mark::Always, auxiliary: false }],
            shapes: Vec::new(),
            logic: None,
        }
    }

    /// Draw the column at its narrowest a few times and return its rect and
    /// the controls of the last frame.
    fn draw(app: &mut ComposerApp, ctx: &egui::Context) -> (egui::Rect, Vec<control::Control>) {
        let mut rect = egui::Rect::NOTHING;
        for _ in 0..3 {
            control::frame_start();
            let input = egui::RawInput { screen_rect: Some(SCREEN), ..Default::default() };
            let mut output = ctx.run_ui(input, |ui| rect = app.tools_column(ui, Some(TOOLS_MIN_WIDTH)));
            output.textures_delta.clear();
        }
        control::frame_start();
        (rect, control::test_shown_controls())
    }

    #[test]
    fn every_control_of_the_subassembly_column_stays_inside_it_at_its_narrowest_and_sections_fold() {
        control::enable_registry();
        let dir = TempDir::new("section-layout");
        let long = "R4A_Curb_Gutter_Section_Without_Walk_Lip_Curb_Extension_Right";
        piece(long).save(&dir.path().join(format!("{long}.json"))).unwrap();
        piece("Lane").save(&dir.path().join("Lane.json")).unwrap();
        let mut app = ComposerApp::assemble(dir.path().to_path_buf(), None);
        app.open_named(long);
        app.selected = Selection::Link(1);
        let ctx = egui::Context::default();
        let (panel, controls) = draw(&mut app, &ctx);
        assert!((panel.width() - TOOLS_MIN_WIDTH).abs() < 1.0, "{panel:?}");
        for name in [
            "Library filter",
            "Library folder",
            "Refresh",
            "New subassembly",
            "Drawing: Left",
            "Point tool: Measure",
            "Tools: Delete",
            "Grid",
            "Delete parameter AVeryLongSubassemblyParameterNameIndeed",
            "Add parameter",
            "Delete target ALongTargetNameThatGoesOnAndOn",
            "Add target",
            "Add shape code",
            "Import PKT...",
        ] {
            assert!(controls.iter().any(|c| c.name == name), "'{name}' is drawn");
        }
        // The panel's inner margin is 12 on each side.
        let (left, right) = (panel.min.x + 11.5, panel.max.x - 11.5);
        for c in &controls {
            assert!(c.rect.min.x >= left && c.rect.max.x <= right, "'{}' at {:?} leaves the column {left}..{right}", c.name, c.rect);
        }
        let insert = controls.iter().find(|c| c.name == "Tools: Insert point").unwrap();
        assert!(insert.enabled, "a selected link can take a point");

        // A new piece can be drawn: the Draw geometry grid and its settings.
        app.draw.new_name = "Fresh".to_owned();
        app.new_subassembly();
        let (_, controls) = draw(&mut app, &ctx);
        for name in ["Tool: Erase", "Fillet radius", "Offset", "Segments per new curve"] {
            assert!(controls.iter().any(|c| c.name == name), "'{name}' is drawn");
        }
        for c in &controls {
            assert!(c.rect.min.x >= left && c.rect.max.x <= right, "'{}' at {:?} leaves the column {left}..{right}", c.name, c.rect);
        }

        // A folded section hides its controls, and stays folded.
        let key = egui::Id::new(("composer-section", "tools"));
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(&ctx, key, true);
        state.set_open(false);
        state.store(&ctx);
        let (_, controls) = draw(&mut app, &ctx);
        assert!(!controls.iter().any(|c| c.name == "Point tool: Select"), "the Tools section is folded");
        assert!(controls.iter().any(|c| c.name == "Section: Tools" && c.value.as_deref() == Some("false")));
        assert!(controls.iter().any(|c| c.name == "Import PKT..."), "the others stay open");
    }
}
