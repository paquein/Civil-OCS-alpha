// SPDX-License-Identifier: GPL-3.0-or-later
//! The bare `RD_ALIGNDRAW` and `RD_ALIGNUNDRAW` dialog: a tick per
//! alignment under **Tick All** and **Untick All** (and a filter for a long
//! list, [`super::ticklist`]), so several are drawn or removed from the
//! drawing in one go (user, 2026-11-24). OK dispatches the typed `NAMES=`
//! form (`*` when Draw has every alignment ticked); Cancel changes nothing.

use super::alignment_edit::batch_name;
use super::landxml_pick::encode;
use super::profile::tick_rows;
use super::*;
use ocs_plugin_api::dialog::{DialogControl, DialogDef, DialogResponse, DialogValue};

/// Which command the dialog is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TickMode {
    Draw,
    Undraw,
}

impl TickMode {
    fn command(self) -> &'static str {
        match self {
            TickMode::Draw => "RD_ALIGNDRAW",
            TickMode::Undraw => "RD_ALIGNUNDRAW",
        }
    }
}

pub(super) struct AlignTicksDialog {
    mode: TickMode,
    /// The alignments offered: all of the project's (Draw), or those drawn
    /// here (Remove).
    names: Vec<String>,
    on: Vec<bool>,
    error: Option<String>,
    /// OK or Cancel was given: the host asks for the dialog again after a
    /// dispatch, and must not get it.
    closed: bool,
}

impl AlignTicksDialog {
    /// Draw starts with every alignment ticked (OK as it opens draws them
    /// all, as before); Remove starts with none.
    pub(super) fn new(mode: TickMode, names: Vec<String>) -> Self {
        let on = vec![mode == TickMode::Draw; names.len()];
        Self { mode, names, on, error: None, closed: false }
    }

    /// The list's ticks: control id and name, every alignment at once, one
    /// per line (user, 2026-11-25).
    fn rows(&self) -> Vec<(String, String)> {
        self.names.iter().enumerate().map(|(i, n)| (format!("N{i}"), n.clone())).collect()
    }

    fn dialog(&self) -> DialogDef {
        let (title, button, text) = match self.mode {
            TickMode::Draw => (
                "Draw Alignments",
                "Draw",
                "Tick the alignments to draw; what was drawn for each is replaced. The Project Browser's Alignments list shows which are drawn now.",
            ),
            TickMode::Undraw => (
                "Remove Alignments from Drawing",
                "Remove",
                "Tick the alignments to erase from this drawing. The project keeps them, and their views stay.",
            ),
        };
        let mut d = DialogDef::new(title).width(640.0);
        if let Some(e) = &self.error {
            d = d.with_control(DialogControl::InfoText { text: format!("Not applied: {e}"), align_h: None });
        }
        d = d.with_control(DialogControl::InfoText { text: text.into(), align_h: None }).with_row(super::ticklist::buttons());
        if let Some(filter) = super::ticklist::filter(self.names.len()) {
            d = d.with_control(filter);
        }
        if let Some(status) = super::ticklist::status(&self.on) {
            d = d.with_control(status);
        }
        for row in tick_rows(self.rows().into_iter().zip(&self.on).map(|((id, name), on)| (id, name, *on)).collect()) {
            d = d.with_control(row);
        }
        d.submit_label(button)
    }

    /// The typed line for the ticks as they stand.
    fn line(&self) -> Result<String, String> {
        let names: Vec<&String> = self.names.iter().zip(&self.on).filter(|(_, on)| **on).map(|(n, _)| n).collect();
        if names.is_empty() {
            return Err("tick at least one alignment".into());
        }
        if self.mode == TickMode::Draw && names.len() == self.names.len() {
            return Ok("RD_ALIGNDRAW *".into());
        }
        let mut words = Vec::new();
        for n in names {
            let word = encode(n);
            // Two names that differ only by a space and `_` can't both ride.
            if batch_name(&self.names, &word).ok().as_deref() != Some(n.as_str()) {
                return Err(format!("'{n}': the typed line can't carry this alignment's name; rename it first (RD_ALIGNRENAME)"));
            }
            words.push(word);
        }
        Ok(format!("{} NAMES={}", self.mode.command(), words.join(",")))
    }

