//! Cursor art and motion come from the same recording sidecar as export.
//! Only the small area around a sprite or active click is rasterized.
use super::raster;
use super::{
    theme::Theme,
    view::{choices, percent, slider},
    widgets as w, Clip, Editor, VideoEditState,
};
use crate::recording::editor::{
    click_effect::{
        ripple_bounce_at_ms, ripple_radius_px, RIPPLE_BAND_01, RIPPLE_PULL_01, RIPPLE_PULL_SIZE_01,
    },
    cursor_shake::DEFAULT_REMOVE_SHAKE_THRESHOLD,
    cursor_sprite,
    model::{
        press_cursor_scale, source_to_zoomed_point, ClickEffect, CursorMotionStyle,
        CursorRotationMode, CursorSettings, CursorTheme,
    },
    ripple_preview::preview_ripple_frame,
    sidecar::CursorMotion,
};
use gtk4::cairo::Context;
use rune::{col, el, row, Cursor, El, ElementShader, Pixels, ShaderSpec, SurfaceFit, Tx};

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

/// The ripple pulls the footage itself outward along a decaying ring, with
/// the same maths as the export. Parameters: source size, click count, calm
/// radius; band and strength; then each click's point, bounce and radius.
const RIPPLE_SHADER: &str = r#"
@fragment
fn fs_main(in: RuneShaderIn) -> @location(0) vec4<f32> {
    let size = vec2<f32>(rune_param(0u), rune_param(1u));
    let count = u32(rune_param(2u));
    let calm = rune_param(3u);
    let band = rune_param(4u);
    let strength = rune_param(5u);
    let at = in.uv * size;
    var pull = vec2<f32>(0.0);
    for (var i = 0u; i < count; i = i + 1u) {
        let b = 8u + i * 4u;
        let rel = at - vec2<f32>(rune_param(b), rune_param(b + 1u));
        let reach = length(rel);
        let radius = rune_param(b + 3u);
        if (reach == 0.0 || abs(reach - radius) > band * 3.0) {
            continue;
        }
        let off = (reach - radius) / band;
        var fade = 1.0;
        if (calm > 0.5) {
            fade = smoothstep(calm * 0.35, calm, reach);
        }
        pull = pull + rel / reach * (rune_param(b + 2u) * exp(-off * off * 4.0) * strength * fade);
    }
    let edge = 0.5 / size;
    return rune_sample(clamp((at - pull) / size, edge, vec2<f32>(1.0) - edge));
}
"#;

