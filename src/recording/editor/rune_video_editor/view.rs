use super::{
    theme::{self, Theme},
    timeline,
    transport::clock,
    widgets as w, AudioMode, Clip, Editor,
};
use crate::capture::editor::rune_image_editor::icons::{icon, Icon};
use crate::recording::editor::model::{
    float_crop_rect, DimensionPreset, ExportQuality, VideoBackground, ZoomMode,
};
use rune::{col, el, row, Color, Cursor, Cx, El, PlayerState, SurfaceFit, Tx};

pub(super) fn workspace(s: &Editor, cx: &mut Cx<Editor>) -> El {
    cx.reduced_motion(true);
    let t = &theme::theme(cx.system_dark());
    let mut root = col()
        .key("video-editor")
        .w_full()
        .h_full()
        .fill(t.bg)
        .accepts_files(super::supported)
        .on_drop_files(|s: &mut Editor, paths, _: &mut Tx| {
            if let Some(path) = paths.iter().find(|p| super::supported(p)) {
                s.load(path.clone());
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
                .on_press(|_: &mut Editor, tx: &mut Tx| tx.close_window()),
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
    let cropping = s.crop.is_some();
    let mut left = w::sidebar(t)
        .key("left-sidebar")
        .child(
            header.child(open).child(
                w::text_button("save-project", "Save project", t, false)
                    .disabled(s.loading.is_some() || s.export.is_some())
                    .on_press(Editor::save),
            ),
        )
        .child(w::group_divider(t));
    if super::cursor::available(&c.model) {
        left = left.child(w::section("tools", t).child(choices(
            "left-tabs",
            &[("Appearance", false), ("Cursor", true)],
            c.cursor_tab,
            |c, v| c.cursor_tab = v,
            t,
        )));
    }
    left = left.child(if c.cursor_tab {
        w::sidebar_scroll("cursor-scroll", super::cursor::panel(c, t))
    } else {
        w::sidebar_scroll("appearance", appearance(s, c, t))
    });
    if cropping {
        left = left.inert().opacity(0.55);
    }
    let export = w::text_button(
        "export",
        if s.export.is_some() {
            "Cancel"
        } else {
            "Export"
        },
        t,
        true,
    )
    .disabled(s.loading.is_some() || cropping)
    .on_press(Editor::export_dialog);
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
        .child(if cropping {
            w::sidebar_scroll("inspector", inspector(c, t))
                .inert()
                .opacity(0.55)
        } else {
            w::sidebar_scroll("inspector", inspector(c, t))
        });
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
        .child(
            row()
                .w_full()
                .h(40.0)
                .px(12.0)
                .center()
                .clip_rounded(0.0)
                .child(if let Some(crop) = &s.crop {
                    crop.ratios(t)
                } else {
                    let message = if c.model.add_zoom_tool {
                        "Click the recording to place a zoom  ·  Esc to cancel"
                    } else if s.status.is_empty() {
                        title.as_ref()
                    } else {
                        &s.status
                    };
                    w::label(message, 12.0, 500.0, t.text_secondary)
                }),
        );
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
    let dock = timeline::dock(s, c, t);
    root.child(if cropping {
        dock.inert().opacity(0.55)
    } else {
        dock
    })
    .children(super::frame::menu(s, c, t))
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
    if let Some(crop) = &s.crop {
        return stage.child(crop.preview(c, s.canvas));
    }
    let (width, height) = c.model.output_dimensions();
    let (vw, vh) = c.model.video_rect_dimensions();
    let scale = ((s.canvas[0] - 40.0) / width as f32)
        .min((s.canvas[1] - 24.0) / height as f32)
        .max(0.0);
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
    if matches!(c.model.background, VideoBackground::Wallpaper(_)) {
        if let Some(pixels) = &c.wallpaper {
            frame = frame.pixels_fit(pixels, SurfaceFit::Fill);
        }
    }
    let m = &c.model;
    let (w, h) = (vw as f32 * scale, vh as f32 * scale);
    let (sw, sh) = (m.metadata.width, m.metadata.height);
    let (ox, oy, crop_w, crop_h) = m.crop_or_full();
    let (x, y, cw, ch) = if m.add_zoom_tool || m.zoom_clips.is_empty() {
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
    let mut viewport = el()
        .key("footage")
        .size(w, h)
        .clip_rounded(m.background_corner_radius_px() as f32 * scale)
        .child(
            el().key("video-surface")
                .absolute(-x as f32 * sx, -y as f32 * sy)
                .size(sw as f32 * sx, sh as f32 * sy)
                .video(&c.player, SurfaceFit::Stretch)
                .inert(),
        );
    viewport = viewport.children(super::cursor::overlay(c, (x, y, cw, ch), w, h));
    if m.add_zoom_tool {
        viewport = viewport
            .cursor(Cursor::Crosshair)
            .on_drag(|s: &mut Editor, d, _: &mut Tx| {
                if d.phase != rune::Phase::Down || d.w <= 0.0 || d.h <= 0.0 {
                    return;
                }
                let Some(c) = &mut s.clip else { return };
                let m = &mut c.model;
                let (ox, oy, cw, ch) = m.crop_or_full();
                let target = (
                    ox + (d.x / d.w).clamp(0.0, 1.0) as f64 * cw,
                    oy + (d.y / d.h).clamp(0.0, 1.0) as f64 * ch,
                );
                if m.place_manual_zoom_at_playhead(target).is_some() {
                    m.set_add_zoom_tool(false);
                    s.status.clear();
                } else {
                    s.status = "Move the playhead to leave room for the zoom".into();
                    m.set_add_zoom_tool(false);
                }
            });
    }
    stage.child(frame.child(viewport))
}

pub(super) fn choices<T: Copy + PartialEq + 'static>(
    key: &'static str,
    options: &[(&'static str, T)],
    current: T,
    set: fn(&mut Clip, T),
    t: &Theme,
) -> El {
    let mut tray = w::segment_tray(key, t);
    for &(name, value) in options {
        tray = tray.child(
            w::segment_button(format!("{key}-{name}"), name, value == current, t)
                .grow(1.0)
                .on_press(move |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        set(c, value)
                    }
                }),
        );
    }
    tray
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
    let mut swatches = row().w_full().gap(7.0);
    for rgb in [
        0x18191d_u32,
        0x475569,
        0x294a89,
        0x7953aa,
        0xd2836b,
        0xe9cfaa,
        0xfafafa,
    ] {
        let [_, r, g, b] = rgb.to_be_bytes();
        let selected = m.background == VideoBackground::Plain { r, g, b };
        let mut swatch = el()
            .key(format!("swatch-{rgb}"))
            .size(27.0, 27.0)
            .radius(7.0)
            .role("button")
            .label(format!("#{rgb:06X}"))
            .cursor(Cursor::Pointer)
            .fill(Color::srgb(rgb))
            .center()
            .on_press(move |s: &mut Editor, _: &mut Tx| {
                if let Some(c) = &mut s.clip {
                    c.model.background = VideoBackground::Plain { r, g, b }
                }
            });
        if selected {
            swatch = swatch.child(icon(
                Icon::Check,
                16.0,
                if r > 180 {
                    Color::srgb(0)
                } else {
                    Color::WHITE
                },
            ));
        }
        swatches = swatches.child(swatch);
    }
    let frame = w::section("frame-size", t)
        .gap(6.0)
        .child(w::section_header("Frame", t))
        .child(choices(
            "size",
            &[
                ("Auto", DimensionPreset::Original),
                ("1080p", DimensionPreset::P1080),
                ("720p", DimensionPreset::P720),
                ("480p", DimensionPreset::P480),
            ],
            m.dimension_preset,
            |c, v| c.model.dimension_preset = v,
            t,
        ));
    let background = w::section("background", t)
        .gap(10.0)
        .child(w::section_header("Background", t).child(
            w::plain_icon_button("clear", Icon::Reset, "Remove fill", t).on_press(
                |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.model.background = VideoBackground::None
                    }
                },
            ),
        ))
        .child(swatches)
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
        .child(frame)
        .child(w::group_divider(t))
        .child(background)
        .child(super::image_editor::appearance::wallpaper_grid(
            &s.wallpapers, s.expanded,
            |i| matches!(&m.background, VideoBackground::Wallpaper(path) if *path == s.wallpapers[i].path),
            |s: &mut Editor| s.expanded = !s.expanded,
            Editor::wallpaper,t,
        ))
}

fn camera(c: &Clip, t: &Theme) -> El {
    let m = &c.model;
    let mut panel = w::section("camera-inspector", t).gap(6.0).child(
        w::section_header("Camera", t).child(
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
        if m.supports_auto_zoom() {
            panel = panel.child(w::property_row(
                "Focus",
                choices(
                    "mode",
                    &[("Follow", ZoomMode::Auto), ("Fixed", ZoomMode::Manual)],
                    z.mode,
                    |c, v| c.model.set_selected_zoom_mode(v),
                    t,
                ),
                t,
            ));
        }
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
            .child(choices(
                "magnification",
                &[
                    ("1.25×", 1.25),
                    ("1.5×", 1.5),
                    ("2×", 2.),
                    ("3×", 3.),
                    ("5×", 5.),
                ],
                z.scale,
                |c, v| c.model.set_selected_zoom_scale(v),
                t,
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
                        if let Some(c) = &mut s.clip {
                            c.model.remove_selected_zoom();
                        }
                    },
                ),
            );
    }
    let mut actions = row().w_full().gap(6.0).child(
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
        .grow(1.0)
        .on_press(|s: &mut Editor, _: &mut Tx| {
            if let Some(c) = &mut s.clip {
                c.pause();
                c.model.set_add_zoom_tool(!c.model.add_zoom_tool);
            }
        }),
    );
    if m.supports_auto_zoom() {
        actions = actions.child(
            w::text_button("detect", "Auto zoom", t, false)
                .grow(1.0)
                .on_press(|s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.pause();
                        c.model.set_add_zoom_tool(false);
                        if c.model.redetect_zoom_clips() {
                            s.status.clear();
                        } else {
                            s.status = "No new zooms found".into();
                        }
                    }
                }),
        );
    }
    panel = panel.child(actions);
    if !m.zoom_clips.is_empty() {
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
            ));
    }
    panel
}

