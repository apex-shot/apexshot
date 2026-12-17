//! The Linux editor's redaction edits on `VideoEditState`.

use super::redaction::{
    trim_redaction_mask, MaskEdge, RedactionKind, RedactionMask, RedactionRect, RedactionSnapshot,
    ScanTargets,
};

impl super::model::VideoEditState {
    pub(crate) fn record_redaction_edit(&mut self) {
        self.redact.previous = Some(RedactionSnapshot {
            masks: self.redactions.clone(),
            look: self.redaction_look,
            scanned: self.redact.scanned,
        });
        self.redact.revision = self.redact.revision.wrapping_add(1);
    }

    pub(crate) fn undo_redaction_edit(&mut self) {
        if let Some(previous) = self.redact.previous.take() {
            self.redactions = previous.masks;
            self.redaction_look = previous.look;
            self.redact.scanned = previous.scanned;
            self.redact.selected = None;
            self.redact.selected_group = None;
            self.redact.notice = None;
            self.redact.revision = self.redact.revision.wrapping_add(1);
        }
    }

    /// Replace the masks a finished scan covers. Only the scanned detectors'
    /// masks are replaced: manual masks and detectors the user did not run are
    /// left alone, and the whole change is one undo step.
    pub(crate) fn apply_scan_result(&mut self, targets: ScanTargets, masks: Vec<RedactionMask>) {
        if masks.is_empty()
            && !self.redactions.iter().any(|mask| match mask.kind {
                RedactionKind::Face => targets.faces,
                RedactionKind::Text => targets.text,
                RedactionKind::Manual => false,
            })
        {
            return;
        }
        self.record_redaction_edit();
        self.redactions.retain(|mask| match mask.kind {
            RedactionKind::Face => !targets.faces,
            RedactionKind::Text => !targets.text,
            RedactionKind::Manual => true,
        });
        self.redactions.extend(masks);
        self.redact.selected = None;
        self.redact.selected_group = None;
    }

    /// Trim every mask in a group to one edge, dropping the masks the edge
    /// leaves with no coverage. The caller records one undo step for the whole
    /// drag before the first boundary moves.
    pub(crate) fn trim_redaction_group(
        &mut self,
        masks: &[usize],
        edge: MaskEdge,
        source_t: f64,
        min_length: f64,
    ) -> bool {
        let mut changed = false;
        let mut remove = Vec::new();
        for &index in masks {
            let Some(mask) = self.redactions.get(index) else {
                continue;
            };
            // The new boundary lying at or past the mask's far edge leaves no
            // coverage, so the mask is removed instead of being clamped to the
            // one frame `trim_redaction_mask` keeps for a mask the drag does
            // not leave.
            let outside = match edge {
                MaskEdge::Start => mask
                    .spans
                    .last()
                    .is_some_and(|span| source_t >= span.end - 1e-9),
                MaskEdge::End => mask
                    .spans
                    .first()
                    .is_some_and(|span| source_t <= span.start + 1e-9),
            };
            let trimmed = if outside {
                None
            } else {
                trim_redaction_mask(mask, edge, source_t, min_length)
            };
            if outside {
                remove.push(index);
                continue;
            }
            if let Some(spans) = trimmed {
                self.redactions[index].spans = spans;
                changed = true;
            }
        }
        if !remove.is_empty() {
            remove.sort_unstable();
            remove.dedup();
            for index in remove.into_iter().rev() {
                if index < self.redactions.len() {
                    self.redactions.remove(index);
                }
            }
            changed = true;
        }
        if changed {
            self.redact.notice = None;
        }
        changed
    }

    /// Remove every mask in a group. The caller records one undo step.
    pub(crate) fn delete_redaction_group(&mut self, masks: &[usize]) -> bool {
        let mut indices: Vec<usize> = masks
            .iter()
            .copied()
            .filter(|&index| index < self.redactions.len())
            .collect();
        indices.sort_unstable();
        indices.dedup();
        if indices.is_empty() {
            return false;
        }
        for index in indices.into_iter().rev() {
            self.redactions.remove(index);
        }
        self.redact.notice = None;
        true
    }

    pub(crate) fn active_redaction_segment(&self) -> Option<(f64, f64)> {
        self.placed_segment_slots()
            .into_iter()
            .find_map(|(i, at, start, end)| {
                (self.playhead_seconds >= at
                    && self.playhead_seconds < at + (end - start) / self.segment_speed(i))
                .then_some((start, end))
            })
    }

    /// Replace a hand-drawn mask's rectangle as one undo step. Scanned masks
    /// track moving objects span by span, so only a Manual mask is resized this
    /// way. Returns whether the rectangle changed.
    pub(crate) fn resize_manual_redaction(&mut self, index: usize, rect: RedactionRect) -> bool {
        if !rect.is_valid() {
            return false;
        }
        let Some(span) = self
            .redactions
            .get(index)
            .filter(|mask| mask.kind == RedactionKind::Manual)
            .and_then(|mask| mask.spans.first())
        else {
            return false;
        };
        if span.rect == rect {
            return false;
        }
        self.record_redaction_edit();
        if let Some(mask) = self.redactions.get_mut(index) {
            if let Some(span) = mask.spans.first_mut() {
                span.rect = rect;
            }
        }
        self.redact.notice = None;
        true
    }

    pub(crate) fn has_active_redactions(&self) -> bool {
        if self.redactions.is_empty() {
            return false;
        }
        self.ordered_kept_segments()
            .into_iter()
            .any(|(start, end)| {
                self.redactions
                    .iter()
                    .any(|mask| mask.intersects(start, end))
            })
    }