    /// Keep the submitted ticks, then the line to dispatch.
    fn take(&mut self, values: &std::collections::HashMap<String, DialogValue>) -> Result<String, String> {
        for i in 0..self.names.len() {
            if let Some(DialogValue::Bool(x)) = values.get(&format!("N{i}")) {
                self.on[i] = *x;
            }
        }
        self.line()
    }
}

impl InteractiveCommand for AlignTicksDialog {
    fn prompt(&self) -> String {
        match &self.error {
            Some(e) => format!("{}  {e}. Fix the values:", self.mode.command()),
            None => format!("{}  Tick the alignments:", self.mode.command()),
        }
    }
    fn on_point(&mut self, _pt: [f64; 3]) -> CommandStep {
        CommandStep::NeedPoint
    }
    /// An Enter while the dialog is open (such as the one ending a
    /// dispatched line) keeps it; once answered it just ends.
    fn on_enter(&mut self) -> CommandStep {
        if self.closed { CommandStep::Done } else { CommandStep::NeedPoint }
    }
    fn modal_dialog(&self) -> Option<DialogDef> {
        (!self.closed).then(|| self.dialog())
    }
    /// Tick All, Untick All and the filter change the open list.
    fn on_dialog_action(&mut self, event: ocs_plugin_api::dialog::DialogEvent) -> ocs_plugin_api::dialog::DialogActionResponse {
        if self.closed {
            return ocs_plugin_api::dialog::DialogActionResponse::None;
        }
        super::ticklist::answer(&event, &self.rows(), &mut self.on)
    }
    fn on_dialog_response(&mut self, response: DialogResponse) -> CommandStep {
        let DialogResponse::Submitted(values) = response else {
            self.closed = true;
            return CommandStep::Done;
        };
        match self.take(&values) {
            Ok(line) => {
                self.closed = true;
                self.error = None;
                CommandStep::Dispatch(line)
            }
            Err(e) => {
                self.error = Some(e);
                CommandStep::NeedPoint
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn submit(d: &mut AlignTicksDialog, set: &[(&str, bool)]) -> CommandStep {
        let mut values = super::super::dialogs_hunt::defaults(&d.modal_dialog().unwrap());
        for (id, on) in set {
            values.insert((*id).into(), DialogValue::Bool(*on));
        }
        d.on_dialog_response(DialogResponse::Submitted(values))
    }

    fn dispatched(step: CommandStep) -> String {
        match step {
            CommandStep::Dispatch(s) => s,
            other => panic!("expected a Dispatch, got {other:?}"),
        }
    }

    fn names() -> Vec<String> {
        ["Main St", "Ramp_2", "Side"].map(String::from).to_vec()
    }

    #[test]
    fn draw_ticks_all_and_dispatches_star_or_names() {
        let mut d = AlignTicksDialog::new(TickMode::Draw, names());
        assert_eq!(d.modal_dialog().unwrap().submit_label, "Draw");
        assert_eq!(dispatched(submit(&mut d, &[])), "RD_ALIGNDRAW *");
        assert!(d.modal_dialog().is_none() && matches!(d.on_enter(), CommandStep::Done));
        let mut d = AlignTicksDialog::new(TickMode::Draw, names());
        assert_eq!(dispatched(submit(&mut d, &[("N1", false)])), "RD_ALIGNDRAW NAMES=Main_St,Side");
    }

    /// Untick All is a button: the open list is cleared, nothing is
    /// dispatched, and OK then draws what was ticked after it.
    #[test]
    fn untick_all_clears_the_open_list_then_some_are_ticked() {
        use super::super::ticklist;
        use ocs_plugin_api::dialog::DialogActionResponse;
        let mut d = AlignTicksDialog::new(TickMode::Draw, names());
        let r = d.on_dialog_action(ticklist::event(ticklist::UNTICK_ALL, None, Default::default()));
        let DialogActionResponse::UpdateValues(set) = r else { panic!("{r:?}") };
        assert_eq!(set.len(), 3);
        assert!((0..3).all(|i| set[&format!("N{i}")] == DialogValue::Bool(false)));
        assert_eq!(d.on, [false; 3]);
        assert!(d.modal_dialog().is_some() && d.error.is_none());
        assert_eq!(dispatched(submit(&mut d, &[("N2", true)])), "RD_ALIGNDRAW NAMES=Side");
        // Tick All on Remove, with a tick the user had set by hand.
        let mut d = AlignTicksDialog::new(TickMode::Undraw, names());
        d.on_dialog_action(ticklist::event(ticklist::TICK_ALL, None, [("N1".to_string(), DialogValue::Bool(true))].into()));
        assert_eq!(d.on, [true; 3]);
        // The help line is one line, and Draw's points to the Browser.
        let info = |d: &AlignTicksDialog| d.modal_dialog().unwrap().rows.iter().flat_map(|r| r.controls.clone()).filter_map(|c| match c { DialogControl::InfoText { text, .. } => Some(text), _ => None }).collect::<Vec<_>>();
        assert_eq!(info(&d), ["Tick the alignments to erase from this drawing. The project keeps them, and their views stay."]);
        let d = AlignTicksDialog::new(TickMode::Draw, names());
        assert_eq!(info(&d), ["Tick the alignments to draw; what was drawn for each is replaced. The Project Browser's Alignments list shows which are drawn now."]);
        assert_eq!(ticklist::controls(&d.modal_dialog().unwrap()), [ticklist::TICK_ALL, ticklist::UNTICK_ALL]);
    }

    #[test]
    fn undraw_starts_unticked_and_refuses_none() {
        let mut d = AlignTicksDialog::new(TickMode::Undraw, names());
        assert!(matches!(submit(&mut d, &[]), CommandStep::NeedPoint));
        assert_eq!(d.error.as_deref(), Some("tick at least one alignment"));
        assert_eq!(dispatched(submit(&mut d, &[("N0", true), ("N1", true), ("N2", true)])), "RD_ALIGNUNDRAW NAMES=Main_St,Ramp_2,Side");
        let mut d = AlignTicksDialog::new(TickMode::Undraw, names());
        assert!(matches!(d.on_dialog_response(DialogResponse::Cancelled), CommandStep::Done));
    }

    /// Every alignment is listed at once, one per line, with no page
    /// choice (user, 2026-11-25).
    #[test]
    fn every_name_is_listed_at_once_one_per_line() {
        let many: Vec<String> = (0..135).map(|i| format!("A{i}")).collect();
        let mut d = AlignTicksDialog::new(TickMode::Undraw, many);
        let def = d.modal_dialog().unwrap();
        let controls: Vec<&DialogControl> = def.rows.iter().flat_map(|r| &r.controls).collect();
        let ticks = controls.iter().filter(|c| matches!(c, DialogControl::Checkbox { id, .. } if id.starts_with('N'))).count();
        assert_eq!(ticks, 135, "all 135 names, each a control of its own");
        assert!(!controls.iter().any(|c| matches!(c, DialogControl::Row { .. })), "no row packs several ticks");
        assert!(!controls.iter().any(|c| matches!(c, DialogControl::Choice { .. })), "no page choice");
        // Tick All, Untick All and the filter are above the list.
        let all = controls.iter().position(|c| matches!(c, DialogControl::Button { id, .. } if id == super::super::ticklist::TICK_ALL)).expect("the button");
        let filter = controls.iter().position(|c| matches!(c, DialogControl::Text { id, .. } if id == super::super::ticklist::FILTER)).expect("a long list has the filter");
        let first = controls.iter().position(|c| matches!(c, DialogControl::Checkbox { id, .. } if id == "N0")).unwrap();
        assert!(all < filter && filter < first, "the buttons and the filter are above the list");
        assert_eq!(dispatched(submit(&mut d, &[("N3", true), ("N131", true)])), "RD_ALIGNUNDRAW NAMES=A3,A131");
    }
}
