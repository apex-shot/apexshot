//! The source strip always addresses the original MP4. The edit and camera
//! lanes address composition seconds. Only the latter drive playback.
use super::{Clip, VideoEditState};
use crate::recording::editor::model::playhead_for_replay;
use rune::{PlayerState, Tx};

pub(super) fn source_index(m: &VideoEditState, at: f64) -> usize {
    m.cuts.partition_point(|cut| *cut <= at)
}

/// The Rune edit lane is magnetic: moving, removing or retiming a clip
/// closes the space around it. The exporter orders by placement, not index.
pub(super) fn pack(m: &mut VideoEditState) {
    let bounds = m.segment_boundaries();
    let mut start = 0.0;
    for &i in &m.segment_order {
        m.segment_starts[i] = start;
        if m.segments_kept[i] {
            start += (bounds[i].1 - bounds[i].0) / m.segment_speed(i);
        }
    }
    m.timeline_offset_seconds = 0.0;
    m.composition_changed();
}

pub(super) fn set_kept(m: &mut VideoEditState, i: usize, keep: bool) {
    if m.segments_kept[i] == keep || (!keep && m.segments_kept.iter().filter(|&&v| v).count() == 1)
    {
        return;
    }
    m.toggle_segment(i);
    pack(m);
}

fn reposition(m: &mut VideoEditState, from: usize, to: usize) {
    let position = |i| m.segment_order.iter().position(|&idx| idx == i);
    if let (Some(a), Some(b)) = (position(from), position(to)) {
        if a != b {
            m.move_segment(a, b);
            pack(m);
        }
    }
}

fn bounds(m: &VideoEditState, i: usize) -> (f64, f64) {
    let start = if i == 0 {
        m.trim_start_seconds
    } else {
        m.cuts[i - 1]
    };
    (start, m.cuts.get(i).copied().unwrap_or(m.trim_end_seconds))
}

fn composition_time(m: &VideoEditState, source: f64) -> f64 {
    let i = source_index(m, source);
    let (a, b) = bounds(m, i);
    let offset = if m.segments_kept[i] {
        (source.clamp(a, b) - a) / m.segment_speed(i)
    } else {
        0.0
    };
    m.segment_start(i) + offset
}

impl Clip {
    pub(super) fn pause(&mut self) {
        self.playing = None;
        self.player.pause();
        self.sound.stop();
    }

    pub(super) fn sync_audio(&self) {
        let i = self
            .playing
            .unwrap_or_else(|| source_index(&self.model, self.source_time));
        let muted = self.model.is_muted() || self.model.segment_is_muted(i) || self.mixes_sound();
        if self.player.muted() != muted {
            self.player.set_muted(muted);
        }
    }

    pub(super) fn seek(&mut self, source: f64) {
        self.pause();
        self.source_time = source.clamp(0.0, self.model.metadata.duration_seconds);
        self.model.playhead_seconds = composition_time(&self.model, self.source_time);
        self.sync_audio();
        self.reseek();
        self.reveal_playhead();
    }

    /// Put the player on the frame at `source_time`.
    pub(super) fn reseek(&mut self) {
        self.player.seek(self.source_time + self.media_start);
    }

    /// Source time of the picture on screen.
    pub(super) fn shown_time(&self) -> Option<f64> {
        self.player
            .presented_time()
            .map(|time| time - self.media_start)
    }

    pub(super) fn seek_edit(&mut self, at: f64) {
        if let Some((time, source)) = self
            .model
            .playback_position(at.clamp(0.0, self.model.content_end_seconds()))
        {
            self.seek(source);
            self.model.playhead_seconds = time;
            self.reveal_playhead();
        }
    }

    pub(super) fn select_source(&mut self, at: f64) {
        self.model.selected_segment = Some(source_index(&self.model, at));
        self.model.selected_zoom = None;
        self.seek(at);
    }

    pub(super) fn split(&mut self) {
        self.pause();
        let count = self.model.cuts.len();
        self.model.add_cut(self.source_time);
        if count != self.model.cuts.len() {
            self.model.selected_segment = Some(source_index(&self.model, self.source_time));
            pack(&mut self.model);
        }
    }

    pub(super) fn keep(&mut self, keep: bool) {
        let Some(i) = self.model.selected_segment else {
            return;
        };
        set_kept(&mut self.model, i, keep);
        // Leave the excluded clip selected so the same button can restore it.
        self.seek(bounds(&self.model, i).0);
    }

    pub(super) fn reorder(&mut self, from: usize, to: usize) {
        reposition(&mut self.model, from, to);
        self.model.selected_segment = Some(from);
        self.seek(bounds(&self.model, from).0);
    }