    pub(crate) fn validate_redactions(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.redactions.iter().all(RedactionMask::is_valid),
            "{}",
            crate::i18n::t("Invalid redaction mask. Remove or replace it before exporting.")
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::redaction::*;

    fn state() -> crate::recording::editor::model::VideoEditState {
        crate::recording::editor::model::VideoEditState::new(
            crate::recording::editor::model::VideoMetadata {
                path: std::path::PathBuf::from("/tmp/apexshot-redaction-unit.mp4"),
                duration_seconds: 10.0,
                width: 640,
                height: 480,
                file_size_bytes: 1,
                has_audio: false,
                frame_rate: 30.0,
            },
        )
    }

    fn rect() -> RedactionRect {
        RedactionRect {
            left: 0.25,
            top: 0.25,
            right: 0.75,
            bottom: 0.75,
        }
    }

    fn mask(kind: RedactionKind, start: f64, end: f64) -> RedactionMask {
        RedactionMask {
            kind,
            spans: vec![RedactionSpan {
                start,
                end,
                rect: rect(),
            }],
        }
    }

    const FRAME: f64 = 1.0 / 30.0;

    fn spans(mask: &RedactionMask) -> Vec<(f64, f64)> {
        mask.spans
            .iter()
            .map(|span| (span.start, span.end))
            .collect()
    }

    #[test]
    fn apply_scan_result_replaces_only_the_scanned_kinds() {
        let mut state = state();
        state.redactions = vec![
            mask(RedactionKind::Face, 0.0, 1.0),
            mask(RedactionKind::Text, 1.0, 2.0),
            mask(RedactionKind::Manual, 2.0, 3.0),
        ];

        state.apply_scan_result(
            ScanTargets {
                faces: true,
                text: false,
            },
            vec![mask(RedactionKind::Face, 4.0, 5.0)],
        );

        let kinds: Vec<_> = state.redactions.iter().map(|mask| mask.kind).collect();
        assert_eq!(
            kinds,
            [
                RedactionKind::Text,
                RedactionKind::Manual,
                RedactionKind::Face
            ]
        );
        assert_eq!(state.redactions[2].spans[0].start, 4.0);

        state.undo_redaction_edit();
        let restored: Vec<_> = state.redactions.iter().map(|mask| mask.kind).collect();
        assert_eq!(
            restored,
            [
                RedactionKind::Face,
                RedactionKind::Text,
                RedactionKind::Manual
            ]
        );
    }

    #[test]
    fn apply_scan_result_can_replace_both_automatic_kinds() {
        let mut state = state();
        state.redactions = vec![
            mask(RedactionKind::Face, 0.0, 1.0),
            mask(RedactionKind::Text, 1.0, 2.0),
            mask(RedactionKind::Manual, 2.0, 3.0),
        ];

        state.apply_scan_result(
            ScanTargets {
                faces: true,
                text: true,
            },
            vec![mask(RedactionKind::Text, 5.0, 6.0)],
        );

        let kinds: Vec<_> = state.redactions.iter().map(|mask| mask.kind).collect();
        assert_eq!(kinds, [RedactionKind::Manual, RedactionKind::Text]);
        assert_eq!(state.redact.selected, None);
    }

    #[test]
    fn undo_restores_the_scanned_record() {
        let mut state = state();
        state.redact.scanned.faces = true;
        state.record_redaction_edit();
        state.redact.scanned.text = true;

        state.undo_redaction_edit();

        assert_eq!(
            state.redact.scanned,
            ScanTargets {
                faces: true,
                text: false,
            }
        );
    }

    #[test]
    fn undo_restores_the_look_captured_with_the_edit() {
        let mut state = state();
        state.redaction_look = RedactionLook {
            style: RedactionStyle::Blur,
            strength: 0.8,
        };
        state.record_redaction_edit();
        state.redaction_look = RedactionLook {
            style: RedactionStyle::Solid,
            strength: 1.0,
        };

        state.undo_redaction_edit();

        assert_eq!(
            state.redaction_look,
            RedactionLook {
                style: RedactionStyle::Blur,
                strength: 0.8,
            }
        );
    }

    #[test]
    fn trimming_a_group_removes_masks_with_no_coverage() {
        let mut state = state();
        state.redactions = vec![
            mask(RedactionKind::Face, 1.0, 2.0),
            mask(RedactionKind::Face, 2.1, 3.0),
            mask(RedactionKind::Text, 10.0, 11.0),
        ];
        state.record_redaction_edit();

        assert!(state.trim_redaction_group(&[0, 1], MaskEdge::Start, 2.5, FRAME));

        // The first mask ends before the new start and is gone; the second
        // keeps only its covered tail. The mask outside the group is intact.
        assert_eq!(state.redactions.len(), 2);
        assert_eq!(spans(&state.redactions[0]), [(2.5, 3.0)]);
        assert_eq!(spans(&state.redactions[1]), [(10.0, 11.0)]);

        state.undo_redaction_edit();
        assert_eq!(state.redactions.len(), 3);
    }

    #[test]
    fn deleting_a_group_is_one_undo_step() {
        let mut state = state();
        state.redactions = vec![
            mask(RedactionKind::Face, 0.0, 1.0),
            mask(RedactionKind::Text, 1.0, 2.0),
            mask(RedactionKind::Manual, 2.0, 3.0),
        ];
        state.record_redaction_edit();

        assert!(state.delete_redaction_group(&[0, 2]));
        assert_eq!(state.redactions.len(), 1);
        assert_eq!(state.redactions[0].kind, RedactionKind::Text);

        state.undo_redaction_edit();
        assert_eq!(state.redactions.len(), 3);
    }
}
