//! Undo and redo for Motion: the timeline and the still's look, as the GTK
//! editor keeps both in one Motion history.
//!
//! The history watches the document after every event instead of being told by
//! each control, and folds a burst of changes (a slider drag, typing) into one
//! step.

use crate::capture::editor::state::Look;
use crate::recording::editor::model::MotionState;

use super::super::session::motion_content;

const LIMIT: usize = 100;
/// Changes closer together than this share one step.
const BURST_SECONDS: f64 = 0.35;

#[derive(Clone)]
pub(super) struct Step {
    pub(super) model: MotionState,
    pub(super) look: Look,
}

impl Step {
    /// Selection and playhead are not edits.
    fn same(&self, other: &Self) -> bool {
        self.look == other.look && motion_content(&self.model) == motion_content(&other.model)
    }
}

#[derive(Default)]
pub(super) struct History {
    last: Option<Step>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    changed_at: Option<f64>,
}

impl History {
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(super) fn observe(&mut self, current: Step, now: f64) {
        if let Some(last) = self.last.take() {
            if !last.same(&current) {
                if self
                    .changed_at
                    .is_none_or(|at| now - at > BURST_SECONDS)
                {
                    self.undo.push(last);
                    if self.undo.len() > LIMIT {
                        self.undo.remove(0);
                    }
                }
                self.redo.clear();
                self.changed_at = Some(now);
            }
        }
        self.last = Some(current);
    }

    pub(super) fn undo(&mut self, current: Step) -> Option<Step> {
        // A change that was put back by hand leaves an identical step behind.
        while self.undo.last().is_some_and(|step| step.same(&current)) {
            self.undo.pop();
        }
        let previous = self.undo.pop()?;
        self.redo.push(current);
        Some(self.settle(previous))
    }

    pub(super) fn redo(&mut self, current: Step) -> Option<Step> {
        let next = self.redo.pop()?;
        self.undo.push(current);
        Some(self.settle(next))
    }

    /// The restored step is the document now, so it is not seen as a change.
    fn settle(&mut self, step: Step) -> Step {
        self.last = Some(step.clone());
        self.changed_at = None;
        step
    }
}