    pub(super) fn speed(&mut self, rate: f64) {
        self.model.set_selected_clip_speed(rate);
        pack(&mut self.model);
        self.seek(self.source_time);
    }

    pub(super) fn toggle(&mut self, tx: &mut Tx) {
        if self.playing.is_some() {
            self.pause();
            return;
        }
        self.model.set_add_zoom_tool(false);
        let replay = playhead_for_replay(
            self.model.playhead_seconds,
            self.model.content_end_seconds(),
        );
        if let Some((time, source)) = self.model.playback_position(replay) {
            self.play_segment(source_index(&self.model, source), source);
            self.model.playhead_seconds = time;
            tx.request_poll();
        }
    }

    fn play_segment(&mut self, i: usize, source: f64) {
        self.playing = Some(i);
        self.source_time = source;
        self.model.playhead_seconds = composition_time(&self.model, source);
        self.sync_audio();
        let speed = self.model.segment_speed(i) as f32;
        if self.player.rate() != speed {
            self.player.set_rate(speed);
        }
        self.player.seek(source + self.media_start);
        self.player.play();
    }

    pub(super) fn tick(&mut self) {
        let Some(i) = self.playing else { return };
        if matches!(self.player.state(), PlayerState::Failed(_)) {
            self.playing = None;
            return;
        }
        if self.player.is_seeking() {
            return;
        }
        let (start, end) = bounds(&self.model, i);
        let at = self.player.time() - self.media_start;
        let ended = matches!(self.player.state(), PlayerState::Ended);
        if !ended && at < end {
            self.source_time = at.max(start);
            self.model.playhead_seconds = composition_time(&self.model, self.source_time);
            self.reveal_playhead();
            return;
        }
        let next = self
            .model
            .segment_order
            .iter()
            .copied()
            .skip_while(|&id| id != i)
            .skip(1)
            .find(|&id| self.model.segments_kept[id]);
        if let Some(j) = next {
            let (a, b) = bounds(&self.model, j);
            if !ended
                && a == end
                && at < b
                && self.model.segment_speed(i) == self.model.segment_speed(j)
            {
                // Adjacent cuts with identical rates do not need a decoder flush.
                self.playing = Some(j);
                self.source_time = at;
                self.model.playhead_seconds = composition_time(&self.model, at);
                self.sync_audio();
            } else {
                self.play_segment(j, a);
            }
        } else {
            self.seek_edit(self.model.content_end_seconds());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::editor::VideoMetadata;

    fn recording() -> VideoEditState {
        let mut m = VideoEditState::new(VideoMetadata {
            path: "rune-sequence-test.mp4".into(),
            width: 1280,
            height: 720,
            duration_seconds: 10.0,
            frame_rate: 30.0,
            file_size_bytes: 0,
            has_audio: true,
        });
        m.add_cut(2.0);
        m.add_cut(6.0);
        m
    }

    #[test]
    fn reordered_retimed_edits_match_export_and_seek() {
        let mut m = recording();
        m.selected_segment = Some(2);
        m.set_selected_clip_speed(2.0);
        m.set_selected_clip_muted(true);
        reposition(&mut m, 2, 0);
        set_kept(&mut m, 1, false);
        assert_eq!(
            m.ordered_placed_segments(),
            vec![(0.0, 6.0, 10.0), (2.0, 0.0, 2.0)]
        );
        assert_eq!(m.playback_position(1.0), Some((1.0, 8.0)));
        assert_eq!(composition_time(&m, 8.0), 1.0);
        assert_eq!(m.playback_position(2.0), Some((2.0, 0.0)));
        assert!(m.muted_for_source(6.0));
        assert!(!m.muted_for_source(0.0));
        set_kept(&mut m, 1, true);
        assert_eq!(m.content_end_seconds(), 8.0);
        assert!(!m.has_segment_gaps());
    }

    #[test]
    fn removing_a_middle_clip_preserves_a_way_to_restore_it() {
        let mut m = recording();
        set_kept(&mut m, 1, false);
        assert_eq!(composition_time(&m, 4.0), 2.0);
        assert_eq!(m.playback_position(2.0), Some((2.0, 6.0)));
        set_kept(&mut m, 0, false);
        set_kept(&mut m, 2, false);
        assert_eq!(m.ordered_kept_segments(), vec![(6.0, 10.0)]);
        set_kept(&mut m, 1, true);
        assert_eq!(m.playback_position(0.0), Some((0.0, 2.0)));
    }
}
