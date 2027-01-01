use super::{
    theme::{self, Theme},
    timeline, widgets as w, Clip, Editor,
};
use crate::capture::editor::rune_image_editor::{
    icons::{icon, Icon},
    modal,
};
use crate::recording::editor::{
    model::{float_crop_rect, VideoBackground, ZoomMode, MAX_CLIP_SPEED, MIN_CLIP_SPEED},
    window::tool_sidebar::{format_clip_length, format_clip_speed},
};
use rune::{col, el, row, Color, Cursor, Cx, El, PlayerState, SurfaceFit, Tx};

pub(super) fn workspace(s: &Editor, cx: &mut Cx<Editor>) -> El {
    cx.reduced_motion(true);
    let dark = s.forced_dark.unwrap_or_else(|| cx.system_dark());
    let t = &theme::theme(dark);
    let mut root = col()
        .key("video-editor")
        .w_full()
        .h_full()
        .fill(t.bg)
        .accepts_files(super::supported)
        .on_drop_files(|s: &mut Editor, paths, _: &mut Tx| {
            if let Some(path) = paths.iter().find(|p| super::supported(p)) {
                s.open_picked(path.clone());
            }
        });
    let header = row()
        .w_full()
        .h(56.0)
        .px(16.0)
        .items_center()
        .justify_between()
        .window_drag();
    let open = w::text_button("open", "Open MP4", t, s.clip.is_none())
        .disabled(s.loading.is_some() || s.export.is_some())
        .on_press(Editor::choose);
    let windows = row()
        .items_center()
        .gap(6.0)
        .child(
            w::plain_icon_button("min", Icon::Minimize, "Minimize", t)
                .on_press(|_: &mut Editor, tx: &mut Tx| tx.minimize()),
        )
        .child(
            w::plain_icon_button("max", Icon::Maximize, "Maximize", t)
                .on_press(|_: &mut Editor, tx: &mut Tx| tx.toggle_maximized()),
        )
        .child(
            w::plain_icon_button("close", Icon::Close, "Close", t)
                .on_press(|s: &mut Editor, tx: &mut Tx| s.request_close(tx)),
        );
    let Some(c) = &s.clip else {
        return root
            .child(
                header
                    .child(w::label("ApexShot Video Editor", 14.0, 500.0, t.text))
                    .child(windows),
            )
            .child(
                col()
                    .grow(1.0)
                    .w_full()
                    .center()
                    .gap(16.0)
                    .child(icon(Icon::Image, 40.0, t.text_muted))
                    .child(w::label(
                        if s.status.is_empty() {
                            "Drop an MP4 recording here"
                        } else {
                            &s.status
                        },
                        16.0,
                        500.0,
                        t.text,
                    ))
                    .child(open),
            );
    };
    let left = w::sidebar(t)
        .key("left-sidebar")
        .child(
            header
                .child(el().grow(1.))
                .child(super::menus::presets_button(s, t)),
        )
        .child(w::group_divider(t))
        .child(tools(c, t))
        .child(match c.tool {
            Tool::Appearance => w::sidebar_scroll("appearance", appearance(s, c, t)),
            Tool::Cursor => w::sidebar_scroll("cursor-scroll", super::cursor::panel(c, t)),
            Tool::Camera => w::sidebar_scroll("camera-scroll", camera(c, t)),
            Tool::Webcam => w::sidebar_scroll("webcam-scroll", super::webcam_ui::panel(c, t)),
            Tool::Redact => w::sidebar_scroll("redact-scroll", super::redact::panel(c, t)),
        });
    let export = w::text_button("export", "Export", t, true)
        .disabled(
            s.loading.is_some() || s.export.is_some() || c.custom_image.is_some() || c.scanning(),
        )
        .on_press(|s: &mut Editor, _: &mut Tx| s.open_menu(super::menus::Menu::Export));
    let right = w::sidebar(t)
        .key("right-sidebar")
        .border_sides([0.0, 0.0, 0.0, 1.0], t.border)
        .child(
            row()
                .w_full()
                .h(56.0)
                .px(16.0)
                .items_center()
                .justify_between()
                .window_drag()
                .child(export)
                .child(windows),
        )
        .child(w::group_divider(t))
        .child(w::sidebar_scroll("inspector", inspector(c, t)));
    let title = c
        .model
        .metadata
        .path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let center = col()
        .grow(1.0)
        .w(0.0)
        .min_w(0.0)
        .h_full()
        .child(
            row()
                .h(56.0)
                .w_full()
                .center()
                .window_drag()
                .child(super::frame::bar(s, c, t)),
        )
        .child(preview(s, c, t))
        .child({
            let line = row()
                .grow(1.0)
                .min_w(0.0)
                .center()
                .clip_rounded(0.0)
                .child({
                    let timing;
                    let message = if c.model.add_zoom_tool {
                        "Click the recording to place a zoom  ·  Esc to cancel"
                    } else if c.model.is_pasting_clip() {
                        "Click the camera lane to place the copied zoom  ·  Esc to cancel"
                    } else if c.trimming && !s.status.starts_with("Not saved:") {
                        let clock = super::transport::clock;
                        timing = format!(
                            "Trim   {}  –  {}    ·    Drag the ends",
                            clock(c.model.trim_start_seconds),
                            clock(c.model.trim_end_seconds)
                        );
                        timing.as_str()
                    } else if s.status.is_empty() && super::zoom::aiming(c).is_some() {
                        "Drag on the recording to aim the zoom  ·  Esc to finish"
                    } else if s.status.is_empty() {
                        title.as_ref()
                    } else {
                        &s.status
                    };
                    w::label(message, 12.0, 500.0, t.text_secondary)
                });
            row()
                .w_full()
                .h(40.0)
                .px(12.0)
                .gap(8.0)
                .items_center()
                .child(line)
                .child(timeline::zoom_control(c, t))
        });
    root = root.child(
        row()
            .w_full()
            .grow(1.0)
            .h(0.0)
            .min_h(0.0)
            .child(left)
            .child(center)
            .child(right),
    );
    root.child(timeline::dock(s, c, t))
        .children(super::context::view(s, c, t))
        .children(super::frame::menu(s, c, t))
        .children(super::fills::menu(s, t))
        .children(super::menus::popup(s, c, t))
        .children(super::menus::choice_popup(s, t))
        .children(super::export::card(s, t))
        .children(
            s.crop
                .as_ref()
                .map(|crop| crop.dialog(c, cx.window_size(), t, dark)),
        )
        .children(modal::view(s, t, dark))
}

