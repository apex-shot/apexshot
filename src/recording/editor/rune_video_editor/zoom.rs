//! Camera zooms on the picture and on the clipboard.
//!
//! Only the pass that runs on a new recording makes zooms that follow the
//! pointer. Whatever the user adds is a fixed zoom, aimed on the picture.

use super::{view::Tool, Clip, Editor, VideoEditState};
use crate::recording::editor::model::ZoomMode;
use rune::{el, Color, Cursor, El, Tx};

/// A copy is a zoom the user added, so it is fixed.
pub(super) fn duplicate(m: &mut VideoEditState, index: usize, start: f64) -> bool {
    let Some(copy) = m.duplicate_zoom_clip(index, start) else {
        return false;
    };
    m.zoom_clips[copy].mode = ZoomMode::Manual;
    true
}

/// A paste lands once per copy, so the copy is fixed here. A cut keeps its
/// mode: pasting it only moves the zoom.
pub(super) fn copy(m: &mut VideoEditState, index: usize) {
    if m.copy_zoom_clip(index) {
        if let Some(clip) = &mut m.clipboard {
            clip.mode = ZoomMode::Manual;
        }
    }
}

/// The selected fixed zoom while the picture stands still to aim it, as its
/// scale and focus.
pub(super) fn aiming(c: &Clip) -> Option<(f64, (f64, f64))> {
    let m = &c.model;
    if c.playing.is_some()
        || c.tool == Tool::Redact
        || m.redact.selected.is_some()
        || m.add_zoom_tool
        || m.zoom_locked
    {
        return None;
    }
    m.selected_zoom_clip()
        .filter(|z| z.mode == ZoomMode::Manual)
        .map(|z| (z.scale, z.center))
}

/// The part of `view` a zoom of `scale` aimed at `center` shows, in the
/// picture's own units.
fn focus_box(
    scale: f64,
    center: (f64, f64),
    view: (f64, f64, f64, f64),
    size: (f32, f32),
) -> (f32, f32, f32, f32) {
    let (x, y, w, h) = view;
    let scale = scale.max(1.0) as f32;
    let (bw, bh) = (size.0 / scale, size.1 / scale);
    let left = ((center.0 - x) / w.max(1.0)) as f32 * size.0 - bw / 2.0;
    let top = ((center.1 - y) / h.max(1.0)) as f32 * size.1 - bh / 2.0;
    (
        left.clamp(0.0, (size.0 - bw).max(0.0)),
        top.clamp(0.0, (size.1 - bh).max(0.0)),
        bw,
        bh,
    )
}

/// The box over the picture: the selected zoom being aimed, or where the armed
/// Add zoom tool would put one.
pub(super) fn outline(c: &Clip, view: (f64, f64, f64, f64), w: f32, h: f32) -> Option<El> {
    let (scale, center) = if c.model.add_zoom_tool {
        let (fx, fy) = c.aim_hover?;
        let (x, y, cw, ch) = view;
        (
            c.model.add_zoom_tool_scale(),
            (x + f64::from(fx) * cw, y + f64::from(fy) * ch),
        )
    } else {
        aiming(c)?
    };
    let (x, y, bw, bh) = focus_box(scale, center, view, (w, h));
    Some(
        el().key("zoom-focus")
            .absolute(x, y)
            .size(bw, bh)
            .radius(2.0)
            .fill(Color::srgb(0xff7a1f).alpha(0.22))
            .border(2.0, Color::srgb(0xff9e33))
            .inert(),
    )
}

/// The point of `view` under a pointer at `(x, y)` of a `w` by `h` picture.
fn source_point(view: (f64, f64, f64, f64), x: f32, y: f32, w: f32, h: f32) -> (f64, f64) {
    let (vx, vy, vw, vh) = view;
    (
        vx + f64::from((x / w).clamp(0.0, 1.0)) * vw,
        vy + f64::from((y / h).clamp(0.0, 1.0)) * vh,
    )
}

