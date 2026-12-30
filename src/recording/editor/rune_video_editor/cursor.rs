//! Cursor art and motion come from the same recording sidecar as export.
//! Only the small area around a sprite or active click is rasterized.
use super::raster;
use super::{
    theme::Theme,
    view::{choices, percent, slider},
    widgets as w, Clip, Editor, VideoEditState,
};
use crate::recording::editor::{
    cursor_sprite,
    model::{
        press_cursor_scale, source_to_zoomed_point, ClickEffect, CursorMotionStyle, CursorSettings,
        CursorTheme,
    },
    sidecar::CursorMotion,
};
use gtk4::cairo::Context;
use rune::{col, el, row, Cursor, El, Pixels, SurfaceFit, Tx};

pub(super) fn available(m: &VideoEditState) -> bool {
    m.sidecar
        .as_ref()
        .is_some_and(|s| s.can_render_cursor_overlay())
}

pub(super) fn thumbnails(m: &VideoEditState) -> Vec<(CursorTheme, Pixels)> {
    if !available(m) {
        return Vec::new();
    }
    CursorTheme::ALL
        .into_iter()
        .filter_map(|theme| {
            let settings = CursorSettings {
                theme,
                size: 2.5,
                ..Default::default()
            };
            let pixels = raster(128, 76, |cr| {
                cursor_sprite::draw_centered(cr, 128.0, 76.0, settings, 1.0)
            })?;
            Some((theme, pixels))
        })
        .collect()
}

fn tile(
    point: (f64, f64),
    radius: f64,
    size: (f64, f64),
    paint: impl FnOnce(&Context),
) -> Option<El> {
    let (x, y) = point;
    let left = (x - radius).floor().max(0.0);
    let top = (y - radius).floor().max(0.0);
    let width = ((x + radius).ceil().min(size.0) - left).ceil() as u32;
    let height = ((y + radius).ceil().min(size.1) - top).ceil() as u32;
    if width == 0 || height == 0 {
        return None;
    }
    let pixels = raster(width, height, |cr| {
        cr.translate(x - left, y - top);
        paint(cr);
    })?;
    Some(
        el().absolute(left as f32, top as f32)
            .size(width as f32, height as f32)
            .pixels_fit(&pixels, SurfaceFit::Stretch)
            .inert(),
    )
}

pub(super) fn overlay(c: &Clip, view: (f64, f64, f64, f64), width: f32, height: f32) -> Vec<El> {
    let m = &c.model;
    let mut layers = Vec::new();
    let Some(sidecar) = m.sidecar.as_ref().filter(|s| s.can_render_cursor_overlay()) else {
        return layers;
    };
    let time = c.source_time;
    let alpha = m.cursor_hide_alpha_for_source(time);
    if alpha <= 0.0 || width < 1.0 || height < 1.0 {
        return layers;
    }
    let mut cursor = m.cursor.clamped();
    let motion = CursorMotion {
        smooth: cursor.smooth,
        hide_idle: cursor.hide_idle,
        idle_ms: cursor.idle_ms,
        speed: cursor.speed,
        rotation_mode: cursor.rotation_mode,
        rotation_ratio: cursor.rotate_on_x_movement_ratio,
        base_rotation_deg: cursor.base_rotation_deg,
    };
    let (sw, sh) = (m.metadata.width as f64, m.metadata.height as f64);
    let Some(mut frame) = sidecar.presented_in_video_at(time, motion, sw, sh) else {
        return layers;
    };
    frame.alpha *= alpha;
    if frame.alpha <= 0.0 {
        return layers;
    }
    let size = (width as f64, height as f64);
    let point = |x, y| source_to_zoomed_point(x, y, view, size.0, size.1);
    let unit = cursor_sprite::video_overlay_scale(size.0, size.1);
    let reference = sw * size.0 / view.2.max(1.0);
    cursor.size = cursor_sprite::overlay_scale(cursor.size, sw / view.2.max(1.0));
    if cursor.click_effect != ClickEffect::None {
        for (x, y, progress) in
            sidecar.click_ripples_in_video_at(time, cursor.click_window_seconds(), sw, sh)
        {
            // Native video surfaces use the overlay-only ring. Export can
            // sample the actual footage for the refracted ripple.
            let radius = match cursor.click_effect {
                ClickEffect::Ripple => reference * 0.25,
                ClickEffect::Circle => reference * 0.032,
                _ => 48.0 * cursor.size * cursor.click_scale * unit,
            };
            layers.extend(tile(point(x, y), radius + 3.0, size, |cr| {
                cr.scale(unit, unit);
                cursor_sprite::draw_click(
                    cr,
                    0.0,
                    0.0,
                    progress,
                    cursor,
                    frame.alpha,
                    reference / unit,
                );
            }));
        }
    }
    let capture = sidecar.cursor_capture(&m.metadata.path, &frame);
    layers.extend(tile(
        point(frame.x, frame.y),
        80.0 * unit * cursor.size + 4.0,
        size,
        |cr| {
            cr.scale(unit, unit);
            cursor_sprite::draw_recorded(
                cr,
                0.0,
                0.0,
                1.0,
                press_cursor_scale(sidecar, time),
                &frame,
                capture.as_ref(),
                cursor,
                frame.alpha,
            );
        },
    ));
    layers
}