fn preview(s: &Editor, c: &Clip, t: &Theme) -> El {
    let stage = el()
        .key("preview")
        .w_full()
        .grow(1.0)
        .h(0.0)
        .min_h(0.0)
        .center()
        .on_layout_tx(|s: &mut Editor, r, tx: &mut Tx| {
            if s.canvas != [r[2], r[3]] {
                s.canvas = [r[2], r[3]];
                s.resized = true;
                tx.request_poll();
            }
        });
    if let PlayerState::Failed(error) = c.player.state() {
        return stage.child(w::label(&error, 13.0, 500.0, t.danger));
    }
    let (width, height) = c.model.output_dimensions();
    let (vw, vh) = c.model.video_rect_dimensions();
    let shown = frame_scale(s.canvas, c);
    // A split shrinks the whole picture into its pane, as the export does.
    let pane = c.camera.screen(&c.model);
    let scale = shown * pane.map_or(1.0, |(_, cover, _)| cover.width as f32);
    let fill = match c.model.background {
        VideoBackground::Plain { r, g, b } => Color::srgba_u8(r, g, b, 255),
        _ => Color::srgb(0),
    };
    let mut frame = el()
        .key("frame")
        .size(width as f32 * scale, height as f32 * scale)
        .fill(fill)
        .center()
        .clip_rounded(0.0);
    if let Some(gradient) = &c.gradient {
        frame = frame.pixels_fit(&gradient.pixels, SurfaceFit::Stretch);
    }
    if matches!(c.model.background, VideoBackground::Wallpaper(_)) {
        if let Some(pixels) = &c.wallpaper {
            frame = frame.pixels_fit(pixels, SurfaceFit::Fill);
        }
    }
    let m = &c.model;
    let (w, h) = (vw as f32 * scale, vh as f32 * scale);
    let (sw, sh) = (m.metadata.width, m.metadata.height);
    let (ox, oy, crop_w, crop_h) = m.crop_or_full();
    let whole = m.add_zoom_tool || m.zoom_clips.is_empty() || super::zoom::aiming(c).is_some();
    let (x, y, cw, ch) = if whole {
        (ox, oy, crop_w, crop_h)
    } else {
        let (zoom, center) = m.eval_zoom_at(m.playhead_seconds, c.source_time);
        let (x, y, w, h) = float_crop_rect(
            zoom,
            (center.0 - ox, center.1 - oy),
            crop_w as u32,
            crop_h as u32,
        );
        (x + ox, y + oy, w, h)
    };
    let sx = w / cw.max(1.0) as f32;
    let sy = h / ch.max(1.0) as f32;
    let footage = el()
        .key("video-surface")
        .absolute(-x as f32 * sx, -y as f32 * sy)
        .size(sw as f32 * sx, sh as f32 * sy)
        .video(&c.player, SurfaceFit::Stretch)
        .inert();
    let mut viewport = el()
        .key("footage")
        .size(w, h)
        .clip_rounded(m.background_corner_radius_px() as f32 * scale)
        .child(super::cursor::ripple(c, super::redact::conceal(c, footage)))
        .children(super::redact::covers(c, (x, y, cw, ch), w, h));
    viewport = viewport.children(super::cursor::overlay(c, (x, y, cw, ch), w, h));
    viewport = viewport.children(super::redact::outlines(c, (x, y, cw, ch), w, h));
    if !m.add_zoom_tool && (c.tool == Tool::Redact || m.redact.selected.is_some()) {
        viewport = super::redact::gestures(viewport, (x, y, cw, ch));
        if m.redact.drawing {
            viewport = viewport.cursor(Cursor::Crosshair);
        }
    }
    viewport = viewport.children(super::zoom::outline(c, (x, y, cw, ch), w, h));
    viewport = super::zoom::gestures(viewport, c, (x, y, cw, ch));
    let frame = frame.child(viewport);
    let (fw, fh) = (width as f32 * shown, height as f32 * shown);
    let mut composed = el().key("composed").size(fw, fh).clip_rounded(0.0);
    composed = match pane {
        None => composed.child(frame.absolute(0.0, 0.0)),
        Some((screen, cover, radius)) => {
            let (pw, ph) = (screen.width as f32 * fw, screen.height as f32 * fh);
            composed.fill(Color::srgb(0)).child(
                el().absolute(screen.x as f32 * fw, screen.y as f32 * fh)
                    .size(pw, ph)
                    .clip_rounded(radius as f32 * pw.min(ph) / 2.0)
                    .child(frame.absolute(
                        (cover.x - screen.x) as f32 * fw,
                        (cover.y - screen.y) as f32 * fh,
                    )),
            )
        }
    };
    composed = composed.children(c.camera.layer());
    if !m.add_zoom_tool && !m.redact.drawing {
        composed = composed.children(super::webcam_ui::drag_layer(c));
    }
    stage.child(composed)
}