fn clip_panel(c: &Clip, i: usize, t: &Theme) -> El {
    let m = &c.model;
    let kept = m.segments_kept[i];
    let mut panel = w::section("clip-inspector", t).gap(6.0).child(
        w::section_header(&format!("Clip {}", i + 1), t).child(
            w::text_button("keep", if kept { "Remove" } else { "Restore" }, t, !kept)
                .disabled(kept && m.segments_kept.iter().filter(|&&k| k).count() == 1)
                .on_press(move |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.keep(!kept)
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
        panel = panel.child(w::property_row(
            "Speed",
            choices(
                "speed",
                &[("½×", 0.5), ("1×", 1.), ("2×", 2.), ("4×", 4.)],
                m.segment_speed(i),
                Clip::speed,
                t,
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
    let (width, height) = m.output_dimensions();
    let detail = |name: &str, value: String| {
        w::property_row(
            name,
            row()
                .h(28.0)
                .items_center()
                .child(w::label(&value, 12.0, 500.0, t.text)),
            t,
        )
    };
    let trim = w::section("trim", t)
        .gap(6.0)
        .child(w::section_header("Trim", t).child(
            w::plain_icon_button("reset-trim", Icon::Reset, "Restore full recording", t).on_press(
                |s: &mut Editor, _: &mut Tx| {
                    if let Some(c) = &mut s.clip {
                        c.model.set_trim_start(0.0);
                        c.model.set_trim_end(c.model.metadata.duration_seconds);
                        super::sequence::pack(&mut c.model);
                        c.seek(c.source_time);
                    }
                },
            ),
        ))
        .child(detail("Start", clock(m.trim_start_seconds)))
        .child(detail("End", clock(m.trim_end_seconds)))
        .child(detail("Edit length", clock(m.content_end_seconds())))
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(
                    w::text_button("in", "Set start", t, false)
                        .grow(1.0)
                        .on_press(|s: &mut Editor, _: &mut Tx| {
                            if let Some(c) = &mut s.clip {
                                c.trim(true, c.source_time)
                            }
                        }),
                )
                .child(
                    w::text_button("out", "Set end", t, false)
                        .grow(1.0)
                        .on_press(|s: &mut Editor, _: &mut Tx| {
                            if let Some(c) = &mut s.clip {
                                c.trim(false, c.source_time)
                            }
                        }),
                ),
        );
    let mut output = w::section("output", t)
        .gap(8.0)
        .child(w::section_header("MP4 output", t))
        .child(detail("Size", format!("{width} × {height}")))
        .child(choices(
            "quality",
            &[
                ("Balanced", ExportQuality::Balanced),
                ("High", ExportQuality::High),
                ("Ultra", ExportQuality::Ultra),
            ],
            m.quality,
            |c, v| c.model.quality = v,
            t,
        ));
    if m.metadata.has_audio {
        output = output.child(percent("volume", "Volume", m.sound.volume, t, |c, v| {
            c.model.sound.volume = v;
            c.player.set_volume(v as f32);
        }));
        output = output.child(w::property_row(
            "Sound",
            choices(
                "audio",
                &[("Keep", false), ("Mute", true)],
                m.audio_mode == AudioMode::Muted,
                Clip::mute,
                t,
            ),
            t,
        ));
    }
    let mut content = col().w_full().gap(12.0);
    if let Some(i) = m.selected_segment.filter(|_| m.selected_zoom.is_none()) {
        content = content
            .child(clip_panel(c, i, t))
            .child(w::group_divider(t));
    }
    content
        .child(camera(c, t))
        .child(w::group_divider(t))
        .child(trim)
        .child(w::group_divider(t))
        .child(output)
}