pub(super) fn panel(c: &Clip, t: &Theme) -> El {
    let settings = c.model.cursor;
    let mut style = w::section("cursor-style", t).gap(6.0).child(
        w::toggle_button("pointer-visible", "Show pointer", !settings.hidden, t).on_press(
            |s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    c.model.cursor.hidden = !c.model.cursor.hidden;
                }
            },
        ),
    );
    if settings.hidden {
        return style;
    }
    for group in c.cursor_tiles.chunks(3) {
        let mut line = row().w_full().gap(6.0);
        for (theme, pixels) in group {
            let theme = *theme;
            let active = settings.theme == theme;
            line = line.child(
                el().key(format!("cursor-{}", theme.as_str()))
                    .role("button")
                    .label(theme.label())
                    .help(theme.label())
                    .checked(active)
                    .focusable(true)
                    .w(73.0)
                    .h(44.0)
                    .radius(7.0)
                    .fill(t.hover)
                    .hover(t.press)
                    .border(if active { 2.0 } else { 0.0 }, t.accent)
                    .cursor(Cursor::Pointer)
                    .pixels_fit(pixels, SurfaceFit::Fit)
                    .on_press(move |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.model.cursor.theme = theme;
                        }
                    }),
            );
        }
        style = style.child(line);
    }
    style = style
        .child(slider(
            "cursor-size",
            "Size",
            settings.size,
            (0.5, 3.0),
            format!("{:.2}×", settings.size),
            t,
            |c, v| c.model.cursor.size = v,
        ))
        .child(percent("shadow", "Shadow", settings.shadow, t, |c, v| {
            c.model.cursor.shadow = v
        }))
        .child(w::property_row(
            "Shape",
            choices(
                "cursor-shape",
                &[("Recorded", false), ("Arrow", true)],
                settings.always_use_default,
                |c, v| c.model.cursor.always_use_default = v,
                t,
            ),
            t,
        ));
    let motion = w::section("cursor-motion", t)
        .gap(6.0)
        .child(w::section_header("Movement", t))
        .child(w::property_row(
            "Style",
            choices(
                "motion-preset",
                &[
                    ("Focused", Some(CursorMotionStyle::Focused)),
                    ("Smooth", Some(CursorMotionStyle::Smooth)),
                ],
                settings.matching_motion_preset(),
                |c, v| {
                    if let Some(preset) = v {
                        c.model.cursor.apply_motion_preset(preset);
                    }
                },
                t,
            ),
            t,
        ))
        .child(w::property_row(
            "Idle",
            choices(
                "cursor-idle",
                &[("Show", false), ("Hide", true)],
                settings.hide_idle,
                |c, v| c.model.cursor.hide_idle = v,
                t,
            ),
            t,
        ))
        .child(slider(
            "cursor-speed",
            "Speed",
            settings.speed,
            (0.25, 3.0),
            format!("{:.2}×", settings.speed),
            t,
            |c, v| c.model.cursor.speed = v,
        ))
        .child(percent(
            "cursor-smooth",
            "Smooth",
            settings.smooth,
            t,
            |c, v| c.model.cursor.smooth = v,
        ))
        .child(percent(
            "cursor-tilt",
            "Tilt",
            settings.rotate_on_x_movement_ratio,
            t,
            |c, v| c.model.cursor.rotate_on_x_movement_ratio = v,
        ));
    let mut effects = w::section("clicks", t)
        .gap(6.0)
        .child(w::section_header("Click effect", t))
        .child(choices(
            "click-primary",
            &[
                ("Off", ClickEffect::None),
                ("Ripple", ClickEffect::Ripple),
                ("Circle", ClickEffect::Circle),
                ("Spotlight", ClickEffect::Spotlight),
                ("Echo", ClickEffect::Echo),
            ],
            settings.click_effect,
            |c, v| c.model.cursor.click_effect = v,
            t,
        ));
    if matches!(
        settings.click_effect,
        ClickEffect::Spotlight | ClickEffect::Echo
    ) {
        effects = effects
            .child(percent(
                "click-opacity",
                "Opacity",
                settings.click_opacity,
                t,
                |c, v| c.model.cursor.click_opacity = v,
            ))
            .child(slider(
                "click-size",
                "Size",
                settings.click_scale,
                (0.5, 2.),
                format!("{:.2}×", settings.click_scale),
                t,
                |c, v| c.model.cursor.click_scale = v,
            ))
            .child(slider(
                "click-duration",
                "Duration",
                settings.click_duration_ms as f64,
                (200., 1200.),
                format!("{} ms", settings.click_duration_ms),
                t,
                |c, v| c.model.cursor.click_duration_ms = v.round() as u32,
            ));
    }
    col()
        .w_full()
        .gap(12.0)
        .child(style)
        .child(w::group_divider(t))
        .child(motion)
        .child(w::group_divider(t))
        .child(effects)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offscreen_tiles_do_not_allocate_a_surface() {
        assert!(tile((-60., 12.), 30., (1280., 720.), |_| panic!("outside")).is_none());
        assert!(tile((1400., 12.), 30., (1280., 720.), |_| panic!("outside")).is_none());
    }
}