/// Display points per output pixel on a preview stage of `canvas`.
fn frame_scale(canvas: [f32; 2], c: &Clip) -> f32 {
    let (width, height) = c.model.output_dimensions();
    ((canvas[0] - 40.0) / width as f32)
        .min((canvas[1] - 24.0) / height as f32)
        .max(0.0)
}

/// The size the exported frame is shown at.
pub(super) fn frame_size(canvas: [f32; 2], c: &Clip) -> (u32, u32) {
    let (width, height) = c.model.output_dimensions();
    let scale = frame_scale(canvas, c);
    (
        (width as f32 * scale).round() as u32,
        (height as f32 * scale).round() as u32,
    )
}

pub(super) fn choices<T: Copy + PartialEq + 'static>(
    key: &'static str,
    options: &[(&'static str, T)],
    current: T,
    set: fn(&mut Clip, T),
    t: &Theme,
) -> El {
    super::menus::select(key, options, current, set, t)
}

/// The same drag field as the image inspector. Keep video model values in
/// their native units; only the displayed text is formatted.
pub(super) fn slider(
    key: &'static str,
    title: &'static str,
    value: f64,
    range: (f64, f64),
    text: String,
    t: &Theme,
    apply: fn(&mut Clip, f64),
) -> El {
    w::property_row(
        title,
        w::value_field(
            key,
            title,
            value as f32,
            range.0 as f32,
            range.1 as f32,
            text,
            t,
            true,
            move |s: &mut Editor, v, _| {
                if let Some(c) = &mut s.clip {
                    apply(c, f64::from(v));
                }
            },
        ),
        t,
    )
}

pub(super) fn percent(
    key: &'static str,
    title: &'static str,
    value: f64,
    t: &Theme,
    apply: fn(&mut Clip, f64),
) -> El {
    slider(
        key,
        title,
        value,
        (0.0, 1.0),
        format!("{:.0}%", value * 100.0),
        t,
        apply,
    )
}

fn appearance(s: &Editor, c: &Clip, t: &Theme) -> El {
    let m = &c.model;
    let background = w::panel_section("background", t)
        .gap(10.0)
        .child(w::section_header("Background", t))
        .children(super::fills::fields(s, c, t))
        .child(
            slider(
                "padding-slider",
                "Padding",
                m.background_padding,
                (0., 200.),
                format!("{:.0}%", m.background_padding / 4.),
                t,
                |c, v| c.model.background_padding = v,
            )
            .disabled(m.background.is_none())
            .opacity(if m.background.is_none() { 0.42 } else { 1.0 }),
        )
        .child(super::image_editor::appearance::corner_controls(
            t,
            m.background_corner_radius as f32,
            |s: &mut Editor, v| {
                if let Some(c) = &mut s.clip {
                    c.model.background_corner_radius = f64::from(v);
                }
            },
        ));
    col()
        .w_full()
        .gap(12.0)
        .child(background)
        .child(super::image_editor::appearance::wallpaper_grid(
            &s.wallpapers, s.expanded,
            |i| matches!(&m.background, VideoBackground::Wallpaper(path) if *path == s.wallpapers[i].path),
            |s: &mut Editor| s.expanded = !s.expanded,
            Editor::wallpaper,t,
        ))
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Tool {
    Appearance,
    Cursor,
    Camera,
    Webcam,
    Redact,
}

fn tools(c: &Clip, t: &Theme) -> El {
    let mut tabs = w::navigation("video-navigation", t);
    for (tool, key, name, glyph) in [
        (Tool::Appearance, "appearance-tab", "Canvas", Icon::Canvas),
        (Tool::Cursor, "cursor-tab", "Cursor", Icon::Select),
        (Tool::Camera, "camera-tab", "Camera", Icon::Zoom),
        (Tool::Webcam, "webcam-tab", "Webcam", Icon::Webcam),
        (Tool::Redact, "redact-tab", "Redact", Icon::Obfuscate),
    ] {
        if tool == Tool::Cursor && !super::cursor::available(&c.model) {
            continue;
        }
        tabs = tabs.child(
            w::navigation_tab(key, name, c.tool == tool, t, |ink| icon(glyph, 18., ink)).on_press(
                move |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.tool = tool;
                        c.model.set_add_zoom_tool(false);
                        c.model.redact.drawing = false;
                    }
                },
            ),
        );
    }
    tabs
}