/// Warp the footage element, whose own coordinates are the source frame's. A
/// frame with a mask on it keeps the mask's shader instead, as the other
/// editor does.
pub(super) fn ripple(c: &Clip, footage: El) -> El {
    if c.masked_now() {
        return footage;
    }
    let width = f64::from(c.model.metadata.width.max(1));
    let height = f64::from(c.model.metadata.height.max(1));
    // The view only matters to the CPU sampler; the shader covers the source.
    let Some(frame) = preview_ripple_frame(&c.model, (0.0, 0.0, width, height), c.source_time)
    else {
        return footage;
    };
    let mut shader = ElementShader::new(&ShaderSpec::new(RIPPLE_SHADER))
        .uniform_vec4([
            width as f32,
            height as f32,
            frame.clicks.len() as f32,
            (width * RIPPLE_PULL_SIZE_01) as f32,
        ])
        .uniform_vec4([
            (width * RIPPLE_BAND_01) as f32,
            (width * RIPPLE_PULL_01) as f32,
            0.0,
            0.0,
        ]);
    for click in &frame.clicks {
        shader = shader.uniform_vec4([
            click.x as f32,
            click.y as f32,
            ripple_bounce_at_ms(click.age_ms) as f32,
            ripple_radius_px(click.age_ms, RIPPLE_PULL_SIZE_01, width) as f32,
        ]);
    }
    footage.shader(shader)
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
    // The ripple is a warp of the footage, drawn by `ripple` above.
    if !matches!(cursor.click_effect, ClickEffect::None | ClickEffect::Ripple) {
        for (x, y, progress) in
            sidecar.click_ripples_in_video_at(time, cursor.click_window_seconds(), sw, sh)
        {
            let radius = match cursor.click_effect {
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
    let mut style = w::panel_section("cursor-style", t).gap(6.0).child(
        w::toggle_button("pointer-visible", "Show pointer", !settings.hidden, t).on_press(
            |s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    c.model.cursor.hidden = !c.model.cursor.hidden;
                }
            },
        ),
    );
    if settings.hidden {
        return col()
            .w_full()
            .gap(12.0)
            .child(style)
            .child(w::group_divider(t))
            .child(super::audio::click_sound(c, t));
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
    let motion = w::panel_section("cursor-motion", t)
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
        .child(w::property_row(
            "Shake",
            choices(
                "cursor-shake",
                &[("Remove", true), ("Keep", false)],
                settings.remove_shake_threshold > 0.0,
                |c, v| {
                    c.model.cursor.remove_shake_threshold = if v {
                        DEFAULT_REMOVE_SHAKE_THRESHOLD
                    } else {
                        0.0
                    };
                },
                t,
            ),
            t,
        ));
    let rotation = w::panel_section("cursor-rotation", t)
        .gap(6.0)
        .child(w::section_header("Rotation", t))
        .child(choices(
            "rotation-mode",
            &[
                ("Tilt with motion", CursorRotationMode::Velocity),
                ("Point along movement", CursorRotationMode::Directional),
            ],
            settings.rotation_mode,
            |c, v| c.model.cursor.rotation_mode = v,
            t,
        ))
        .child(percent(
            "cursor-tilt",
            "Tilt",
            settings.rotate_on_x_movement_ratio,
            t,
            |c, v| c.model.cursor.rotate_on_x_movement_ratio = v,
        ))
        .child(slider(
            "cursor-angle",
            "Base angle",
            settings.base_rotation_deg,
            (-180., 180.),
            format!("{:.0}°", settings.base_rotation_deg),
            t,
            |c, v| c.model.cursor.base_rotation_deg = v.round(),
        ));
    let mut visibility = w::panel_section("cursor-visibility", t)
        .gap(6.0)
        .child(w::section_header("Visibility", t))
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
        ));
    if settings.hide_idle {
        visibility = visibility.child(slider(
            "cursor-idle-delay",
            "Idle delay",
            settings.idle_ms,
            (120., 5000.),
            format!("{:.1}s", settings.idle_ms / 1000.),
            t,
            |c, v| c.model.cursor.idle_ms = v.round(),
        ));
    }
    visibility = visibility.child(w::property_row(
        "Loop",
        choices(
            "cursor-loop",
            &[("Off", false), ("On", true)],
            settings.loop_position_before_end_ms.is_some(),
            // The studied panel turns the loop on one second before the end.
            |c, v| c.model.cursor.loop_position_before_end_ms = v.then_some(1000.0),
            t,
        ),
        t,
    ));
    if let Some(before) = settings.loop_position_before_end_ms {
        visibility = visibility.child(slider(
            "cursor-loop-delay",
            "Loop before",
            before,
            (1000., 4000.),
            format!("{:.1}s", before / 1000.),
            t,
            |c, v| c.model.cursor.loop_position_before_end_ms = Some(v.round()),
        ));
    }
    visibility = visibility.child(slider(
        "cursor-stop",
        "Stop at end",
        settings.stop_movement_in_last_part_ms,
        (0., 5000.),
        format!("{:.1}s", settings.stop_movement_in_last_part_ms / 1000.),
        t,
        |c, v| c.model.cursor.stop_movement_in_last_part_ms = v.round(),
    ));
    let mut effects = w::panel_section("clicks", t)
        .gap(6.0)
        .child(w::section_header("Click effect", t))
        .child(choices(
            "click-primary",
            &[
                ("Off", ClickEffect::None),
                ("Ripple", ClickEffect::Ripple),
                ("Circle", ClickEffect::Circle),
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
        .child(rotation)
        .child(w::group_divider(t))
        .child(visibility)
        .child(w::group_divider(t))
        .child(effects)
        .child(w::group_divider(t))
        .child(super::audio::click_sound(c, t))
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