/// What a press on the picture does for zooms. `view` is the source rectangle
/// the picture shows.
pub(super) fn gestures(viewport: El, c: &Clip, view: (f64, f64, f64, f64)) -> El {
    if c.model.add_zoom_tool {
        return viewport
            .cursor(Cursor::Crosshair)
            .on_pointer_move_local(|s: &mut Editor, p, _: &mut Tx| {
                if let Some(c) = s.clip.as_mut().filter(|_| p.w > 0.0 && p.h > 0.0) {
                    c.aim_hover = Some(((p.x / p.w).clamp(0.0, 1.0), (p.y / p.h).clamp(0.0, 1.0)));
                }
            })
            .on_hover_change(|s: &mut Editor, over, _: &mut Tx| {
                if let Some(c) = s.clip.as_mut().filter(|_| !over) {
                    c.aim_hover = None;
                }
            })
            .on_drag(move |s: &mut Editor, d, _: &mut Tx| {
                if d.phase != rune::Phase::Down || d.w <= 0.0 || d.h <= 0.0 {
                    return;
                }
                let Some(c) = &mut s.clip else { return };
                let target = source_point(view, d.x, d.y, d.w, d.h);
                if c.model.place_manual_zoom_at_playhead(target).is_some() {
                    s.status.clear();
                } else {
                    s.status = "Move the playhead to leave room for the zoom".into();
                }
                c.model.set_add_zoom_tool(false);
                c.aim_hover = None;
            });
    }
    if aiming(c).is_none() {
        return viewport;
    }
    viewport
        .cursor(Cursor::Crosshair)
        .on_drag(move |s: &mut Editor, d, _: &mut Tx| {
            if d.w <= 0.0 || d.h <= 0.0 {
                return;
            }
            if let Some(c) = &mut s.clip {
                c.model
                    .set_selected_zoom_center(source_point(view, d.x, d.y, d.w, d.h));
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recording::editor::model::VideoMetadata;
    use rune::{Cx, Env, Runtime};
    use std::sync::Arc;

    fn model(seconds: f64) -> VideoEditState {
        VideoEditState::new(VideoMetadata {
            path: "rune-zoom-test.mp4".into(),
            width: 1280,
            height: 720,
            duration_seconds: seconds,
            file_size_bytes: 0,
            frame_rate: 30.0,
            has_audio: false,
        })
    }

    #[test]
    fn copies_of_a_following_zoom_are_fixed() {
        let mut m = model(30.0);
        m.place_manual_zoom_at_playhead((640.0, 360.0)).unwrap();
        m.zoom_clips[0].mode = ZoomMode::Auto;
        let modes = |m: &VideoEditState| m.zoom_clips.iter().map(|z| z.mode).collect::<Vec<_>>();

        assert!(duplicate(&mut m, 0, 4.0));
        copy(&mut m, 0);
        m.paste_clipboard_at(8.0).unwrap();
        assert_eq!(
            modes(&m),
            [ZoomMode::Auto, ZoomMode::Manual, ZoomMode::Manual]
        );

        // Cut and paste only moves the following zoom.
        m.cut_zoom_clip(0);
        m.paste_clipboard_at(12.0).unwrap();
        assert_eq!(
            modes(&m),
            [ZoomMode::Manual, ZoomMode::Manual, ZoomMode::Auto]
        );
        assert!(!m.is_pasting_clip());
    }

    /// The picture alone: the editor's preview needs a decoding player.
    fn picture(s: &Editor, _: &mut Cx<Editor>) -> El {
        let c = s.clip.as_ref().unwrap();
        let view = c.model.crop_or_full();
        let viewport = el()
            .key("picture")
            .size(640.0, 360.0)
            .children(outline(c, view, 640.0, 360.0));
        gestures(viewport, c, view)
    }

    #[test]
    fn a_fixed_zoom_is_placed_and_aimed_on_the_picture() {
        fn step(rt: &mut Runtime<Editor>, time: f64) {
            rt.invalidate();
            rt.frame(time);
        }
        let state = Editor {
            clip: Some(Clip::new(model(6.0), Arc::new(|| {}))),
            ..Default::default()
        };
        let mut rt = Runtime::new(state, picture, (800.0, 600.0), Env::new(true, 1.0));
        rt.frame(0.0);
        rt.state
            .clip
            .as_mut()
            .unwrap()
            .model
            .set_add_zoom_tool(true);
        step(&mut rt, 0.016);
        let (x, y) = rt.find("picture").expect("picture");
        rt.pointer_move(x, y);
        step(&mut rt, 0.032);
        assert!(rt.find("zoom-focus").is_some(), "armed tool shows its box");

        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        step(&mut rt, 0.048);
        let zoom = rt.state.clip.as_ref().unwrap().model.zoom_clips[0].clone();
        assert_eq!(zoom.mode, ZoomMode::Manual);
        assert!((zoom.center.0 - 640.0).abs() < 2.0 && (zoom.center.1 - 360.0).abs() < 2.0);

        step(&mut rt, 0.064);
        assert!(
            rt.find("zoom-focus").is_some(),
            "selected zoom shows its box"
        );
        rt.pointer_down(x, y);
        rt.pointer_move(x - 80.0, y - 40.0);
        step(&mut rt, 0.08);
        rt.pointer_up(x - 80.0, y - 40.0);
        step(&mut rt, 0.096);
        let aimed = rt.state.clip.as_ref().unwrap().model.zoom_clips[0].center;
        assert!(
            aimed.0 < zoom.center.0 && aimed.1 < zoom.center.1,
            "{aimed:?}"
        );

        // A following zoom is not aimed by hand.
        rt.state.clip.as_mut().unwrap().model.zoom_clips[0].mode = ZoomMode::Auto;
        step(&mut rt, 0.112);
        assert!(rt.find("zoom-focus").is_none());
    }

    #[test]
    fn the_focus_box_stays_on_the_picture() {
        let view = (0.0, 0.0, 1280.0, 720.0);
        let size = (640.0, 360.0);
        assert_eq!(
            focus_box(2.0, (640.0, 360.0), view, size),
            (160.0, 90.0, 320.0, 180.0)
        );
        assert_eq!(
            focus_box(2.0, (1280.0, 0.0), view, size),
            (320.0, 0.0, 320.0, 180.0)
        );
    }
}