fn zoom(c: &Clip, t: &Theme) -> El {
    let m = &c.model;
    let mut panel = w::panel_section("camera-inspector", t).gap(6.0).child(
        w::section_header("Selected zoom", t).child(
            row()
                .gap(2.0)
                .child(
                    w::plain_icon_button("undo-camera", Icon::Undo, "Undo camera edit", t)
                        .on_press(|s: &mut Editor, _: &mut Tx| {
                            if let Some(c) = &mut s.clip {
                                c.model.undo_zoom_edit();
                            }
                        }),
                )
                .child(
                    w::plain_icon_button("redo-camera", Icon::Redo, "Redo camera edit", t)
                        .on_press(|s: &mut Editor, _: &mut Tx| {
                            if let Some(c) = &mut s.clip {
                                c.model.redo_zoom_edit();
                            }
                        }),
                ),
        ),
    );
    if let Some(z) = m.selected_zoom_clip() {
        panel = panel.child(w::property_row(
            "Duration",
            w::label(&format_clip_length(z.end - z.start), 12., 500., t.text),
            t,
        ));
        let focus = match z.mode {
            ZoomMode::Auto => "Follows pointer",
            ZoomMode::Manual => "Fixed point",
        };
        panel = panel.child(w::property_row(
            "Focus",
            w::label(focus, 12., 500., t.text),
            t,
        ));
        panel = panel
            .child(slider(
                "zoom-scale",
                "Zoom",
                z.scale,
                (1.2, 5.0),
                format!("{:.2}×", z.scale),
                t,
                |c, v| c.model.set_selected_zoom_scale(v),
            ))
            .child(w::property_row(
                "Motion",
                choices(
                    "instant",
                    &[("Glide", false), ("Snap", true)],
                    z.instant,
                    |c, v| c.model.set_selected_zoom_instant(v),
                    t,
                ),
                t,
            ))
            .child(
                w::text_button("delete-zoom", "Remove zoom", t, false).on_press(
                    |s: &mut Editor, _: &mut Tx| {
                        if let Some(zoom) = s.clip.as_ref().and_then(|c| c.model.selected_zoom) {
                            s.confirm_delete(super::dialogs::Delete::Zoom(zoom));
                        }
                    },
                ),
            );
    }
    panel
}

fn camera(c: &Clip, t: &Theme) -> El {
    let m = &c.model;
    let mut panel = w::panel_section("camera-settings", t)
        .gap(8.)
        .child(w::section_header("Camera", t));
    panel = panel.child(
        w::text_button(
            "aim",
            if m.add_zoom_tool {
                "Cancel"
            } else {
                "Add zoom"
            },
            t,
            m.add_zoom_tool,
        )
        .w_full()
        .on_press(|s: &mut Editor, _: &mut Tx| {
            if let Some(c) = &mut s.clip {
                c.pause();
                c.model.set_add_zoom_tool(!c.model.add_zoom_tool);
            }
        }),
    );
    {
        let camera = m.zoom_camera;
        panel = panel
            .child(slider(
                "camera-speed",
                "Speed",
                camera.speed,
                (0.25, 3.0),
                format!("{:.2}×", camera.speed),
                t,
                |c, v| c.model.set_zoom_camera_speed(v),
            ))
            .child(percent(
                "camera-smooth",
                "Smooth",
                camera.smoothness,
                t,
                |c, v| c.model.set_zoom_camera_smoothness(v),
            ))
            .child(percent(
                "camera-blur",
                "Motion blur",
                camera.motion_blur,
                t,
                |c, v| c.model.set_zoom_camera_motion_blur(v),
            ))
            .child(w::property_row(
                "Start",
                choices(
                    "camera-lead",
                    &[("On time", false), ("Early", true)],
                    camera.start_early,
                    |c, v| c.model.set_zoom_camera_start_early(v),
                    t,
                ),
                t,
            ))
            .child(
                w::text_button("reset-camera", "Reset animation", t, false)
                    .disabled(m.zoom_animation_is_default())
                    .on_press(|s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.pause();
                            c.model.reset_zoom_animation();
                        }
                    }),
            );
    }
    panel
}

fn clip_panel(c: &Clip, i: usize, t: &Theme) -> El {
    let m = &c.model;
    let kept = m.segments_kept[i];
    let mut panel = w::panel_section("clip-inspector", t).gap(6.0).child(
        w::section_header(&format!("Clip {}", i + 1), t).child(
            w::text_button("keep", if kept { "Remove" } else { "Restore" }, t, !kept)
                .disabled(kept && m.segments_kept.iter().filter(|&&k| k).count() == 1)
                .on_press(move |s: &mut Editor, _: &mut Tx| {
                    if kept {
                        s.confirm_delete(super::dialogs::Delete::Clip(i));
                    } else if let Some(c) = &mut s.clip {
                        c.keep(true)
                    }
                }),
        ),
    );
    if kept {
        if super::cursor::available(m) {
            panel = panel.child(w::property_row(
                "Pointer",
                choices(
                    "clip-cursor",
                    &[("Show", false), ("Hide", true)],
                    m.segment_is_cursor_hidden(i),
                    |c, v| c.model.set_selected_clip_cursor_hidden(v),
                    t,
                ),
                t,
            ));
        }
        let speed = m.segment_speed(i);
        let (start, end) = m.segment_boundaries()[i];
        panel = panel
            .child(slider(
                "speed",
                "Speed",
                speed.ln(),
                (MIN_CLIP_SPEED.ln(), MAX_CLIP_SPEED.ln()),
                format_clip_speed(speed),
                t,
                |c, v| c.speed((v.exp() * 20.).round() / 20.),
            ))
            .child(choices(
                "speed-presets",
                &[("½×", 0.5), ("1×", 1.), ("2×", 2.), ("4×", 4.)],
                speed,
                Clip::speed,
                t,
            ))
            .child(w::property_row(
                "Length",
                w::label(
                    &format_clip_length((end - start) / speed),
                    12.,
                    500.,
                    t.text,
                ),
                t,
            ));
        if m.metadata.has_audio {
            panel = panel.child(w::property_row(
                "Clip audio",
                choices(
                    "clip-audio",
                    &[("Keep", false), ("Mute", true)],
                    m.segment_is_muted(i),
                    |c, v| {
                        c.model.set_selected_clip_muted(v);
                        c.sync_audio();
                    },
                    t,
                ),
                t,
            ));
        }
    }
    panel
}

fn inspector(c: &Clip, t: &Theme) -> El {
    let m = &c.model;
    if m.selected_zoom_clip().is_some() {
        return zoom(c, t);
    }
    if let Some(i) = m.selected_segment.filter(|&i| i < m.segments_kept.len()) {
        clip_panel(c, i, t)
    } else if let Some(panel) = super::redact::inspector(c, t) {
        panel
    } else if let Some(panel) = super::webcam_ui::inspector(c, t) {
        panel
    } else if c.audio.is_some() {
        super::audio::panel(c, t)
    } else {
        w::panel_section("selection", t).child(w::label(
            "Select a clip to edit",
            12.,
            500.,
            t.text_muted,
        ))
    }
}
