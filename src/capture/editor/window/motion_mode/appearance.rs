use gtk4::cairo::{Context, Format, ImageSurface};
use gtk4::{
    glib, prelude::*, Align, ApplicationWindow, Box as GtkBox, Button, DrawingArea, Entry,
    FileChooserAction, FileChooserNative, FileFilter, GestureClick, GestureDrag, Grid, Image,
    Label, Orientation, PolicyType, ResponseType, Revealer, RevealerTransitionType, ScrolledWindow,
    Separator, Stack, ToggleButton,
};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::FRAC_PI_2;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use crate::capture::editor::types::FrameStyle;
use crate::capture::editor::window::icon_names;
use crate::i18n::{t, tfmt};
use crate::recording::editor::model::{
    GradientStop, MotionAppearance, MotionBackgroundFillType, MotionFrame, MotionFramePreset,
    MotionSceneShadow, MotionSceneShadowPreset, MotionTransform, VideoGradient,
};
use crate::recording::editor::window::custom_wallpaper_popover::{
    build_custom_fill_popover_with_eyedropper, FillOps,
};
use crate::recording::editor::window::tool_sidebar::FillSlider;

use super::appearance_tabs::{appearance_tab_strip, AppearanceTab};
use super::session::MotionRuntime;
use super::widgets::{
    motion_appearance_slider, motion_reference_percent_slider, motion_rgb888, motion_rgba,
};
use super::MotionSession;

fn appearance_has_background(appearance: &MotionAppearance) -> bool {
    match appearance.background_fill_type {
        MotionBackgroundFillType::None => false,
        MotionBackgroundFillType::Wallpaper => appearance.wallpaper_image_name.is_some(),
        MotionBackgroundFillType::Image => appearance.custom_background_image.is_some(),
        _ => true,
    }
}

fn appearance_hint(text: &str) -> Label {
    let hint = Label::new(Some(&t(text)));
    hint.add_css_class("editor-select-inspector-hint");
    hint.set_wrap(true);
    hint.set_xalign(0.0);
    hint
}

fn set_slider_availability(slider: &FillSlider, reason: Option<&str>) {
    slider.set_sensitive(reason.is_none());
    slider.widget().set_tooltip_text(reason.map(t).as_deref());
}

/// Seat a slider on a model value without echoing the write back. A settled
/// frame already holds the model value, so the comparison keeps the check free
/// and stops the tick from fighting a slider the user is dragging.
fn seat_scene_shadow_slider(slider: &FillSlider, value: f64) {
    if (slider.value() - value).abs() > 1e-9 {
        slider.set_value(value);
    }
}

/// The card's short edge in canvas units, which every shadow style is a
/// fraction of. Falls back to the panel's 400px reference when the source size
/// is not readable yet.
fn card_short_edge(session: &MotionSession) -> f64 {
    session
        .source_state
        .borrow()
        .as_ref()
        .and_then(|state| {
            state
                .lock()
                .ok()
                .map(|state| f64::from(state.base_image.width().min(state.base_image.height())))
        })
        .filter(|short| *short > 1.0)
        .unwrap_or(400.0)
}

/// The "Adjust Light" pad: a dark rounded square with a draggable dot. The dot
/// is the light, so the cast falls on the opposite side of the card.
fn build_light_pad(
    light: Rc<Cell<(f64, f64)>>,
    on_grab: impl Fn() + 'static,
    on_change: impl Fn((f64, f64)) + 'static,
) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_size_request(136, 136);
    area.set_halign(Align::Center);
    area.add_css_class("editor-light-pad");
    let on_change = Rc::new(on_change);
    let on_grab = Rc::new(on_grab);
    // Pointer events arrive faster than the shadow can be rebuilt, and the dot
    // only has to track the cursor. Queue the position and apply it once per
    // frame, so a fast drag cannot pile up full shadow renders.
    let pending: Rc<Cell<Option<(f64, f64)>>> = Rc::new(Cell::new(None));
    area.add_tick_callback({
        let pending = pending.clone();
        let on_change = on_change.clone();
        let on_grab = on_grab.clone();
        move |_, _| {
            if let Some(position) = pending.take() {
                // Refresh the interaction burst once per frame as well: the
                // canvas keeps its cheap shadow path alive for the whole drag
                // without switching tools on every pointer event.
                on_grab();
                on_change(position);
            }
            glib::ControlFlow::Continue
        }
    });

    area.set_draw_func({
        let light = light.clone();
        move |_, context, width, height| {
            let size = f64::from(width.min(height));
            let pad_x = (f64::from(width) - size) * 0.5;
            let pad_y = (f64::from(height) - size) * 0.5;
            crate::capture::editor::render::rounded_rect_path(
                context,
                pad_x,
                pad_y,
                size,
                size,
                size * 0.10,
            );
            context.set_source_rgba(0.235, 0.235, 0.243, 1.0);
            context.fill().ok();

            let (lx, ly) = light.get();
            let dot = size * 0.072;
            let travel = (size * 0.5 - dot * 2.0).max(1.0);
            context.arc(
                pad_x + size * 0.5 + lx.clamp(-1.0, 1.0) * travel,
                pad_y + size * 0.5 + ly.clamp(-1.0, 1.0) * travel,
                dot,
                0.0,
                std::f64::consts::TAU,
            );
            context.set_source_rgba(0.86, 0.86, 0.88, 1.0);
            context.fill().ok();
        }
    });

    let move_light = {
        let area = area.clone();
        let light = light.clone();
        let pending = pending.clone();
        move |x: f64, y: f64| {
            let position = light_from_point(x, y, area.width(), area.height());
            light.set(position);
            area.queue_draw();
            pending.set(Some(position));
        }
    };

    let drag = GestureDrag::new();
    drag.connect_drag_begin({
        let move_light = move_light.clone();
        let on_grab = on_grab.clone();
        move |_, x, y| {
            on_grab();
            move_light(x, y);
        }
    });
    drag.connect_drag_update({
        let move_light = move_light.clone();
        move |gesture, offset_x, offset_y| {
            if let Some((start_x, start_y)) = gesture.start_point() {
                move_light(start_x + offset_x, start_y + offset_y);
            }
        }
    });
    area.add_controller(drag);

    let click = GestureClick::new();
    click.connect_pressed(move |_, _, x, y| {
        on_grab();
        move_light(x, y);
    });
    area.add_controller(click);

    area
}

/// Pad coordinates to a normalized light position in `-1..=1`.
fn light_from_point(x: f64, y: f64, width: i32, height: i32) -> (f64, f64) {
    let size = f64::from(width.min(height)).max(1.0);
    let origin_x = (f64::from(width) - size) * 0.5;
    let origin_y = (f64::from(height) - size) * 0.5;
    let dot = size * 0.072;
    let travel = (size * 0.5 - dot * 2.0).max(1.0);
    (
        ((x - origin_x - size * 0.5) / travel).clamp(-1.0, 1.0),
        ((y - origin_y - size * 0.5) / travel).clamp(-1.0, 1.0),
    )
}

fn appearance_frame_size(runtime: &MotionRuntime, motion_export: bool) -> (i32, i32) {
    let (width, height) = runtime
        .snapshot
        .as_ref()
        .map(|snapshot| (snapshot.width() as i32, snapshot.height() as i32))
        .or_else(|| {
            runtime
                .card
                .as_ref()
                .map(|card| (card.width(), card.height()))
        })
        .unwrap_or((1920, 1080));
    if motion_export {
        return super::super::motion_render::motion_frame_output_size(
            f64::from(width),
            f64::from(height),
            &runtime.motion,
        );
    }
    if runtime.motion.frame.preset == MotionFramePreset::Standard {
        (width, height)
    } else {
        runtime.motion.frame.output_size()
    }
}

/// Motion appearance is a scene-level inspector rather than an
const SWATCH_INSET: f64 = 4.0;
const SWATCH_RADIUS: f64 = 9.0;

/// Cache the swatch artwork at the widget's scale. The selection ring sits
/// just outside the artwork and can be redrawn without rendering it again.
fn swatch_area(
    artwork_width: i32,
    artwork_height: i32,
    is_selected: impl Fn() -> bool + 'static,
    paint: impl Fn(&Context, f64, f64) + 'static,
) -> DrawingArea {
    let area = DrawingArea::new();
    let padding = (SWATCH_INSET * 2.0) as i32;
    area.set_content_width(artwork_width + padding);
    area.set_content_height(artwork_height + padding);
    area.set_can_target(false);
    let cache = RefCell::new(None::<((i32, i32, i32), ImageSurface)>);
    area.set_draw_func(move |widget, cr, width, height| {
        let scale = widget.scale_factor();
        let key = (width, height, scale);
        let mut cache = cache.borrow_mut();
        if !matches!(cache.as_ref(), Some((size, _)) if *size == key) {
            *cache = render_frame_style_swatch(width, height, scale, &paint)
                .map(|surface| (key, surface));
        }
        if let Some((_, surface)) = cache.as_ref() {
            let _ = cr.set_source_surface(surface, 0.0, 0.0);
            let _ = cr.paint();
        }
        if is_selected() {
            cr.set_source_rgb(1.0, 0.404, 0.051);
            cr.set_line_width(2.0);
            motion_thumbnail_rounded_rectangle(
                cr,
                3.0,
                3.0,
                f64::from(width) - 6.0,
                f64::from(height) - 6.0,
                SWATCH_RADIUS + 3.0,
            );
            cr.stroke().ok();
        }
    });
    area
}

fn render_frame_style_swatch(
    width: i32,
    height: i32,
    scale: i32,
    paint: &impl Fn(&Context, f64, f64),
) -> Option<ImageSurface> {
    let surface = ImageSurface::create(Format::ARgb32, width * scale, height * scale).ok()?;
    surface.set_device_scale(f64::from(scale), f64::from(scale));
    let cr = Context::new(&surface).ok()?;
    cr.translate(SWATCH_INSET, SWATCH_INSET);
    let w = (f64::from(width) - SWATCH_INSET * 2.0).max(1.0);
    let h = (f64::from(height) - SWATCH_INSET * 2.0).max(1.0);
    motion_thumbnail_rounded_rectangle(&cr, 0.0, 0.0, w, h, SWATCH_RADIUS);
    cr.clip();
    paint(&cr, w, h);
    surface.flush();
    Some(surface)
}

fn frame_style_preset_area(style: FrameStyle, session: &MotionSession) -> DrawingArea {
    let runtime = session.runtime.clone();
    swatch_area(
        58,
        43,
        move || runtime.borrow().motion.appearance.frame_style == style,
        move |cr, w, h| paint_frame_style_swatch(cr, style, w, h),
    )
}

/// Show the lower left corner of the card, where the rim and layers meet.
fn paint_frame_style_swatch(cr: &Context, style: FrameStyle, w: f64, h: f64) {
    paint_preset_swatch(cr, w, h, 410.0, style, None);
}

/// Source the sample composition is laid out at. The card texture below is
/// half this size, like a downscaled preview the renderer scales back up.
const SWATCH_SAMPLE_WIDTH: f64 = 1280.0;
const SWATCH_SAMPLE_HEIGHT: f64 = 800.0;

/// A flat, near-white card: the tile studies the preset's own material, so the
/// sample image supplies no colour or detail of its own.
fn swatch_sample_face() -> Option<ImageSurface> {
    let width = (SWATCH_SAMPLE_WIDTH / 2.0) as i32;
    let height = (SWATCH_SAMPLE_HEIGHT / 2.0) as i32;
    let surface = ImageSurface::create(Format::ARgb32, width, height).ok()?;
    let cr = Context::new(&surface).ok()?;
    cr.set_source_rgb(0.95, 0.95, 0.96);
    cr.paint().ok()?;
    surface.flush();
    Some(surface)
}

/// Both tile families crop a real renderer composition, so backings, glass,
/// rim strokes and blur are the production recipe rather than a redrawn
/// approximation that could drift from the card it names.
fn paint_preset_swatch(
    cr: &Context,
    w: f64,
    h: f64,
    displayed_card_width: f64,
    style: FrameStyle,
    shadow_preset: Option<MotionSceneShadowPreset>,
) {
    let ground = gtk4::cairo::LinearGradient::new(0.0, 0.0, w, h);
    ground.add_color_stop_rgb(0.0, 0.87, 0.88, 0.89);
    ground.add_color_stop_rgb(1.0, 0.59, 0.60, 0.62);
    cr.set_source(ground).ok();
    cr.paint().ok();
    let Some(face) = swatch_sample_face() else {
        return;
    };
    let mut appearance = MotionAppearance {
        background_fill_type: MotionBackgroundFillType::Color,
        background_padding: 60.0,
        frame_style: style,
        // The shadow tile squares a larger curve than the frame tile so the
        // face and its cast silhouette read at the smaller crop.
        border_radius: if shadow_preset.is_some() { 86.0 } else { 28.0 },
        ..MotionAppearance::default()
    };
    if let Some(preset) = shadow_preset {
        let mut layer = MotionSceneShadow::default();
        layer.light = (0.65, -0.65);
        layer.select_preset(preset);
        let short = displayed_card_width * SWATCH_SAMPLE_HEIGHT / SWATCH_SAMPLE_WIDTH;
        let (opacity, blur, offset) = layer.resolved(short);
        appearance.shadow_opacity = opacity;
        appearance.shadow_blur = blur;
        appearance.shadow_position = offset;
    } else {
        // A cast shadow would read as part of the preset; the frame tiles
        // compare rims, backings and glass only.
        let spec = style.spec();
        appearance.border_thickness = spec.border_thickness;
        appearance.border_fill_color = [
            spec.border_color.r,
            spec.border_color.g,
            spec.border_color.b,
            spec.border_color.a,
        ];
        appearance.shadow_opacity = 0.0;
    }
    let composition = super::super::motion_render::motion_canvas(
        SWATCH_SAMPLE_WIDTH,
        SWATCH_SAMPLE_HEIGHT,
        &appearance,
        &MotionFrame::default(),
    );
    // Crop onto the card's lower-left corner: the card is drawn far wider than
    // the tile, so the corner arc stays bold instead of shrinking to a squircle.
    let fit = displayed_card_width / composition.image_rect.width.max(1.0);
    let _ = cr.save();
    cr.translate(w * 0.22, h * 0.63);
    cr.translate(
        -fit * composition.image_rect.x,
        -fit * (composition.image_rect.y + composition.image_rect.height),
    );
    let stage = super::super::motion_render::MotionStage::output(
        composition.canvas_width * fit,
        composition.canvas_height * fit,
    );
    super::super::motion_render::draw_frozen_card(
        cr,
        &face,
        composition,
        stage,
        MotionTransform::default(),
        &appearance,
    );
    cr.restore().ok();
}

fn shadow_preset_area(preset: MotionSceneShadowPreset, session: &MotionSession) -> DrawingArea {
    let runtime = session.runtime.clone();
    swatch_area(
        43,
        38,
        move || runtime.borrow().motion.scene_shadow.preset == preset,
        move |cr, w, h| paint_shadow_preset_swatch(cr, preset, w, h),
    )
}

fn paint_shadow_preset_swatch(cr: &Context, preset: MotionSceneShadowPreset, w: f64, h: f64) {
    paint_preset_swatch(cr, w, h, 104.0, FrameStyle::Default, Some(preset));
}

/// animation clip. The five fill controls map one-to-one to the
/// `BackgroundFillType` cases and only mutate the compositor state.
pub(in crate::capture::editor::window) fn build_motion_appearance_panel(
    window: &ApplicationWindow,
    session: &MotionSession,
    preview: &DrawingArea,
    on_interact: Option<Rc<dyn Fn()>>,
) -> GtkBox {
    build_appearance_panel(window, session, preview, on_interact, None)
}

pub(in crate::capture::editor::window) fn build_static_appearance_panel(
    window: &ApplicationWindow,
    session: &MotionSession,
    preview: &DrawingArea,
    on_interact: Option<Rc<dyn Fn()>>,
    static_transform: GtkBox,
) -> GtkBox {
    build_appearance_panel(
        window,
        session,
        preview,
        on_interact,
        Some(static_transform),
    )
}

fn build_appearance_panel(
    window: &ApplicationWindow,
    session: &MotionSession,
    preview: &DrawingArea,
    on_interact: Option<Rc<dyn Fn()>>,
    static_transform: Option<GtkBox>,
) -> GtkBox {
    let motion_export = static_transform.is_none();
    let still_panel = static_transform.is_some();
    // Hand-painted diagrams on this panel need the same theme decision the
    // CSS surfaces get.
    let light_theme = !crate::capture::editor::ui_support::prefers_dark_glass_theme();
    // Static image editor: interacting with Appearance must arm the Background
    // tool so a later canvas click previews instead of drawing with a stale
    // Pen/Arrow/etc. Motion callers pass None (no static toolbar to sync).
    let notify_interact: Rc<dyn Fn()> = on_interact.unwrap_or_else(|| Rc::new(|| {}));
    let (
        initial_frame_style,
        initial_fill_type,
        initial_padding,
        initial_background_blur,
        initial_background_noise,
        initial_border_radius,
    ) = {
        let runtime = session.runtime.borrow();
        let appearance = &runtime.motion.appearance;
        (
            appearance.frame_style,
            appearance.background_fill_type.clone(),
            appearance.background_padding,
            appearance.background_blur,
            appearance.background_noise,
            appearance.border_radius,
        )
    };
    let root = GtkBox::new(Orientation::Vertical, 12);
    root.add_css_class("editor-inspector-placeholder-shell");
    root.add_css_class("editor-motion-inspector");
    root.add_css_class("editor-appearance-pages");
    root.set_hexpand(false);
    root.set_vexpand(false);
    // Any pointer interaction in Appearance deactivates the Static tool.
    // Mutating controls also notify explicitly for keyboard/popover edits.
    {
        let notify = notify_interact.clone();
        let capture = GestureClick::new();
        capture.set_propagation_phase(gtk4::PropagationPhase::Capture);
        capture.connect_pressed(move |_, _, _, _| notify());
        root.add_controller(capture);
    }

    // The panel's groups live behind text tabs at its top: the Background
    // page (fill source, padding and the card border) and a Style page keeping
    // frame, shadow and the export size together. Neither editor exposes a
    // Transform tab: the pose lives in the left Transform panel, so Static
    // stills only carry their Transform box as a hidden page a look can open.
    let page_stack = Stack::new();
    page_stack.set_vhomogeneous(false);
    // Homogeneous horizontally: every page takes the widest page's width
    // (Background's), so switching to Style does not shrink the panel.
    page_stack.set_hhomogeneous(true);
    let background_page = appearance_page(12);
    let style_page = appearance_page(18);
    let layout_page = appearance_page(12);
    page_stack.add_named(
        &background_page,
        Some(AppearanceTab::Background.page_name()),
    );
    page_stack.add_named(&style_page, Some(AppearanceTab::Style.page_name()));
    // The Transform page only exists to hold the still panel's pose box, which
    // a look opens directly; the tab that would reach it stays hidden.
    if still_panel {
        page_stack.add_named(&layout_page, Some(AppearanceTab::Transform.page_name()));
    }
    let (tab_strip, select_tab) = appearance_tab_strip(&page_stack, false);
    root.append(&tab_strip);
    root.append(&page_stack);

    // Fill-source tabs, matching the video editor's Background sidebar: one
    // pill tray that swaps the whole fill UI instead of stacking every source
    // into a single long scroll. Wired once the source stack exists below.
    let source_tabs = GtkBox::new(Orientation::Horizontal, 0);
    source_tabs.add_css_class("recording-editor-bg-tabs");
    // Natural widths instead of equal thirds: "Wallpapers" is much longer than
    // "Image" and would otherwise be truncated in the 210px content column.
    source_tabs.add_css_class("editor-motion-source-tabs");
    source_tabs.set_hexpand(true);
    let wallpapers_tab = motion_source_tab("Wallpapers");
    let custom_tab = motion_source_tab("Custom");
    let image_tab = motion_source_tab("Image");
    custom_tab.set_group(Some(&wallpapers_tab));
    image_tab.set_group(Some(&wallpapers_tab));
    wallpapers_tab.set_active(true);
    source_tabs.append(&wallpapers_tab);
    source_tabs.append(&custom_tab);
    source_tabs.append(&image_tab);

    // The Custom tab's summary: a swatch of the current fill plus its kind, the
    // same "Color — Edit" row the video editor shows. The editors themselves
    // live in the video editor's Custom Wallpaper popover, opened by the Edit
    // pill, so this row only ever summarizes.
    let summary_label = Label::new(Some(&t(
        if initial_fill_type == MotionBackgroundFillType::Gradient {
            "Gradient"
        } else {
            "Color"
        },
    )));
    let summary_swatch = DrawingArea::new();
    summary_swatch.add_css_class("recording-editor-bg-custom-swatch");
    summary_swatch.set_content_width(28);
    summary_swatch.set_content_height(28);
    summary_swatch.set_valign(Align::Center);
    summary_swatch.set_can_target(false);
    // Redraw the summary chip from the stored fill: a ramp for a gradient, the
    // flat color otherwise, plus the row's label. The popover calls this on
    // every change, so the row stays current while the card is open.
    let redraw_summary: Rc<dyn Fn()> = {
        let swatch = summary_swatch.clone();
        let label = summary_label.clone();
        let runtime = session.runtime.clone();
        Rc::new(move || {
            let (is_gradient, solid, gradient) = {
                let runtime = runtime.borrow();
                let appearance = &runtime.motion.appearance;
                (
                    appearance.background_fill_type == MotionBackgroundFillType::Gradient,
                    appearance.background_color,
                    appearance.gradient.clone(),
                )
            };
            label.set_text(&t(if is_gradient { "Gradient" } else { "Color" }));
            swatch.set_draw_func(move |_, cr, width, height| {
                let (w, h) = (f64::from(width), f64::from(height));
                motion_thumbnail_rounded_rectangle(cr, 0.5, 0.5, w - 1.0, h - 1.0, 7.0);
                if is_gradient {
                    let stops = gradient.draw_stops();
                    let ramp = gtk4::cairo::LinearGradient::new(0.0, 0.0, 0.0, h);
                    if let (Some(first), Some(last)) = (stops.first(), stops.last()) {
                        let rgba = |stop: &GradientStop| {
                            (
                                f64::from(stop.r) / 255.0,
                                f64::from(stop.g) / 255.0,
                                f64::from(stop.b) / 255.0,
                                f64::from(stop.a) / 255.0,
                            )
                        };
                        let (r, g, b, a) = rgba(first);
                        ramp.add_color_stop_rgba(0.0, r, g, b, a);
                        let (r, g, b, a) = rgba(last);
                        ramp.add_color_stop_rgba(1.0, r, g, b, a);
                    }
                    cr.set_source(&ramp).ok();
                } else {
                    cr.set_source_rgba(solid[0], solid[1], solid[2], solid[3]);
                }
                cr.fill_preserve().ok();
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.28);
                cr.set_line_width(1.0);
                cr.stroke().ok();
            });
            swatch.queue_draw();
        })
    };

    // Every wallpaper tile built for the Wallpapers page, kept so one place can
    // map the current fill onto the rings. The selected tile used to be
    // highlighted on click and never un-highlighted, so a tile stayed ringed
    // after the fill had moved to None, a custom fill, or an image. The video
    // editor's panel re-syncs the same way on every refresh.
    let wallpaper_tiles: Rc<RefCell<Vec<(PathBuf, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    let sync_wallpaper_tiles: Rc<dyn Fn()> = {
        let tiles = wallpaper_tiles.clone();
        let runtime = session.runtime.clone();
        Rc::new(move || {
            let selected = {
                let runtime = runtime.borrow();
                let appearance = &runtime.motion.appearance;
                if appearance.background_fill_type == MotionBackgroundFillType::Wallpaper {
                    appearance.wallpaper_image_name.clone()
                } else {
                    None
                }
            };
            for (path, tile) in tiles.borrow().iter() {
                let on = selected.as_deref() == Some(path.to_string_lossy().as_ref());
                if on {
                    tile.add_css_class("active-background-option");
                } else {
                    tile.remove_css_class("active-background-option");
                }
            }
        })
    };

    let background_section = GtkBox::new(Orientation::Vertical, 8);
    let background_heading = Label::new(Some(&t("Background")));
    background_heading.add_css_class("editor-background-section-title");
    background_heading.set_xalign(0.0);
    background_section.append(&background_heading);
    let none_button = Button::with_label(&t("None"));
    none_button.set_has_frame(false);
    none_button.set_hexpand(true);
    none_button.set_halign(Align::Fill);
    // The video editor's None row, class and all. Both Background panels clear
    // the fill from the same chrome, so the two editors stay in step and the
    // rule only has to be kept in one place.
    none_button.add_css_class("recording-editor-bg-none-row");
    if initial_fill_type == MotionBackgroundFillType::None {
        none_button.add_css_class("active-background-option");
    }
    none_button.connect_clicked({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let none_button = none_button.clone();
        let notify = notify_interact.clone();
        let sync = sync_wallpaper_tiles.clone();
        move |_| {
            notify();
            {
                let mut runtime = runtime.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.appearance.background_fill_type = MotionBackgroundFillType::None;
                runtime.backdrop_cache = None;
                runtime.preview_frame = None;
            }
            none_button.add_css_class("active-background-option");
            // Clearing the fill takes the ring off whichever tile held it.
            sync();
            preview.queue_draw();
        }
    });
    // The Custom fill's Color and Gradient pages are the video editor's Custom
    // Wallpaper popover, backed by Motion's own appearance fields through these
    // four closures.
    let fill_ops = FillOps {
        get_color: {
            let runtime = session.runtime.clone();
            Rc::new(move || {
                motion_rgb888(motion_rgba(
                    runtime.borrow().motion.appearance.background_color,
                ))
            })
        },
        set_color: {
            let runtime = session.runtime.clone();
            Rc::new(move |color: (u8, u8, u8)| {
                let mut runtime = runtime.borrow_mut();
                runtime.begin_motion_edit();
                let alpha = runtime.motion.appearance.background_color[3];
                runtime.motion.appearance.background_color = [
                    f64::from(color.0) / 255.0,
                    f64::from(color.1) / 255.0,
                    f64::from(color.2) / 255.0,
                    alpha,
                ];
                runtime.motion.appearance.background_fill_type = MotionBackgroundFillType::Color;
                runtime.motion.appearance.wallpaper_image_name = None;
                runtime.motion.appearance.custom_background_image = None;
                runtime.backdrop_cache = None;
                runtime.preview_frame = None;
            })
        },
        get_gradient: {
            let runtime = session.runtime.clone();
            Rc::new(move || runtime.borrow().motion.appearance.gradient.clone())
        },
        set_gradient: {
            let runtime = session.runtime.clone();
            Rc::new(move |gradient: VideoGradient| {
                let mut runtime = runtime.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.appearance.gradient = gradient.normalized();
                runtime.motion.appearance.background_fill_type = MotionBackgroundFillType::Gradient;
                runtime.motion.appearance.wallpaper_image_name = None;
                runtime.motion.appearance.custom_background_image = None;
                runtime.backdrop_cache = None;
                runtime.preview_frame = None;
            })
        },
    };
    // Every edit repaints the preview and refreshes the summary row.
    let fill_changed: Rc<dyn Fn()> = {
        let notify = notify_interact.clone();
        let preview = preview.clone();
        let none_button = none_button.clone();
        let redraw_summary = redraw_summary.clone();
        let sync = sync_wallpaper_tiles.clone();
        Rc::new(move || {
            notify();
            none_button.remove_css_class("active-background-option");
            // A hand-drawn fill is not a wallpaper, so no tile may stay ringed.
            sync();
            preview.queue_draw();
            redraw_summary();
        })
    };

    let wallpaper_catalog = motion_wallpaper_catalog_section(
        session,
        preview,
        &none_button,
        wallpaper_tiles.clone(),
        &sync_wallpaper_tiles,
        &notify_interact,
    );
    let image_section = motion_image_section(
        window,
        session,
        preview,
        &none_button,
        &sync_wallpaper_tiles,
        &notify_interact,
    );

    let padding = motion_reference_percent_slider("Padding", 0.0, 200.0, initial_padding);
    padding.connect_value_changed({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let notify = notify_interact.clone();
        move |slider| {
            notify();
            let mut runtime = runtime.borrow_mut();
            runtime.begin_motion_edit();
            runtime.motion.appearance.background_padding = slider.value();
            runtime.preview_frame = None;
            preview.queue_draw();
        }
    });
    let blur = motion_appearance_slider("Background blur", 0.0, 1.0, initial_background_blur, "%");
    blur.connect_value_changed({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let notify = notify_interact.clone();
        move |slider| {
            notify();
            let mut runtime = runtime.borrow_mut();
            runtime.begin_motion_edit();
            runtime.motion.appearance.background_blur = slider.value();
            runtime.backdrop_cache = None;
            runtime.preview_frame = None;
            preview.queue_draw();
        }
    });
    let noise =
        motion_appearance_slider("Background noise", 0.0, 1.0, initial_background_noise, "%");
    noise.connect_value_changed({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let notify = notify_interact.clone();
        move |slider| {
            notify();
            let mut runtime = runtime.borrow_mut();
            runtime.begin_motion_edit();
            runtime.motion.appearance.background_noise = slider.value();
            runtime.backdrop_cache = None;
            runtime.preview_frame = None;
            preview.queue_draw();
        }
    });
    // The wallpaper catalog is its own page so 70 thumbnails never push the
    // sliders (or the other tools below) off the bottom of the sidebar. The
    // frame keeps a fixed height: the tiles are attached a few frames apart, so
    // a viewport that sized itself to its (initially empty) content would open
    // one row tall and stay there.
    let wallpaper_page = GtkBox::new(Orientation::Vertical, 0);
    wallpaper_page.set_hexpand(true);
    let wallpaper_scroll = ScrolledWindow::builder()
        .hscrollbar_policy(PolicyType::Never)
        .vscrollbar_policy(PolicyType::Automatic)
        .propagate_natural_width(false)
        .propagate_natural_height(false)
        .height_request(WALLPAPER_PAGE_HEIGHT)
        .child(&wallpaper_catalog)
        .build();
    // The grid reopens at its first row every time the page shows; a
    // focus-driven scroll must not leave it parked rows down the catalog.
    wallpaper_scroll.connect_map(|scroll| {
        let scroll = scroll.clone();
        glib::idle_add_local_once(move || scroll.vadjustment().set_value(0.0));
    });
    wallpaper_page.append(&wallpaper_scroll);

    // One source at a time, chosen by the tab tray. This mirrors the video
    // editor's Background panel: tabs pick the fill source, and Padding/Radius
    // plus the tool groups below stay shared on every tab.
    let source_stack = Stack::new();
    source_stack.set_hhomogeneous(false);
    source_stack.set_vhomogeneous(false);

    // The Custom tab is a summary row, not the editors: Color/Gradient move
    // into a popover behind the Edit pill, so this panel stays as short as the
    // video editor's.
    let custom_page = GtkBox::new(Orientation::Vertical, 0);
    custom_page.set_hexpand(true);
    let custom_row = GtkBox::new(Orientation::Horizontal, 10);
    custom_row.add_css_class("recording-editor-bg-custom-row");
    custom_row.set_hexpand(true);
    summary_label.set_hexpand(true);
    summary_label.set_xalign(0.0);
    summary_label.set_valign(Align::Center);
    let custom_edit = Button::with_label(&t("Edit"));
    custom_edit.add_css_class("recording-editor-bg-custom-edit");
    custom_edit.set_has_frame(false);
    custom_edit.set_valign(Align::Center);
    custom_edit.set_tooltip_text(Some(&t("Edit custom fill")));
    custom_row.append(&summary_swatch);
    custom_row.append(&summary_label);
    custom_row.append(&custom_edit);
    custom_page.append(&custom_row);

    // The Edit pill opens the video editor's Custom Wallpaper popover, so the
    // two editors share one card, one Color page, and one Gradient editor.
    // Motion's fields sit behind the shared fill closures.
    let frame_background_color = fill_ops.set_color.clone();
    let frame_background_changed = fill_changed.clone();
    // A drag in the shared gradient editor repaints the preview every frame.
    // The flag only steers what those frames may skip: it touches no model,
    // and the bump retires any composite already queued against the old fill.
    let gradient_drag: Rc<dyn Fn(bool)> = Rc::new({
        let runtime = session.runtime.clone();
        let preview = preview.downgrade();
        move |active| {
            let mut runtime = runtime.borrow_mut();
            if runtime.gradient_drag_active == active {
                return;
            }
            runtime.gradient_drag_active = active;
            runtime.backdrop_cache = None;
            runtime.preview_frame = None;
            runtime.preview_content_gen = runtime.preview_content_gen.wrapping_add(1);
            drop(runtime);
            if let Some(preview) = preview.upgrade() {
                preview.queue_draw();
            }
        }
    });
    build_custom_fill_popover_with_eyedropper(
        &custom_page,
        &custom_edit,
        &t("Custom"),
        fill_ops,
        fill_changed,
        preview,
        gradient_drag,
    );

    let image_page = GtkBox::new(Orientation::Vertical, 6);
    image_page.append(&image_section);
    source_stack.add_named(&wallpaper_page, Some("wallpapers"));
    source_stack.add_named(&custom_page, Some("custom"));
    source_stack.add_named(&image_page, Some("image"));

    let show_source: Rc<dyn Fn(&str)> = {
        let source_stack = source_stack.clone();
        Rc::new(move |name| source_stack.set_visible_child_name(name))
    };
    for (tab, page) in [
        (&wallpapers_tab, "wallpapers"),
        (&custom_tab, "custom"),
        (&image_tab, "image"),
    ] {
        let show = show_source.clone();
        tab.connect_toggled(move |button| {
            if button.is_active() {
                show(page);
            }
        });
    }
    background_section.append(&source_tabs);
    background_section.append(&none_button);
    background_section.append(&source_stack);
    background_section.append(&padding.widget());
    background_section.append(&blur.widget());
    // The radius rounds the captured image card itself; the background scene
    // stays a full rectangle. It applies on top of the Style preset.
    // Late-bound handle so picking Liquid can also lift a sharp-corner card
    // onto a radius the glass highlights can play on (the Style tiles below
    // read it back on click).
    let radius_slider_slot: Rc<RefCell<Option<FillSlider>>> = Rc::new(RefCell::new(None));
    let radius = motion_reference_percent_slider("Radius", 0.0, 40.0, initial_border_radius);
    *radius_slider_slot.borrow_mut() = Some(radius.clone());
    radius.connect_value_changed({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let notify = notify_interact.clone();
        move |slider| {
            notify();
            let mut runtime = runtime.borrow_mut();
            runtime.begin_motion_edit();
            runtime.motion.appearance.border_radius = slider.value();
            runtime.preview_frame = None;
            preview.queue_draw();
        }
    });
    let radius_hint = appearance_hint("Border, padding and noise need a background.");
    background_section.append(&noise.widget());
    let blur_hint = appearance_hint("");
    background_section.append(&blur_hint);
    // Paint the Custom summary chip once so it is correct before any edit.
    redraw_summary();
    background_page.append(&background_section);
    let (export_quality, refresh_upscale) =
        export_quality_section(window, session, motion_export, notify_interact.clone());
    export_quality.add_tick_callback(move |_, _| {
        refresh_upscale();
        glib::ControlFlow::Continue
    });
    // Late-bound switch so a look can open the card it changed. Only the
    // still panel carries the Transform page, so only it wires the listener;
    // that page is shown directly, so a look has no revealer to open there.
    let shadow_reveal: RevealAction = Rc::new(RefCell::new(None));
    if let Some(static_transform) = static_transform {
        layout_page.append(&static_transform);
    }

    let shadow_section = appearance_section("Shadow");
    // One shadow, cast by the image onto the background. The image is the
    // window, so nothing is drawn across the scene on its own: every style is
    // the card's own silhouette, blurred and pushed away from the light.
    let shadow_syncing = Rc::new(Cell::new(false));
    let initial_shadow = {
        let runtime = session.runtime.borrow();
        runtime.motion.scene_shadow.clamped()
    };
    let shadow_card_short = card_short_edge(session);
    // The model is the shadow. The compositor's card-shadow fields are derived
    // from it here, so preview, still export and MP4 all read one description.
    let shadow_preset_areas: Rc<RefCell<Vec<DrawingArea>>> = Rc::new(RefCell::new(Vec::new()));
    let apply_shadow: Rc<dyn Fn(MotionSceneShadow)> = Rc::new({
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let shadow_preset_areas = shadow_preset_areas.clone();
        move |layer| {
            let (opacity, blur, offset) = layer.resolved(shadow_card_short);
            let mut runtime = runtime.borrow_mut();
            runtime.begin_motion_edit();
            runtime.motion.scene_shadow = layer;
            runtime.motion.appearance.shadow_opacity = opacity;
            runtime.motion.appearance.shadow_blur = blur;
            runtime.motion.appearance.shadow_position = offset;
            runtime.preview_frame = None;
            preview.queue_draw();
            for area in shadow_preset_areas.borrow().iter() {
                area.queue_draw();
            }
        }
    });
    let current_shadow: Rc<dyn Fn() -> MotionSceneShadow> = Rc::new({
        let runtime = session.runtime.clone();
        move || runtime.borrow().motion.scene_shadow.clamped()
    });

    let shadow_preset_buttons: Rc<RefCell<Vec<(MotionSceneShadowPreset, ToggleButton)>>> =
        Rc::new(RefCell::new(Vec::new()));
    // Preview tiles like the frame styles: card art inside the button, the
    // preset's name under it. The selected tile's ring is painted with the
    // preview, so the tiles re-draw whenever the layer changes.
    let preset_grid = Grid::new();
    preset_grid.set_column_homogeneous(true);
    preset_grid.set_column_spacing(2);
    preset_grid.set_hexpand(true);
    for (index, preset) in MotionSceneShadowPreset::ALL.iter().enumerate() {
        let preset = *preset;
        let cell = GtkBox::new(Orientation::Vertical, 4);
        cell.set_hexpand(true);
        cell.set_halign(Align::Fill);
        let button = ToggleButton::new();
        button.set_has_frame(false);
        button.set_hexpand(true);
        button.add_css_class("editor-frame-style-tile");
        button.set_tooltip_text(Some(&t(preset.label())));
        let area = shadow_preset_area(preset, session);
        shadow_preset_areas.borrow_mut().push(area.clone());
        button.set_child(Some(&area));
        button.set_active(initial_shadow.preset == preset);
        button.connect_toggled({
            let syncing = shadow_syncing.clone();
            let current = current_shadow.clone();
            let apply = apply_shadow.clone();
            let notify = notify_interact.clone();
            move |button| {
                if !button.is_active() || syncing.get() {
                    return;
                }
                notify();
                let mut layer = current();
                layer.select_preset(preset);
                apply(layer);
            }
        });
        if let Some((_, first)) = shadow_preset_buttons.borrow().first() {
            button.set_group(Some(first));
        }
        shadow_preset_buttons
            .borrow_mut()
            .push((preset, button.clone()));
        cell.append(&button);
        let label = Label::new(Some(&t(preset.label())));
        label.add_css_class("editor-frame-style-label");
        label.set_xalign(0.5);
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        label.set_max_width_chars(9);
        cell.append(&label);
        preset_grid.attach(&cell, index as i32, 0, 1, 1);
    }
    shadow_section.append(&preset_grid);

    let shadow_opacity = motion_appearance_slider("Opacity", 0.0, 1.0, initial_shadow.opacity, "%");
    shadow_opacity.connect_value_changed({
        let syncing = shadow_syncing.clone();
        let current = current_shadow.clone();
        let apply = apply_shadow.clone();
        let notify = notify_interact.clone();
        move |slider| {
            if syncing.get() {
                return;
            }
            notify();
            let mut layer = current();
            layer.opacity = slider.value();
            apply(layer);
        }
    });
    shadow_section.append(&shadow_opacity.widget());

    // Adjust Light: the pad's dot is the light. The shadow falls opposite it,
    // so a dot at the bottom left casts toward the top right.
    let light_title = Label::new(Some(&t("Adjust Light")));
    light_title.add_css_class("editor-background-section-title");
    light_title.add_css_class("editor-appearance-subtitle");
    light_title.set_xalign(0.0);
    shadow_section.append(&light_title);
    let light = Rc::new(Cell::new(initial_shadow.light));
    let light_pad = build_light_pad(
        light.clone(),
        {
            let notify = notify_interact.clone();
            move || notify()
        },
        {
            let current = current_shadow.clone();
            let apply = apply_shadow.clone();
            move |position| {
                let mut layer = current();
                layer.light = position;
                apply(layer);
            }
        },
    );
    light_pad.set_hexpand(true);
    shadow_section.append(&light_pad);
    // The shadow warning wears the same card as the Radius notice: it stays
    // until a background exists, whatever the preset or pose.
    let shadow_notice = GtkBox::new(Orientation::Vertical, 8);
    shadow_notice.add_css_class("editor-appearance-notice");
    let shadow_notice_row = GtkBox::new(Orientation::Horizontal, 8);
    let shadow_warning_mark = DrawingArea::new();
    shadow_warning_mark.set_content_width(18);
    shadow_warning_mark.set_content_height(18);
    shadow_warning_mark.set_can_target(false);
    shadow_warning_mark.set_valign(Align::Start);
    shadow_warning_mark.set_draw_func(|_, context, width, height| {
        let cx = f64::from(width) / 2.0;
        let cy = f64::from(height) / 2.0;
        context.arc(cx, cy, 8.0, 0.0, std::f64::consts::TAU);
        context.set_source_rgba(1.0, 0.698, 0.141, 1.0);
        context.fill().ok();
        context.set_source_rgba(0.16, 0.1, 0.02, 0.9);
        context.set_line_width(2.0);
        context.set_line_cap(gtk4::cairo::LineCap::Round);
        context.move_to(cx, cy - 4.5);
        context.line_to(cx, cy + 1.5);
        context.stroke().ok();
        context.arc(cx, cy + 4.5, 1.1, 0.0, std::f64::consts::TAU);
        context.fill().ok();
    });
    shadow_notice_row.append(&shadow_warning_mark);
    let shadow_notice_text = Label::new(Some(&t(
        "The shadow needs a background to show in the export.",
    )));
    shadow_notice_text.add_css_class("editor-appearance-notice-text");
    shadow_notice_text.set_hexpand(true);
    shadow_notice_text.set_xalign(0.0);
    shadow_notice_text.set_wrap(true);
    shadow_notice_row.append(&shadow_notice_text);
    shadow_notice.append(&shadow_notice_row);
    let shadow_add_background_btn = Button::with_label(&t("Add Background"));
    shadow_add_background_btn.add_css_class("editor-appearance-notice-action");
    shadow_add_background_btn.set_hexpand(true);
    shadow_add_background_btn.connect_clicked({
        let runtime = session.runtime.clone();
        let custom_tab = custom_tab.clone();
        let frame_background_color = frame_background_color.clone();
        let frame_background_changed = frame_background_changed.clone();
        move |_| {
            let color = motion_rgb888(motion_rgba(
                runtime.borrow().motion.appearance.background_color,
            ));
            frame_background_color(color);
            frame_background_changed();
            custom_tab.set_active(true);
        }
    });
    shadow_notice.append(&shadow_add_background_btn);
    shadow_section.append(&shadow_notice);

    let border_section = appearance_section("Style");
    let style_grid = Grid::new();
    style_grid.set_column_homogeneous(true);
    style_grid.set_column_spacing(4);
    style_grid.set_row_spacing(8);
    style_grid.set_hexpand(false);
    style_grid.set_halign(Align::Fill);
    let style_buttons: Rc<RefCell<Vec<(FrameStyle, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    let frame_areas: Rc<RefCell<Vec<DrawingArea>>> = Rc::new(RefCell::new(Vec::new()));
    {
        let style_buttons = style_buttons.clone();
        let frame_areas = frame_areas.clone();
        let radius_slider_slot = radius_slider_slot.clone();
        for (index, style) in FrameStyle::ALL.iter().enumerate() {
            let style = *style;
            let cell = GtkBox::new(Orientation::Vertical, 6);
            cell.set_hexpand(true);
            cell.set_halign(Align::Fill);
            let button = Button::new();
            button.set_has_frame(false);
            button.set_hexpand(true);
            button.add_css_class("editor-frame-style-tile");
            button.set_tooltip_text(Some(&t(style.label())));
            let area = frame_style_preset_area(style, session);
            frame_areas.borrow_mut().push(area.clone());
            button.set_child(Some(&area));
            if style == initial_frame_style {
                button.add_css_class("active-background-option");
            }
            style_buttons.borrow_mut().push((style, button.clone()));
            button.connect_clicked({
                let runtime = session.runtime.clone();
                let preview = preview.clone();
                let style_buttons = style_buttons.clone();
                let frame_areas = frame_areas.clone();
                let radius_slider_slot = radius_slider_slot.clone();
                let notify = notify_interact.clone();
                move |_| {
                    notify();
                    // Glass needs corners to catch the light: a sharp-corner
                    // card collapses the edge into flat hairlines (and the
                    // wide frost looks blunt). Lift a ~sharp card onto a
                    // glass-friendly radius; an explicit user radius is left
                    // alone. The slider sync must run AFTER the borrow below
                    // is released: set_value fires the radius listener
                    // synchronously, which borrows the same runtime.
                    let bump_radius = {
                        let mut runtime = runtime.borrow_mut();
                        runtime.begin_motion_edit();
                        let spec = style.spec();
                        runtime.motion.appearance.frame_style = style;
                        runtime.motion.appearance.border_thickness = spec.border_thickness;
                        runtime.motion.appearance.border_fill_color = [
                            spec.border_color.r,
                            spec.border_color.g,
                            spec.border_color.b,
                            spec.border_color.a,
                        ];
                        let bump = spec.liquid && runtime.motion.appearance.border_radius < 12.0;
                        if bump {
                            runtime.motion.appearance.border_radius = 20.0;
                        }
                        runtime.preview_frame = None;
                        preview.queue_draw();
                        bump
                    };
                    if bump_radius {
                        if let Some(slider) = radius_slider_slot.borrow().as_ref() {
                            slider.set_value(20.0);
                        }
                    }
                    for (candidate, btn) in style_buttons.borrow().iter() {
                        if *candidate == style {
                            btn.add_css_class("active-background-option");
                        } else {
                            btn.remove_css_class("active-background-option");
                        }
                    }
                    for area in frame_areas.borrow().iter() {
                        area.queue_draw();
                    }
                }
            });
            cell.append(&button);
            let label = Label::new(Some(&t(style.label())));
            label.add_css_class("editor-frame-style-label");
            label.set_xalign(0.5);
            label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            label.set_max_width_chars(9);
            cell.append(&label);
            style_grid.attach(&cell, (index % 3) as i32, (index / 3) as i32, 1, 1);
        }
    }
    border_section.append(&style_grid);
    style_page.append(&border_section);
    let style_divider = Separator::new(Orientation::Horizontal);
    style_divider.add_css_class("editor-appearance-divider");
    style_page.append(&style_divider);
    style_page.append(&shadow_section);

    // Border: the corner tray sets the radius slider in steps, the slider
    // itself stays the fine control, and the notice below it names the
    // missing background (with the button that adds one) while the radius
    // cannot apply.
    let border_heading = Label::new(Some(&t("Border")));
    border_heading.add_css_class("editor-background-section-title");
    border_heading.set_xalign(0.0);
    background_page.append(&border_heading);
    let corner_row = GtkBox::new(Orientation::Horizontal, 2);
    corner_row.add_css_class("editor-border-corner-row");
    corner_row.set_homogeneous(true);
    let corner_options: Rc<RefCell<Vec<(f64, Button)>>> = Rc::new(RefCell::new(Vec::new()));
    for (corner_label, corner_value) in [("Sharp", 0.0), ("Curved", 20.0), ("Round", 40.0)] {
        let cell = GtkBox::new(Orientation::Vertical, 2);
        cell.set_halign(Align::Center);
        let glyph = DrawingArea::new();
        glyph.set_content_width(28);
        glyph.set_content_height(18);
        glyph.set_can_target(false);
        glyph.set_draw_func(move |widget, context, width, height| {
            let color = widget.color();
            context.set_source_rgba(
                f64::from(color.red()),
                f64::from(color.green()),
                f64::from(color.blue()),
                f64::from(color.alpha()),
            );
            context.set_line_width(1.8);
            context.set_line_cap(gtk4::cairo::LineCap::Round);
            let cx = f64::from(width) - 6.0;
            let cy = 4.0;
            match corner_label {
                "Sharp" => {
                    context.move_to(cx - 16.0, cy);
                    context.line_to(cx, cy);
                    context.line_to(cx, cy + 12.0);
                }
                "Curved" => {
                    context.move_to(cx - 16.0, cy);
                    context.curve_to(cx - 3.0, cy, cx, cy + 3.0, cx, cy + 12.0);
                }
                _ => {
                    context.move_to(cx - 16.0, cy);
                    context.line_to(cx - 8.0, cy);
                    context.arc(cx - 8.0, cy + 8.0, 8.0, -FRAC_PI_2, 0.0);
                    context.line_to(cx, cy + 12.0);
                }
            }
            let _ = context.stroke();
        });
        cell.append(&glyph);
        let corner_text = Label::new(Some(&t(corner_label)));
        corner_text.set_xalign(0.5);
        cell.append(&corner_text);
        let button = Button::new();
        button.set_has_frame(false);
        button.set_hexpand(true);
        button.add_css_class("editor-border-corner-option");
        button.set_child(Some(&cell));
        if (initial_border_radius - corner_value).abs() < 0.5 {
            button.add_css_class("active-background-option");
        }
        corner_options
            .borrow_mut()
            .push((corner_value, button.clone()));
        button.connect_clicked({
            let notify = notify_interact.clone();
            let radius_slider_slot = radius_slider_slot.clone();
            let corner_options = corner_options.clone();
            move |_| {
                notify();
                if let Some(slider) = radius_slider_slot.borrow().as_ref() {
                    slider.set_value(corner_value);
                }
                for (candidate, btn) in corner_options.borrow().iter() {
                    if *candidate == corner_value {
                        btn.add_css_class("active-background-option");
                    } else {
                        btn.remove_css_class("active-background-option");
                    }
                }
            }
        });
        corner_row.append(&button);
    }
    background_page.append(&corner_row);
    background_page.append(&radius.widget());

    let radius_notice = GtkBox::new(Orientation::Vertical, 8);
    radius_notice.add_css_class("editor-appearance-notice");
    let notice_row = GtkBox::new(Orientation::Horizontal, 8);
    let warning_mark = DrawingArea::new();
    warning_mark.set_content_width(18);
    warning_mark.set_content_height(18);
    warning_mark.set_can_target(false);
    warning_mark.set_valign(Align::Start);
    warning_mark.set_draw_func(|_, context, width, height| {
        let cx = f64::from(width) / 2.0;
        let cy = f64::from(height) / 2.0;
        context.arc(cx, cy, 8.0, 0.0, std::f64::consts::TAU);
        context.set_source_rgba(1.0, 0.698, 0.141, 1.0);
        context.fill().ok();
        context.set_source_rgba(0.16, 0.1, 0.02, 0.9);
        context.set_line_width(2.0);
        context.set_line_cap(gtk4::cairo::LineCap::Round);
        context.move_to(cx, cy - 4.5);
        context.line_to(cx, cy + 1.5);
        context.stroke().ok();
        context.arc(cx, cy + 4.5, 1.1, 0.0, std::f64::consts::TAU);
        context.fill().ok();
    });
    notice_row.append(&warning_mark);
    radius_hint.remove_css_class("editor-select-inspector-hint");
    radius_hint.add_css_class("editor-appearance-notice-text");
    radius_hint.set_hexpand(true);
    notice_row.append(&radius_hint);
    radius_notice.append(&notice_row);
    let add_background_btn = Button::with_label(&t("Add Background"));
    add_background_btn.add_css_class("editor-appearance-notice-action");
    add_background_btn.set_hexpand(true);
    add_background_btn.connect_clicked({
        let runtime = session.runtime.clone();
        let custom_tab = custom_tab.clone();
        let frame_background_color = frame_background_color.clone();
        let frame_background_changed = frame_background_changed.clone();
        move |_| {
            let color = motion_rgb888(motion_rgba(
                runtime.borrow().motion.appearance.background_color,
            ));
            frame_background_color(color);
            frame_background_changed();
            custom_tab.set_active(true);
        }
    });
    radius_notice.append(&add_background_btn);
    background_page.append(&radius_notice);

    // Frame section: collapsed W/H inputs plus an expandable ratio grid.
    // Collapsed shows the output size for Motion (original dims for Static's
    // Standard frame) and an arrow reveals aspect-correct shape tiles.
    // The 3-column grid is sized to the fixed sidebar width so expanding
    // never widens the panel. Selection paints only on the diagram itself.
    fn frame_ratio_shape(
        aspect: f64,
        selected: Rc<Cell<bool>>,
        light: bool,
        scale: f64,
    ) -> (DrawingArea, Rc<Cell<bool>>) {
        const MAX_W: f64 = 44.0;
        const MAX_H: f64 = 46.0;
        let corner_radius: f64 = if scale > 1.0 { 18.0 } else { 9.0 };
        let (w, h) = if aspect >= 1.0 {
            let w = MAX_W * scale;
            (w, (w / aspect).max(10.0))
        } else {
            let h = MAX_H * scale;
            ((h * aspect).max(10.0), h)
        };
        // The slot keeps every tile one width so a row's shapes stay centred
        // over their labels, but its height is the shape's own, so a landscape
        // tile does not carry an empty band above it.
        let (slot_w, slot_h) = ((MAX_W * scale).ceil(), h.ceil());
        let area = DrawingArea::new();
        area.set_content_width(slot_w as i32);
        area.set_content_height(slot_h as i32);
        area.set_can_target(false);
        area.set_hexpand(false);
        area.set_halign(Align::Center);
        area.set_valign(Align::Center);
        area.add_css_class("editor-frame-tile-shape");
        let highlight = Rc::new(Cell::new(false));
        let lit_flag = highlight.clone();
        area.set_draw_func(move |_, cr, width, height| {
            let is_selected = selected.get();
            let is_lit = lit_flag.get();
            // Pixel-aligned so the 1px edge stays crisp at any scale.
            let x = ((f64::from(width) - w) / 2.0).round() + 0.5;
            let y = ((f64::from(height) - h) / 2.0).round() + 0.5;
            let (w, h) = (w.round() - 1.0, h.round() - 1.0);
            // Match the popover's circular corners without turning narrow ratios into pills.
            let radius = corner_radius.min(w.min(h) * 0.3);
            let outline = |cr: &Context, x: f64, y: f64, w: f64, h: f64, r: f64| {
                cr.new_sub_path();
                for (cx, cy, start) in [
                    (x + w - r, y + r, -std::f64::consts::FRAC_PI_2),
                    (x + w - r, y + h - r, 0.0),
                    (x + r, y + h - r, std::f64::consts::FRAC_PI_2),
                    (x + r, y + r, std::f64::consts::PI),
                ] {
                    cr.arc(cx, cy, r, start, start + std::f64::consts::FRAC_PI_2);
                }
                cr.close_path();
            };
            // The tiles sit directly on the panel surface, which is light in
            // the light theme, so the diagram has to invert with it.
            let tone = if light { 0.07 } else { 1.0 };
            let fill = match (is_selected, is_lit) {
                (true, true) => 0.12,
                (true, false) => 0.11,
                (false, true) => 0.13,
                (false, false) => 0.06,
            };
            let edge = if is_lit {
                0.30
            } else if light {
                0.12
            } else {
                0.10
            };
            outline(cr, x, y, w, h, radius);
            cr.set_source_rgba(tone, tone, tone, fill);
            cr.fill_preserve().ok();
            cr.set_source_rgba(tone, tone, tone, edge);
            cr.set_line_width(1.0);
            cr.stroke().ok();
            if is_selected {
                cr.set_source_rgb(1.0, 0.404, 0.051);
                cr.set_line_width(2.0);
                outline(
                    cr,
                    x + 0.5,
                    y + 0.5,
                    w - 1.0,
                    h - 1.0,
                    (radius - 0.5).max(0.0),
                );
                cr.stroke().ok();
            }
        });
        (area, highlight)
    }
    let frame_section = motion_appearance_body();
    // The still editor's frame picker is a wide popover, so its ratio shapes
    // are drawn about twice the sidebar's size.
    let frame_tile_scale = if still_panel { 1.75 } else { 1.0 };
    let initial_frame: MotionFrame = {
        let runtime = session.runtime.borrow();
        runtime.motion.frame.clone()
    };
    let (initial_out_w, initial_out_h) =
        appearance_frame_size(&session.runtime.borrow(), motion_export);
    // (preset, aspect, selected flag, shape area, button) for diagram-only sync.
    let frame_tiles: Rc<
        RefCell<Vec<(MotionFramePreset, f64, Rc<Cell<bool>>, DrawingArea, Button)>>,
    > = Rc::new(RefCell::new(Vec::new()));
    // Single-select by exact preset: each tile owns one preset (social sizes
    // carry fixed pixel dims), so only the picked tile strokes. Legacy files
    // that persist a bare ratio fall back to the matching generic tile.
    let sync_frame_selection = {
        let frame_tiles = frame_tiles.clone();
        Rc::new(move |frame: &MotionFrame| {
            let mut exact_hit = false;
            for (preset, _, _, _, button) in frame_tiles.borrow().iter() {
                button.remove_css_class("active-background-option");
                if *preset == frame.preset {
                    exact_hit = true;
                }
            }
            if exact_hit {
                for (preset, _, flag, area, _) in frame_tiles.borrow().iter() {
                    let active = *preset == frame.preset;
                    flag.set(active);
                    area.queue_draw();
                }
                return;
            }
            // No exact tile (Standard, Custom, or a legacy bare ratio):
            // highlight at most one generic twin so old files still read.
            let current_aspect = frame.effective_aspect();
            let is_fixed = !matches!(
                frame.preset,
                MotionFramePreset::Standard | MotionFramePreset::Custom
            );
            let mut fallback: Option<MotionFramePreset> = None;
            if is_fixed {
                for (preset, _, _, _, _) in frame_tiles.borrow().iter() {
                    let is_generic = matches!(
                        preset,
                        MotionFramePreset::SixteenNine
                            | MotionFramePreset::ThreeTwo
                            | MotionFramePreset::FourThree
                            | MotionFramePreset::FiveFour
                            | MotionFramePreset::OneOne
                            | MotionFramePreset::FourFive
                            | MotionFramePreset::ThreeFour
                            | MotionFramePreset::TwoThree
                            | MotionFramePreset::NineSixteen
                            | MotionFramePreset::TenTwentyOne
                    );
                    if !is_generic {
                        continue;
                    }
                    match (current_aspect, preset.aspect()) {
                        (Some(a), Some(b)) if (a - b).abs() < 0.01 => {
                            fallback = Some(*preset);
                            break;
                        }
                        _ => {}
                    }
                }
            }
            for (preset, _, flag, area, _) in frame_tiles.borrow().iter() {
                flag.set(fallback == Some(*preset));
                area.queue_draw();
            }
        })
    };
    let w_entry = Entry::new();
    w_entry.set_text(&initial_out_w.to_string());
    w_entry.set_width_chars(4);
    w_entry.set_max_width_chars(4);
    w_entry.set_hexpand(true);
    w_entry.set_halign(Align::Fill);
    w_entry.add_css_class("editor-frame-dim-entry");
    w_entry.set_tooltip_text(Some(&t("Frame width in pixels")));
    w_entry.set_editable(motion_export);
    w_entry.set_focusable(motion_export);
    let h_entry = Entry::new();
    h_entry.set_text(&initial_out_h.to_string());
    h_entry.set_width_chars(4);
    h_entry.set_max_width_chars(4);
    h_entry.set_hexpand(true);
    h_entry.set_halign(Align::Fill);
    h_entry.add_css_class("editor-frame-dim-entry");
    h_entry.set_tooltip_text(Some(&t("Frame height in pixels")));
    h_entry.set_editable(motion_export);
    h_entry.set_focusable(motion_export);
    let frame_size_hint = appearance_hint(if motion_export {
        "Custom sizes use even pixels. Sizes over a 1920-pixel long edge are scaled down."
    } else {
        "Image presets change the aspect ratio, not a fixed pixel size. W/H shows the export size. Click the selected preset again to reset."
    });
    // The still editor's popover lets the tiles speak for themselves.
    frame_size_hint.set_visible(!still_panel);
    frame_section.append(&frame_size_hint);
    let frame_error = appearance_hint("");
    frame_error.set_visible(false);
    frame_section.append(&frame_error);
    if !motion_export {
        w_entry.set_tooltip_text(Some(&t(
            "Image export width; select a preset to change the aspect ratio",
        )));
        h_entry.set_tooltip_text(Some(&t(
            "Image export height; select a preset to change the aspect ratio",
        )));
    }
    // Clicking the active tile toggles back to Standard (original canvas),
    // so no separate Original button is needed. Toggle is exact-preset:
    // same-aspect social sizes switch size instead of resetting.
    let apply_preset: Rc<dyn Fn(MotionFramePreset)> = {
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let w_entry = w_entry.clone();
        let h_entry = h_entry.clone();
        let sync_frame_selection = sync_frame_selection.clone();
        let notify = notify_interact.clone();
        let frame_error = frame_error.clone();
        Rc::new(move |preset| {
            frame_error.set_visible(false);
            notify();
            let (frame, display) = {
                let mut runtime = runtime.borrow_mut();
                let should_reset = runtime.motion.frame.preset == preset;
                runtime.begin_motion_edit();
                if should_reset {
                    runtime.motion.frame.preset = MotionFramePreset::Standard;
                } else {
                    runtime.motion.frame.preset = preset;
                }
                runtime.backdrop_cache = None;
                // Instant feedback like background picks: don't show the old
                // worker frame while the new aspect renders.
                runtime.preview_frame = None;
                let frame = runtime.motion.frame.clone();
                let display = appearance_frame_size(&runtime, motion_export);
                (frame, display)
            };
            preview.queue_draw();
            sync_frame_selection(&frame);
            if !motion_export {
                return;
            }
            let (w, h) = display;
            if w_entry.text().as_str() != w.to_string() {
                w_entry.set_text(&w.to_string());
            }
            if h_entry.text().as_str() != h.to_string() {
                h_entry.set_text(&h.to_string());
            }
        })
    };
    let apply_custom: Rc<dyn Fn()> = {
        let runtime = session.runtime.clone();
        let preview = preview.clone();
        let w_entry = w_entry.clone();
        let h_entry = h_entry.clone();
        let sync_frame_selection = sync_frame_selection.clone();
        let notify = notify_interact.clone();
        let frame_error = frame_error.clone();
        Rc::new(move || {
            if !motion_export {
                return;
            }
            notify();
            fn parse_dim(text: &str) -> Option<u32> {
                text.trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|v| *v >= 16 && *v <= 7680)
            }
            let w_text = w_entry.text().to_string();
            let h_text = h_entry.text().to_string();
            let (Some(w), Some(h)) = (parse_dim(&w_text), parse_dim(&h_text)) else {
                frame_error.set_text(&t("That size was not applied. Width and height must be between 16 and 7680 pixels."));
                frame_error.set_visible(true);
                return;
            };
            frame_error.set_visible(false);
            let frame = {
                let mut runtime = runtime.borrow_mut();
                if runtime.motion.frame.preset == MotionFramePreset::Custom
                    && runtime.motion.frame.custom_width == w
                    && runtime.motion.frame.custom_height == h
                {
                    return;
                }
                runtime.begin_motion_edit();
                runtime.motion.frame.preset = MotionFramePreset::Custom;
                runtime.motion.frame.custom_width = w;
                runtime.motion.frame.custom_height = h;
                runtime.backdrop_cache = None;
                runtime.preview_frame = None;
                runtime.motion.frame.clone()
            };
            preview.queue_draw();
            sync_frame_selection(&frame);
            let (out_w, out_h) = frame.output_size();
            if w_entry.text().as_str() != out_w.to_string() {
                w_entry.set_text(&out_w.to_string());
            }
            if h_entry.text().as_str() != out_h.to_string() {
                h_entry.set_text(&out_h.to_string());
            }
        })
    };
    {
        let apply_custom = apply_custom.clone();
        w_entry.connect_activate(move |_| apply_custom());
    }
    {
        let apply_custom = apply_custom.clone();
        h_entry.connect_activate(move |_| apply_custom());
    }
    {
        let focus = gtk4::EventControllerFocus::new();
        let apply_custom = apply_custom.clone();
        focus.connect_leave(move |_| apply_custom());
        w_entry.add_controller(focus);
    }
    {
        let focus = gtk4::EventControllerFocus::new();
        let apply_custom = apply_custom.clone();
        focus.connect_leave(move |_| apply_custom());
        h_entry.add_controller(focus);
    }
    if motion_export {
        root.add_tick_callback({
            let runtime = session.runtime.clone();
            let w_entry = w_entry.clone();
            let h_entry = h_entry.clone();
            move |_, _| {
                if !w_entry
                    .state_flags()
                    .contains(gtk4::StateFlags::FOCUS_WITHIN)
                    && !h_entry
                        .state_flags()
                        .contains(gtk4::StateFlags::FOCUS_WITHIN)
                {
                    let (width, height) = appearance_frame_size(&runtime.borrow(), true);
                    if w_entry.text().as_str() != width.to_string() {
                        w_entry.set_text(&width.to_string());
                    }
                    if h_entry.text().as_str() != height.to_string() {
                        h_entry.set_text(&height.to_string());
                    }
                }
                glib::ControlFlow::Continue
            }
        });
    } else {
        root.add_tick_callback({
            let source_state = session.source_state.clone();
            let w_entry = w_entry.clone();
            let h_entry = h_entry.clone();
            move |_, _| {
                if let Some(source) = source_state.borrow().as_ref() {
                    let state = source.lock().unwrap();
                    let (width, height) = state.export_dimensions(state.source_upscale);
                    if w_entry.text().as_str() != width.to_string() {
                        w_entry.set_text(&width.to_string());
                    }
                    if h_entry.text().as_str() != height.to_string() {
                        h_entry.set_text(&height.to_string());
                    }
                }
                glib::ControlFlow::Continue
            }
        });
    }
    let dim_row = GtkBox::new(Orientation::Horizontal, 6);
    dim_row.add_css_class("editor-frame-dim-row");
    dim_row.set_hexpand(false);
    dim_row.set_halign(Align::Fill);
    let w_pill = GtkBox::new(Orientation::Horizontal, 6);
    w_pill.add_css_class("editor-frame-dim-pill");
    w_pill.set_hexpand(true);
    w_pill.set_halign(Align::Fill);
    let w_unit = Label::new(Some("W"));
    w_unit.add_css_class("editor-frame-dim-unit");
    w_unit.set_hexpand(false);
    w_pill.append(&w_unit);
    w_pill.append(&w_entry);
    let h_pill = GtkBox::new(Orientation::Horizontal, 6);
    h_pill.add_css_class("editor-frame-dim-pill");
    h_pill.set_hexpand(true);
    h_pill.set_halign(Align::Fill);
    let h_unit = Label::new(Some("H"));
    h_unit.add_css_class("editor-frame-dim-unit");
    h_unit.set_hexpand(false);
    h_pill.append(&h_unit);
    h_pill.append(&h_entry);
    let expand_button = Button::with_label("\u{2304}");
    expand_button.set_has_frame(false);
    expand_button.add_css_class("editor-frame-expand-button");
    expand_button.set_tooltip_text(Some(&t("More frame sizes")));
    expand_button.set_hexpand(false);
    expand_button.set_halign(Align::Center);
    expand_button.set_valign(Align::Center);
    dim_row.append(&w_pill);
    dim_row.append(&h_pill);
    dim_row.append(&expand_button);
    let frame_revealer = Revealer::new();
    frame_revealer.set_reveal_child(false);
    frame_revealer.set_transition_type(gtk4::RevealerTransitionType::SlideDown);
    frame_revealer.set_transition_duration(120);
    frame_revealer.set_hexpand(false);
    frame_revealer.set_halign(Align::Fill);
    let frame_expanded = GtkBox::new(Orientation::Vertical, 10);
    frame_expanded.add_css_class("editor-frame-expanded");
    frame_expanded.set_hexpand(false);
    frame_expanded.set_halign(Align::Fill);
    frame_revealer.set_child(Some(&frame_expanded));
    {
        let frame_revealer = frame_revealer.clone();
        let notify = notify_interact.clone();
        expand_button.clone().connect_clicked(move |button| {
            notify();
            let revealed = frame_revealer.reveals_child();
            frame_revealer.set_reveal_child(!revealed);
            button.set_label(if revealed { "\u{2304}" } else { "\u{2303}" });
        });
    }
    // Local tile builder: shape plus one or two centered labels, fixed to
    // the sidebar width via small max widths and ellipsis. Selection lives
    // on the diagram draw, not the button chrome.
    let build_ratio_tile = {
        let frame_tiles = frame_tiles.clone();
        let apply_preset = apply_preset.clone();
        move |preset: MotionFramePreset,
              aspect: f64,
              line1: String,
              line2: Option<String>,
              tooltip: String|
              -> Button {
            let button = Button::new();
            button.set_has_frame(false);
            button.add_css_class("editor-frame-tile");
            let tooltip = if motion_export {
                tooltip
            } else {
                let ratio =
                    super::super::background_panel::frame_preset_to_crop_ratio(&MotionFrame {
                        preset,
                        ..MotionFrame::default()
                    });
                tfmt(
                    "{name}: {ratio} image aspect ratio",
                    &[("name", &line1), ("ratio", ratio.label())],
                )
            };
            button.set_tooltip_text(Some(&tooltip));
            button.update_property(&[gtk4::accessible::Property::Label(&tooltip)]);
            button.set_hexpand(false);
            button.set_halign(Align::Center);
            // Labels sit on one baseline per row; the shapes above them do not
            // share a height, so each tile hangs from the row's bottom edge.
            button.set_valign(Align::End);
            let cell = GtkBox::new(Orientation::Vertical, 4);
            cell.set_hexpand(false);
            cell.set_halign(Align::Center);
            cell.add_css_class("editor-frame-tile-cell");
            let selected: Rc<Cell<bool>> = Rc::new(Cell::new(false));
            let (shape, highlight) =
                frame_ratio_shape(aspect, selected.clone(), light_theme, frame_tile_scale);
            // Hover and keyboard focus light the diagram only, so the shape
            // reads the parent button's state instead of owning a background.
            {
                let shape = shape.clone();
                button.connect_state_flags_changed(move |button, _| {
                    let flags = button.state_flags();
                    let lit = flags.contains(gtk4::StateFlags::PRELIGHT)
                        || flags.contains(gtk4::StateFlags::FOCUS_VISIBLE);
                    if highlight.replace(lit) != lit {
                        shape.queue_draw();
                    }
                });
            }
            cell.append(&shape);
            let top = Label::new(Some(&line1));
            top.add_css_class("editor-frame-tile-label");
            top.set_xalign(0.5);
            top.set_halign(Align::Center);
            top.set_hexpand(false);
            top.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            top.set_max_width_chars(8);
            cell.append(&top);
            if let Some(second) = line2 {
                let bottom = Label::new(Some(&second));
                bottom.add_css_class("editor-frame-tile-sublabel");
                bottom.set_xalign(0.5);
                bottom.set_halign(Align::Center);
                bottom.set_hexpand(false);
                bottom.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                bottom.set_max_width_chars(8);
                cell.append(&bottom);
            }
            button.set_child(Some(&cell));
            {
                let apply_preset = apply_preset.clone();
                button.connect_clicked(move |_| apply_preset(preset));
            }
            frame_tiles
                .borrow_mut()
                .push((preset, aspect, selected, shape, button.clone()));
            button
        }
    };
    let generic_grid = Grid::new();
    generic_grid.add_css_class("editor-frame-grid");
    generic_grid.set_column_homogeneous(true);
    generic_grid.set_row_homogeneous(false);
    generic_grid.set_column_spacing(6);
    generic_grid.set_row_spacing(8);
    generic_grid.set_hexpand(false);
    generic_grid.set_halign(Align::Fill);
    let generic_ratios: [(MotionFramePreset, f64, &str, &str); 9] = [
        (
            MotionFramePreset::SixteenNine,
            16.0 / 9.0,
            "16:9",
            "Widescreen 16:9 output",
        ),
        (
            MotionFramePreset::ThreeTwo,
            3.0 / 2.0,
            "3:2",
            "Photo 3:2 output",
        ),
        (
            MotionFramePreset::FourThree,
            4.0 / 3.0,
            "4:3",
            "Fullscreen 4:3 output",
        ),
        (
            MotionFramePreset::FiveFour,
            5.0 / 4.0,
            "5:4",
            "Large format 5:4 output",
        ),
        (MotionFramePreset::OneOne, 1.0, "1:1", "Square 1:1 output"),
        (
            MotionFramePreset::FourFive,
            4.0 / 5.0,
            "4:5",
            "Portrait 4:5 output",
        ),
        (
            MotionFramePreset::ThreeFour,
            3.0 / 4.0,
            "3:4",
            "Portrait 3:4 output",
        ),
        (
            MotionFramePreset::TwoThree,
            2.0 / 3.0,
            "2:3",
            "Portrait 2:3 output",
        ),
        (
            MotionFramePreset::NineSixteen,
            9.0 / 16.0,
            "9:16",
            "Vertical 9:16 output",
        ),
    ];
    for (index, (preset, aspect, label, tip)) in generic_ratios.into_iter().enumerate() {
        let tile = build_ratio_tile(preset, aspect, t(label), None, t(tip));
        let col = (index % 3) as i32;
        let row = (index / 3) as i32;
        generic_grid.attach(&tile, col, row, 1, 1);
    }
    frame_expanded.append(&generic_grid);
    let sep_one = Separator::new(Orientation::Horizontal);
    sep_one.add_css_class("editor-frame-separator");
    sep_one.set_hexpand(false);
    sep_one.set_halign(Align::Fill);
    frame_expanded.append(&sep_one);
    let instagram_header = Label::new(Some(&t("Instagram")));
    instagram_header.add_css_class("editor-frame-subheader");
    instagram_header.set_xalign(0.0);
    instagram_header.set_halign(Align::Fill);
    instagram_header.set_hexpand(false);
    instagram_header.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    frame_expanded.append(&instagram_header);
    let instagram_grid = Grid::new();
    instagram_grid.add_css_class("editor-frame-grid");
    instagram_grid.set_column_homogeneous(true);
    instagram_grid.set_row_homogeneous(false);
    instagram_grid.set_column_spacing(6);
    instagram_grid.set_row_spacing(8);
    instagram_grid.set_hexpand(false);
    instagram_grid.set_halign(Align::Fill);
    let instagram_tiles: [(MotionFramePreset, f64, &str, &str, &str); 3] = [
        (
            MotionFramePreset::InstagramPost,
            1.0,
            "Post",
            "1:1",
            "Instagram Post 1080x1080",
        ),
        (
            MotionFramePreset::InstagramPortrait,
            4.0 / 5.0,
            "Portrait",
            "4:5",
            "Instagram Portrait 1080x1350",
        ),
        (
            MotionFramePreset::InstagramStory,
            9.0 / 16.0,
            "Story",
            "9:16",
            "Instagram Story 1080x1920",
        ),
    ];
    for (index, (preset, aspect, name, ratio, tip)) in instagram_tiles.into_iter().enumerate() {
        let tile = build_ratio_tile(preset, aspect, t(name), Some(t(ratio)), t(tip));
        instagram_grid.attach(&tile, index as i32, 0, 1, 1);
    }
    frame_expanded.append(&instagram_grid);
    let sep_two = Separator::new(Orientation::Horizontal);
    sep_two.add_css_class("editor-frame-separator");
    sep_two.set_hexpand(false);
    sep_two.set_halign(Align::Fill);
    frame_expanded.append(&sep_two);
    let twitter_header = Label::new(Some(&t("Twitter")));
    twitter_header.add_css_class("editor-frame-subheader");
    twitter_header.set_xalign(0.0);
    twitter_header.set_halign(Align::Fill);
    twitter_header.set_hexpand(false);
    twitter_header.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    frame_expanded.append(&twitter_header);
    let twitter_grid = Grid::new();
    twitter_grid.add_css_class("editor-frame-grid");
    twitter_grid.set_column_homogeneous(true);
    twitter_grid.set_row_homogeneous(false);
    twitter_grid.set_column_spacing(6);
    twitter_grid.set_row_spacing(8);
    twitter_grid.set_hexpand(false);
    twitter_grid.set_halign(Align::Fill);
    let twitter_tiles: [(MotionFramePreset, f64, &str, &str, &str); 2] = [
        (
            MotionFramePreset::TwitterTweet,
            16.0 / 9.0,
            "Tweet",
            "16:9",
            "Twitter Tweet 1200x675",
        ),
        (
            MotionFramePreset::TwitterCover,
            3.0,
            "Cover",
            "3:1",
            "Twitter Cover 1500x500",
        ),
    ];
    for (index, (preset, aspect, name, ratio, tip)) in twitter_tiles.into_iter().enumerate() {
        let tile = build_ratio_tile(preset, aspect, t(name), Some(t(ratio)), t(tip));
        twitter_grid.attach(&tile, index as i32, 0, 1, 1);
    }
    frame_expanded.append(&twitter_grid);
    let sep_three = Separator::new(Orientation::Horizontal);
    sep_three.add_css_class("editor-frame-separator");
    sep_three.set_hexpand(false);
    sep_three.set_halign(Align::Fill);
    frame_expanded.append(&sep_three);
    let youtube_header = Label::new(Some(&t("YouTube")));
    youtube_header.add_css_class("editor-frame-subheader");
    youtube_header.set_xalign(0.0);
    youtube_header.set_halign(Align::Fill);
    youtube_header.set_hexpand(false);
    youtube_header.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    frame_expanded.append(&youtube_header);
    let youtube_grid = Grid::new();
    youtube_grid.add_css_class("editor-frame-grid");
    youtube_grid.set_column_homogeneous(true);
    youtube_grid.set_row_homogeneous(false);
    youtube_grid.set_column_spacing(6);
    youtube_grid.set_row_spacing(8);
    youtube_grid.set_hexpand(false);
    youtube_grid.set_halign(Align::Fill);
    let youtube_tiles: [(MotionFramePreset, f64, &str, &str, &str); 3] = [
        (
            MotionFramePreset::YouTubeBanner,
            16.0 / 9.0,
            "Banner",
            "16:9",
            "YouTube Banner 2560x1440",
        ),
        (
            MotionFramePreset::YouTubeThumbnail,
            16.0 / 9.0,
            "Thumbnail",
            "16:9",
            "YouTube Thumbnail 1280x720",
        ),
        (
            MotionFramePreset::YouTubeVideo,
            16.0 / 9.0,
            "Video",
            "16:9",
            "YouTube Video 1920x1080",
        ),
    ];
    for (index, (preset, aspect, name, ratio, tip)) in youtube_tiles.into_iter().enumerate() {
        let tile = build_ratio_tile(preset, aspect, t(name), Some(t(ratio)), t(tip));
        youtube_grid.attach(&tile, index as i32, 0, 1, 1);
    }
    frame_expanded.append(&youtube_grid);
    let sep_four = Separator::new(Orientation::Horizontal);
    sep_four.add_css_class("editor-frame-separator");
    sep_four.set_hexpand(false);
    sep_four.set_halign(Align::Fill);
    frame_expanded.append(&sep_four);
    let pinterest_header = Label::new(Some(&t("Pinterest")));
    pinterest_header.add_css_class("editor-frame-subheader");
    pinterest_header.set_xalign(0.0);
    pinterest_header.set_halign(Align::Fill);
    pinterest_header.set_hexpand(false);
    pinterest_header.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    frame_expanded.append(&pinterest_header);
    let pinterest_grid = Grid::new();
    pinterest_grid.add_css_class("editor-frame-grid");
    pinterest_grid.set_column_homogeneous(true);
    pinterest_grid.set_row_homogeneous(false);
    pinterest_grid.set_column_spacing(6);
    pinterest_grid.set_row_spacing(8);
    pinterest_grid.set_hexpand(false);
    pinterest_grid.set_halign(Align::Fill);
    let pinterest_tiles: [(MotionFramePreset, f64, &str, &str, &str); 3] = [
        (
            MotionFramePreset::PinterestLong,
            10.0 / 21.0,
            "Long",
            "10:21",
            "Pinterest Long 1000x2100",
        ),
        (
            MotionFramePreset::PinterestOptimal,
            2.0 / 3.0,
            "Optimal",
            "2:3",
            "Pinterest Optimal 1000x1500",
        ),
        (
            MotionFramePreset::PinterestSquare,
            1.0,
            "Square",
            "1:1",
            "Pinterest Square 1000x1000",
        ),
    ];
    for (index, (preset, aspect, name, ratio, tip)) in pinterest_tiles.into_iter().enumerate() {
        let tile = build_ratio_tile(preset, aspect, t(name), Some(t(ratio)), t(tip));
        pinterest_grid.attach(&tile, index as i32, 0, 1, 1);
    }
    frame_expanded.append(&pinterest_grid);
    sync_frame_selection(&initial_frame);
    frame_section.append(&dim_row);
    frame_section.append(&frame_revealer);
    let frame_row = if still_panel {
        let body = GtkBox::new(Orientation::Vertical, 10);
        body.add_css_class("editor-frame-popover-body");
        // Focusable so the popover can hold focus itself on open, rather than
        // dropping the caret into the width field.
        body.set_focusable(true);
        body.append(&frame_section);
        frame_revealer.set_reveal_child(true);
        expand_button.set_visible(false);
        body
    } else {
        motion_disclosure_row("Frame", &frame_section)
    };
    if still_panel {
        // A look opens the cards it changed and closes the ones it left alone,
        // so the hand-off from the canvas to the panel is visible without
        // hunting through collapsed rows. A chevron click still wins until the
        // next look. Style has no card of its own any more: its page opens.
        let select_tab = select_tab.clone();
        session.set_look_panel_listener(Rc::new(move |panels| {
            if panels.style {
                select_tab(AppearanceTab::Style);
            }
            if panels.transform {
                select_tab(AppearanceTab::Transform);
            }
            for (reveal, open) in [(&shadow_reveal, panels.shadow)] {
                let set_open = reveal.borrow().clone();
                if let Some(set_open) = set_open {
                    set_open(open);
                }
            }
        }));
    }
    let frame_notice = GtkBox::new(Orientation::Vertical, 6);
    let frame_hint = Label::new(Some(&t(
        "Frame sizes need a background in image mode. Add one to change the canvas size.",
    )));
    frame_hint.add_css_class("editor-select-inspector-hint");
    frame_hint.set_wrap(true);
    frame_hint.set_xalign(0.0);
    frame_notice.append(&frame_hint);
    let add_background = Button::with_label(&t("Add a background"));
    add_background.set_has_frame(false);
    add_background.add_css_class("editor-sidebar-action-button");
    add_background.connect_clicked({
        let runtime = session.runtime.clone();
        let custom_tab = custom_tab.clone();
        move |_| {
            let color = motion_rgb888(motion_rgba(
                runtime.borrow().motion.appearance.background_color,
            ));
            frame_background_color(color);
            frame_background_changed();
            custom_tab.set_active(true);
        }
    });
    frame_notice.append(&add_background);
    if still_panel {
        frame_row.prepend(&frame_notice);
    } else {
        frame_row.insert_child_after(&frame_notice, frame_row.first_child().as_ref());
    }
    let refresh_frame_availability: Rc<dyn Fn()> = Rc::new({
        let runtime = session.runtime.clone();
        let dim_row = dim_row.clone();
        let frame_revealer = frame_revealer.clone();
        let frame_notice = frame_notice.clone();
        let previous = Cell::new(None);
        move || {
            let needs_background =
                !motion_export && !appearance_has_background(&runtime.borrow().motion.appearance);
            if previous.replace(Some(needs_background)) == Some(needs_background) {
                return;
            }
            dim_row.set_sensitive(!needs_background);
            frame_revealer.set_sensitive(!needs_background);
            frame_notice.set_visible(needs_background);
        }
    });
    refresh_frame_availability();
    frame_row.add_tick_callback(move |_, _| {
        refresh_frame_availability();
        glib::ControlFlow::Continue
    });
    if still_panel {
        session.set_frame_picker(frame_row.clone());
    } else {
        style_page.append(&frame_row);
    }
    if still_panel {
        layout_page.append(&export_quality);
    } else {
        // Motion has no Transform page, so the export size rides the Style
        // page right under the frame card.
        style_page.append(&export_quality);
    }

    let refresh_dependencies: Rc<dyn Fn()> = Rc::new({
        let session = session.clone();
        let previous = Cell::new(None);
        let light_value = light.clone();
        let pad = light_pad.clone();
        let radius_hint = radius_hint.clone();
        let shadow_notice = shadow_notice.clone();
        let shadow_preset_areas = shadow_preset_areas.clone();
        move || {
            let transformed = session
                .source_state
                .borrow()
                .as_ref()
                .is_some_and(|source| !source.lock().unwrap().static_image_transform.is_identity());
            let (has_background, can_blur, can_radius, can_shadow, shadow_on) = {
                let runtime = session.runtime.borrow();
                let appearance = &runtime.motion.appearance;
                let has_background = appearance_has_background(appearance);
                (
                    has_background,
                    has_background
                        && (matches!(
                            appearance.background_fill_type,
                            MotionBackgroundFillType::Wallpaper | MotionBackgroundFillType::Image
                        ) || (!motion_export
                            && appearance.background_fill_type
                                == MotionBackgroundFillType::Gradient)),
                    motion_export
                        || has_background
                        || transformed
                        || crate::capture::editor::types::frame_needs_canvas(
                            appearance.frame_style,
                            appearance.border_thickness,
                        ),
                    has_background || (!motion_export && transformed),
                    runtime.motion.scene_shadow.preset != MotionSceneShadowPreset::None,
                )
            };
            let key = (has_background, can_blur, can_radius, can_shadow, shadow_on);
            // Undo, redo and a preset click all change the model without
            // touching a widget, so keep the controls seated on it before the
            // availability pass can return early on an unchanged key.
            {
                let runtime = session.runtime.borrow();
                let layer = runtime.motion.scene_shadow.clamped();
                shadow_syncing.set(true);
                seat_scene_shadow_slider(&shadow_opacity, layer.opacity);
                for (preset, button) in shadow_preset_buttons.borrow().iter() {
                    button.set_active(*preset == layer.preset);
                }
                for area in shadow_preset_areas.borrow().iter() {
                    area.queue_draw();
                }
                shadow_syncing.set(false);
                if light_value.get() != layer.light {
                    light_value.set(layer.light);
                    pad.queue_draw();
                }
            }
            if previous.replace(Some(key)) == Some(key) {
                return;
            }
            let background_reason =
                (!has_background).then_some("Add a background to use this control.");
            set_slider_availability(&padding, background_reason);
            set_slider_availability(&noise, background_reason);
            let blur_reason = (!can_blur).then_some(if motion_export {
                "Background blur needs a wallpaper or image in Motion."
            } else {
                "Background blur needs a gradient, wallpaper, or image."
            });
            set_slider_availability(&blur, blur_reason);
            blur_hint.set_visible(has_background && !can_blur);
            if let Some(reason) = blur_reason {
                blur_hint.set_text(&t(reason));
            }
            set_slider_availability(&radius, (!can_radius).then_some("Add a background, choose an outer frame style, or transform the image to round its corners."));
            if std::env::var_os("APEXSHOT_DEBUG_WIDTHS").is_some() {
                let runtime = session.runtime.borrow();
                let appearance = &runtime.motion.appearance;
                let pose = session
                    .source_state
                    .borrow()
                    .as_ref()
                    .map(|state| state.lock().unwrap().static_image_transform);
                eprintln!(
                    "[radius] motion_export={motion_export} has_background={has_background} can_radius={can_radius} transformed={transformed} fill={:?} frame_style={:?} thickness={} pose={pose:?}",
                    appearance.background_fill_type,
                    appearance.frame_style,
                    appearance.border_thickness,
                );
            }
            // The notice covers padding and noise too, which a tilt or an
            // outer frame does not rescue: it stays until a background
            // exists, only its wording drops "Border," once the Radius
            // slider itself works without one.
            radius_notice.set_visible(!motion_export && !has_background);
            radius_hint.set_text(&t(if can_radius {
                "Padding and noise need a background."
            } else {
                "Border, padding and noise need a background."
            }));
            let shadow_reason = (!can_shadow)
                .then_some("Add a background so the shadow appears in the exported result.");
            set_slider_availability(&shadow_opacity, shadow_reason);
            shadow_notice.set_visible(!motion_export && !has_background);
        }
    });
    refresh_dependencies();
    root.add_tick_callback(move |_, _| {
        refresh_dependencies();
        glib::ControlFlow::Continue
    });
    if std::env::var_os("APEXSHOT_DEBUG_WIDTHS").is_some() {
        fn probe(widget: &impl gtk4::glib::object::IsA<gtk4::Widget>, depth: usize, label: &str) {
            let widget = widget.upcast_ref::<gtk4::Widget>();
            let (min, _, _, _) = widget.measure(Orientation::Horizontal, -1);
            eprintln!(
                "[widths2] {}{} min={} classes={:?}",
                "  ".repeat(depth),
                label,
                min,
                widget.css_classes()
            );
            if depth < 6 {
                let mut child = widget.first_child();
                while let Some(c) = child {
                    probe(&c, depth + 1, "");
                    child = c.next_sibling();
                }
            }
        }
        let page_stack = page_stack.clone();
        let background_section = background_section.clone();
        let style_page = style_page.clone();
        let layout_page = layout_page.clone();
        root.connect_map(move |_| {
            let page_stack = page_stack.clone();
            let background_section = background_section.clone();
            let style_page = style_page.clone();
            let layout_page = layout_page.clone();
            glib::idle_add_local_once(move || {
                probe(&page_stack, 0, "page_stack");
                probe(&background_section, 0, "background_section");
                probe(&style_page, 0, "style_page");
                probe(&layout_page, 0, "layout_page");
            });
        });
    }
    root
}

/// Each Export quality tab's tooltip while it is available.
const UPSCALE_MODE_TIPS: [&str; 3] = ["Export at the original size", "Neural 2×", "Neural 4×"];

fn upscale_mode_at(index: usize) -> crate::capture::editor::upscale::SourceUpscale {
    use crate::capture::editor::upscale::SourceUpscale;
    match index {
        1 => SourceUpscale::Neural2x,
        2 => SourceUpscale::Neural4x,
        _ => SourceUpscale::Off,
    }
}

fn upscale_mode_index(mode: crate::capture::editor::upscale::SourceUpscale) -> usize {
    match mode.factor() {
        2 => 1,
        4 => 2,
        _ => 0,
    }
}

/// The Export quality card: Off / 2× / 4× neural enlargement, the export
/// size it produces, why enhancement is off when it is, and the free
/// before / after sheet. Returns the card and its refresh, which the caller
/// runs on every tick so the card follows the image and the selected mode.
fn export_quality_section(
    window: &ApplicationWindow,
    session: &MotionSession,
    motion_export: bool,
    notify_interact: Rc<dyn Fn()>,
) -> (GtkBox, Rc<dyn Fn()>) {
    use crate::capture::editor::upscale::SourceUpscale;

    let card = GtkBox::new(Orientation::Vertical, 10);
    card.add_css_class("editor-motion-settings-section");
    card.add_css_class("editor-upscale-section");

    let header = GtkBox::new(Orientation::Horizontal, 8);
    let title = Label::new(Some(&t("Export quality")));
    title.add_css_class("editor-background-section-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    header.append(&title);
    append_studio_badge(&header);
    card.append(&header);

    let tray = GtkBox::new(Orientation::Horizontal, 0);
    tray.add_css_class("recording-editor-bg-tabs");
    tray.add_css_class("editor-upscale-segmented");
    tray.set_hexpand(true);
    tray.set_homogeneous(true);
    let tabs: Rc<Vec<ToggleButton>> = Rc::new(
        ["Off", "2×", "4×"]
            .iter()
            .map(|label| motion_source_tab(label))
            .collect(),
    );
    for (index, tab) in tabs.iter().enumerate() {
        if index > 0 {
            tab.set_group(Some(&tabs[0]));
        }
        tab.set_tooltip_text(Some(&t(UPSCALE_MODE_TIPS[index])));
        tray.append(tab);
    }
    let initial = session.runtime.borrow().motion.appearance.source_upscale;
    tabs[upscale_mode_index(initial)].set_active(true);
    card.append(&tray);

    let meta = GtkBox::new(Orientation::Horizontal, 6);
    meta.add_css_class("editor-upscale-meta");
    let source_size = Label::new(None);
    source_size.add_css_class("editor-upscale-size");
    source_size.set_xalign(0.0);
    let arrow = Label::new(Some("→"));
    arrow.add_css_class("editor-upscale-arrow");
    let output_size = Label::new(None);
    output_size.add_css_class("editor-upscale-output");
    output_size.set_xalign(0.0);
    meta.append(&source_size);
    meta.append(&arrow);
    meta.append(&output_size);
    card.append(&meta);

    let notice = Label::new(None);
    notice.add_css_class("editor-upscale-notice");
    notice.set_wrap(true);
    notice.set_xalign(0.0);
    notice.set_visible(false);
    card.append(&notice);

    // An action row: what it shows, then a chevron for the sheet it opens.
    let compare = Button::new();
    compare.add_css_class("editor-upscale-compare");
    compare.set_has_frame(false);
    compare.set_hexpand(true);
    let compare_row = GtkBox::new(Orientation::Horizontal, 10);
    let compare_icon = Image::from_icon_name(icon_names::custom::SQUARE_SPLIT_HORIZONTAL_SYMBOLIC);
    compare_icon.set_pixel_size(16);
    compare_icon.add_css_class("editor-upscale-compare-icon");
    let compare_label = Label::new(Some(&t("Compare before / after")));
    compare_label.add_css_class("editor-upscale-compare-label");
    compare_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    compare_label.set_xalign(0.0);
    compare_label.set_hexpand(true);
    let compare_chevron = Image::from_icon_name(icon_names::CHEVRON_RIGHT_REGULAR);
    compare_chevron.set_pixel_size(12);
    compare_chevron.add_css_class("editor-upscale-compare-chevron");
    compare_row.append(&compare_icon);
    compare_row.append(&compare_label);
    compare_row.append(&compare_chevron);
    compare.set_child(Some(&compare_row));
    compare.connect_clicked({
        let window = window.downgrade();
        let session = session.clone();
        move |_| {
            if let Some(window) = window.upgrade() {
                super::upscale_preview::show(&window, &session, motion_export);
            }
        }
    });
    card.append(&compare);

    card.append(&appearance_hint(
        "Sharpens small screenshots on this device, up to 1 megapixel. Missing detail cannot always be recovered.",
    ));

    let syncing = Rc::new(Cell::new(false));
    for (index, tab) in tabs.iter().enumerate() {
        tab.connect_toggled({
            let syncing = syncing.clone();
            let session = session.clone();
            let notify = notify_interact.clone();
            move |button| {
                if !button.is_active() || syncing.get() {
                    return;
                }
                let mode = upscale_mode_at(index);
                if mode != SourceUpscale::Off
                    && super::upscale_preview::unavailable_reason(&session, mode, motion_export)
                        .is_some()
                {
                    return;
                }
                if session.runtime.borrow().motion.appearance.source_upscale == mode {
                    return;
                }
                notify();
                let mut runtime = session.runtime.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.appearance.source_upscale = mode;
                drop(runtime);
                if let Some(state) = session.source_state.borrow().as_ref() {
                    state.lock().unwrap().source_upscale = mode;
                }
            }
        });
    }

    // Availability only changes with the export's size, so it is re-checked
    // when that changes; the tabs and size line follow the mode every tick.
    let reasons: Rc<RefCell<[Option<String>; 2]>> = Rc::new(RefCell::new([None, None]));
    let previous_size = Cell::new(None);
    let previous_mode = Cell::new(None);
    let refresh: Rc<dyn Fn()> =
        {
            let session = session.clone();
            Rc::new(move || {
                let size = (
                    super::upscale_preview::source_dimensions(&session),
                    super::upscale_preview::output_dimensions(&session, SourceUpscale::Off),
                );
                let size_changed = previous_size.replace(Some(size)) != Some(size);
                if size_changed {
                    let checked = [SourceUpscale::Neural2x, SourceUpscale::Neural4x].map(|mode| {
                        super::upscale_preview::unavailable_reason(&session, mode, motion_export)
                    });
                    for (k, reason) in checked.iter().enumerate() {
                        let tab = &tabs[k + 1];
                        tab.set_sensitive(reason.is_none());
                        let tip = reason
                            .clone()
                            .unwrap_or_else(|| t(UPSCALE_MODE_TIPS[k + 1]));
                        tab.set_tooltip_text(Some(&tip));
                    }
                    compare.set_sensitive(checked[0].is_none());
                    compare.set_tooltip_text(Some(&checked[0].clone().unwrap_or_else(|| {
                        t("Preview neural enhancement without a Studio license")
                    })));
                    match &checked[0] {
                        Some(reason) => {
                            notice.set_text(reason);
                            notice.set_visible(true);
                        }
                        None => notice.set_visible(false),
                    }
                    *reasons.borrow_mut() = checked;
                }

                let mode = session.runtime.borrow().motion.appearance.source_upscale;
                if !size_changed && previous_mode.replace(Some(mode)) == Some(mode) {
                    return;
                }
                previous_mode.set(Some(mode));
                let index = upscale_mode_index(mode);
                if !tabs[index].is_active() {
                    syncing.set(true);
                    tabs[index].set_active(true);
                    syncing.set(false);
                }
                // A Motion export keeps its Frame size, so only a still export
                // shows the size enhancement produces.
                let enhancement_off = reasons.borrow()[0].is_some();
                meta.set_visible(!motion_export && !enhancement_off);
                let off = size.1;
                if mode == SourceUpscale::Off {
                    source_size.set_text(&format!("{} × {} px", off.0, off.1));
                    arrow.set_visible(false);
                    output_size.set_visible(false);
                } else {
                    let output = super::upscale_preview::output_dimensions(&session, mode);
                    source_size.set_text(&format!("{} × {}", off.0, off.1));
                    arrow.set_visible(true);
                    output_size.set_visible(true);
                    output_size.set_text(&format!("{} × {} px", output.0, output.1));
                }
            })
        };
    refresh();
    (card, refresh)
}

fn motion_appearance_section(title: &str) -> GtkBox {
    let section = GtkBox::new(Orientation::Vertical, 8);
    section.add_css_class("editor-motion-settings-section");
    let heading = Label::new(Some(&t(title)));
    heading.add_css_class("editor-background-section-title");
    heading.set_xalign(0.0);
    section.append(&heading);
    section
}

/// One pill in the fill-source tray. Reuses the video editor's Background
/// tab classes so the two sidebars read identically.
fn motion_source_tab(label: &str) -> ToggleButton {
    let name = t(label);
    let button = ToggleButton::with_label(&name);
    button.add_css_class("recording-editor-bg-tab");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button.set_tooltip_text(Some(&name));
    button.update_property(&[gtk4::accessible::Property::Label(&name)]);
    // Ellipsize so the tray fits the panel's 210px content width instead
    // of forcing the Appearance page (and sidebar) 6px wider.
    if let Some(label) = button.child().and_downcast::<Label>() {
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    }
    button
}

fn appearance_page(spacing: i32) -> GtkBox {
    let page = GtkBox::new(Orientation::Vertical, spacing);
    page.set_hexpand(false);
    page.set_halign(Align::Fill);
    page
}

/// A group with a heading inside an Appearance tab page.
fn appearance_section(title: &str) -> GtkBox {
    let section = motion_appearance_body();
    let heading = Label::new(Some(&t(title)));
    heading.add_css_class("editor-background-section-title");
    heading.set_xalign(0.0);
    section.append(&heading);
    section
}

/// Body of a disclosure row. The row draws the section title, so the body is
/// bare spacing only — no second heading, no nested card surface.
fn motion_appearance_body() -> GtkBox {
    let body = GtkBox::new(Orientation::Vertical, 8);
    body.set_hexpand(false);
    body.set_halign(Align::Fill);
    body
}

/// A tool group below the fill tabs: a clickable header row (title + chevron)
/// over a revealer, collapsed by default. The fill tabs own the top of the
/// panel; everything else opens on demand so the sidebar never becomes one
/// long scroll. The heading stays in the row the revealer wraps.
fn motion_disclosure_row(title: &str, body: &GtkBox) -> GtkBox {
    motion_disclosure_row_with_badge(title, body, false, None)
}

/// Opens or closes one disclosure card, so a look can show the cards it
/// changed and leave the rest closed.
type RevealAction = Rc<RefCell<Option<Rc<dyn Fn(bool)>>>>;

/// Append the quiet tier marker to a Studio group's header. The controls
/// stay usable; the badge only says which tier owns them, so it is hidden
/// once Studio is unlocked. Activation can happen while the editor is open,
/// so the check runs again whenever the header is shown.
fn append_studio_badge(header: &GtkBox) {
    let badge = Label::new(Some(&t("Studio")));
    badge.add_css_class("editor-studio-badge");
    badge.set_valign(Align::Center);
    badge.set_tooltip_text(Some(&t("Included with Studio")));
    badge.set_visible(!crate::studio_entitlement::studio_unlocked());
    header.connect_map({
        let badge = badge.downgrade();
        move |_| {
            if let Some(badge) = badge.upgrade() {
                badge.set_visible(!crate::studio_entitlement::studio_unlocked());
            }
        }
    });
    header.append(&badge);
}

/// A disclosure row, with the Studio badge in its header when `studio`.
fn motion_disclosure_row_with_badge(
    title: &str,
    body: &GtkBox,
    studio: bool,
    reveal: Option<&RevealAction>,
) -> GtkBox {
    let row = GtkBox::new(Orientation::Vertical, 8);
    row.add_css_class("editor-motion-settings-section");
    let header = Button::new();
    header.set_has_frame(false);
    header.add_css_class("editor-disclosure-header");
    header.set_hexpand(true);
    let header_inner = GtkBox::new(Orientation::Horizontal, 8);
    header_inner.set_hexpand(true);
    let heading = Label::new(Some(&t(title)));
    heading.add_css_class("editor-background-section-title");
    heading.set_xalign(0.0);
    heading.set_hexpand(true);
    let chevron = Label::new(Some("\u{203A}"));
    chevron.add_css_class("editor-disclosure-chevron");
    header_inner.append(&heading);
    if studio {
        append_studio_badge(&header_inner);
    }
    header_inner.append(&chevron);
    header.set_child(Some(&header_inner));
    row.append(&header);

    let revealer = Revealer::new();
    revealer.set_transition_type(RevealerTransitionType::SlideDown);
    // Short enough that a dropped frame is barely perceptible and that fewer
    // frames redraw the body while it slides.
    revealer.set_transition_duration(120);
    revealer.set_hexpand(false);
    revealer.set_halign(Align::Fill);
    revealer.set_child(Some(body));
    row.append(&revealer);
    let set_open: Rc<dyn Fn(bool)> = Rc::new({
        let revealer = revealer.clone();
        let chevron = chevron.clone();
        move |open: bool| {
            revealer.set_reveal_child(open);
            chevron.set_label(if open { "\u{2304}" } else { "\u{203A}" });
        }
    });
    if let Some(reveal) = reveal {
        *reveal.borrow_mut() = Some(set_open.clone());
    }
    header.connect_clicked({
        let revealer = revealer.clone();
        let set_open = set_open.clone();
        move |_| set_open(!revealer.reveals_child())
    });
    row
}

// Decoded wallpaper preview surfaces, shared by both Appearance panels
// (motion + static-shared) and every grid row. Without this the shared
// Background tool decodes each thumb twice on startup, blocking open.
// Main-thread only (GTK), so thread-local: cairo surfaces are !Sync.
// ponytail: one cache, not per-panel decode.
thread_local! {
    static WALLPAPER_PREVIEW_CACHE: RefCell<HashMap<String, gtk4::cairo::ImageSurface>> =
        RefCell::new(HashMap::new());
}

/// Bundled wallpaper thumbs are 256px wide; previews in the strip are 56px.
const WALLPAPER_THUMB_MAX_EDGE: u32 = 256;

/// Thumbs are short and wide (the cell width at the 210px content width),
/// and the grid viewport shows exactly this many rows: the tools below stay
/// reachable without scrolling the whole sidebar.
const WALLPAPER_THUMB_HEIGHT: i32 = 36;
const WALLPAPER_VISIBLE_ROWS: i32 = 4;
const WALLPAPER_PAGE_HEIGHT: i32 = WALLPAPER_VISIBLE_ROWS * (WALLPAPER_THUMB_HEIGHT + 4);

pub(in crate::capture::editor::window) fn cached_wallpaper_preview_surface(
    path: &str,
) -> Option<gtk4::cairo::ImageSurface> {
    if let Some(hit) = WALLPAPER_PREVIEW_CACHE.with(|cache| cache.borrow().get(path).cloned()) {
        return Some(hit);
    }
    let surface = crate::capture::editor::window::background_panel::load_background_preview_image(
        std::path::Path::new(path),
        WALLPAPER_THUMB_MAX_EDGE,
    )
    .and_then(|image| crate::capture::editor::render::rgba_image_to_surface(&image))?;
    WALLPAPER_PREVIEW_CACHE.with(|cache| {
        cache.borrow_mut().insert(path.to_owned(), surface.clone());
    });
    Some(surface)
}

/// Bundled wallpaper catalog for the Wallpapers tab. Tiles are attached a few
/// frames apart so opening the tab never blocks on 70 thumbnail decodes; the
/// page scrolls inside its own frame (see the Background section) so the grid
/// length never pushes Padding/Radius or the tools below off-screen.
///
/// The grid is the video editor's, cell for cell: four homogeneous columns with
/// the same gaps, so the two panels' wallpapers read and wrap identically.
fn motion_wallpaper_catalog_section(
    session: &MotionSession,
    preview: &DrawingArea,
    none_button: &Button,
    tiles: Rc<RefCell<Vec<(PathBuf, Button)>>>,
    sync_tiles: &Rc<dyn Fn()>,
    on_interact: &Rc<dyn Fn()>,
) -> Grid {
    let grid = Grid::new();
    grid.add_css_class("editor-motion-wallpaper-grid");
    grid.add_css_class("recording-editor-bg-wallpaper-grid");
    grid.set_column_spacing(6);
    grid.set_row_spacing(4);
    grid.set_column_homogeneous(true);
    grid.set_hexpand(false);
    grid.set_halign(Align::Fill);

    let paths: Vec<(PathBuf, PathBuf)> =
        crate::capture::editor::window::background_panel::MOTION_WALLPAPER_FILES
            .iter()
            .filter_map(|file_name| {
                let path = crate::capture::editor::window::background_panel::background_gradient_asset_path(file_name);
                path.is_file().then(|| {
                    let preview_path = crate::capture::editor::window::background_panel::motion_wallpaper_preview_asset_path(file_name);
                    (path, preview_path)
                })
            })
            .collect();
    let next_row = Rc::new(Cell::new(0usize));
    glib::timeout_add_local(Duration::from_millis(12), {
        let grid = grid.clone();
        let paths = paths.clone();
        let session = session.clone();
        let preview = preview.clone();
        let none_button = none_button.clone();
        let tiles = tiles.clone();
        let sync_tiles = sync_tiles.clone();
        let next_row = next_row.clone();
        let on_interact = on_interact.clone();
        move || {
            let start = next_row.get();
            if start >= paths.len() {
                return glib::ControlFlow::Break;
            }
            let end = (start + 4).min(paths.len());
            for (offset, (path, preview_path)) in paths[start..end].iter().enumerate() {
                let index = start + offset;
                let tile = motion_wallpaper_thumbnail(
                    path,
                    preview_path,
                    &session,
                    &preview,
                    &none_button,
                    tiles.clone(),
                    &sync_tiles,
                    &on_interact,
                );
                grid.attach(&tile, (index % 4) as i32, (index / 4) as i32, 1, 1);
            }
            next_row.set(end);
            // A tile that arrives after the fill was set still has to show it.
            sync_tiles();
            glib::ControlFlow::Continue
        }
    });
    grid
}

fn motion_wallpaper_thumbnail(
    path: &std::path::Path,
    preview_path: &std::path::Path,
    session: &MotionSession,
    preview: &DrawingArea,
    none_button: &Button,
    tiles: Rc<RefCell<Vec<(PathBuf, Button)>>>,
    sync_tiles: &Rc<dyn Fn()>,
    on_interact: &Rc<dyn Fn()>,
) -> Button {
    let button = Button::new();
    button.set_has_frame(false);
    button.set_size_request(-1, WALLPAPER_THUMB_HEIGHT);
    button.add_css_class("editor-background-gradient-button");
    button.add_css_class("editor-background-preview-size-regular");
    button.add_css_class("editor-motion-wallpaper-thumbnail");
    // Short and wide, filling the homogeneous column: the cell width is
    // already fixed by the 210px content width and four columns.
    button.set_hexpand(true);
    button.set_halign(Align::Fill);
    button.set_valign(Align::Start);
    button.set_tooltip_text(path.file_stem().and_then(|name| name.to_str()));
    let path = path.to_path_buf();
    let preview_path = preview_path.to_path_buf();
    // Build empty so the panel opens instantly; fill thumb off the critical
    // path via cache (second panel + revisits are free). ponytail: async
    // thumbs, not sync decode on open.
    let thumbnail = motion_wallpaper_thumbnail_area(None);
    button.set_child(Some(&thumbnail));
    {
        let thumbnail = thumbnail.clone();
        let key = preview_path.to_string_lossy().into_owned();
        glib::idle_add_local_once(move || {
            if let Some(surface) = cached_wallpaper_preview_surface(&key) {
                thumbnail.set_draw_func(move |_, context, width, height| {
                    paint_wallpaper_thumb(context, &surface, width, height);
                });
                thumbnail.queue_draw();
            }
        });
    }

    // The ring is not set here: the caller syncs every tile against the fill
    // once the row is attached, so a tile built late cannot claim a selection
    // the model no longer holds.
    tiles.borrow_mut().push((path.clone(), button.clone()));
    button.connect_clicked({
        let session = session.clone();
        let preview = preview.clone();
        let none_button = none_button.clone();
        let sync_tiles = sync_tiles.clone();
        let preview_path = preview_path.clone();
        let notify = on_interact.clone();
        move |_| {
            notify();
            // Re-clicking the active wallpaper must not re-decode + recomposite.
            // ponytail: early return, not another async load.
            let already_selected = {
                let runtime = session.runtime.borrow();
                runtime.motion.appearance.background_fill_type
                    == MotionBackgroundFillType::Wallpaper
                    && runtime.motion.appearance.wallpaper_image_name.as_deref()
                        == Some(path.to_string_lossy().as_ref())
            };
            if already_selected {
                return;
            }
            {
                let mut runtime = session.runtime.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.appearance.wallpaper_image_name =
                    Some(path.to_string_lossy().into_owned());
                runtime.motion.appearance.background_fill_type =
                    MotionBackgroundFillType::Wallpaper;
                // Replace, never stack: the other image slot must not survive or
                // a later round-trip can resurrect it behind the new fill.
                runtime.motion.appearance.custom_background_image = None;
                // The thumbnail is cached. Show it now, then replace it with the
                // full wallpaper from a worker thread. ponytail: cache hit, no decode.
                runtime.set_background_surface(
                    Some(path.to_string_lossy().into_owned()),
                    cached_wallpaper_preview_surface(&preview_path.to_string_lossy()),
                    true,
                );
            }
            // One source of truth for the rings: this tile on, every other off.
            sync_tiles();
            none_button.remove_css_class("active-background-option");
            preview.queue_draw();
            load_motion_wallpaper_asynchronously(path.clone(), session.clone(), preview.clone());
        }
    });
    button
}

fn paint_wallpaper_thumb(
    context: &Context,
    surface: &gtk4::cairo::ImageSurface,
    width: i32,
    height: i32,
) {
    let source_w = f64::from(surface.width().max(1));
    let source_h = f64::from(surface.height().max(1));
    let scale = (f64::from(width) / source_w).max(f64::from(height) / source_h);
    let _ = context.save();
    let width = f64::from(width);
    let height = f64::from(height);
    // The picture's corner sits 4px inside the tile's 6px border radius.
    let radius = 4.0_f64.min(width / 2.0).min(height / 2.0).max(0.0);
    context.new_sub_path();
    for (x, y, start) in [
        (width - radius, radius, -std::f64::consts::FRAC_PI_2),
        (width - radius, height - radius, 0.0),
        (radius, height - radius, std::f64::consts::FRAC_PI_2),
        (radius, radius, std::f64::consts::PI),
    ] {
        context.arc(x, y, radius, start, start + std::f64::consts::FRAC_PI_2);
    }
    context.close_path();
    context.clip();
    context.translate(
        (width - source_w * scale) * 0.5,
        (height - source_h * scale) * 0.5,
    );
    context.scale(scale, scale);
    context.set_source_surface(surface, 0.0, 0.0).ok();
    context.paint().ok();
    context.restore().ok();
}

fn motion_wallpaper_thumbnail_area(surface: Option<gtk4::cairo::ImageSurface>) -> DrawingArea {
    let thumbnail = DrawingArea::new();
    // The tile's 2px border sits outside the picture, so the picture is
    // 4px shorter than the tile row the grid budgets for.
    thumbnail.set_content_height(WALLPAPER_THUMB_HEIGHT - 4);
    thumbnail.set_hexpand(true);
    thumbnail.set_draw_func(move |_, context, width, height| {
        let Some(surface) = surface.as_ref() else {
            return;
        };
        paint_wallpaper_thumb(context, surface, width, height);
    });
    thumbnail
}

/// Decode a selected full-resolution wallpaper off the UI thread. The tile's
/// small preview is already assigned as a temporary background, so the
/// inspector remains responsive while the full image is prepared.
/// The decoded image is downscaled to a preview-bounded edge before crossing
/// to the UI thread: upload + cover-fit composite then stay cheap no matter
/// how large the source file is. Export reloads full-res from disk itself.
/// ponytail: bound preview pixels, not a loader pool; pool when still slow.
pub(in crate::capture::editor::window) const PREVIEW_WALLPAPER_MAX_EDGE: u32 = 1600;

pub(in crate::capture::editor::window) fn load_motion_wallpaper_asynchronously(
    path: PathBuf,
    session: MotionSession,
    preview: DrawingArea,
) {
    let revision = session.runtime.borrow().background_revision;
    // Show the cached tile immediately and coalesce rapid wallpaper picks.
    glib::timeout_add_local_once(Duration::from_millis(55), move || {
        if session.runtime.borrow().background_revision != revision {
            return;
        }
        decode_selected_wallpaper(path, session, preview, revision);
    });
}

fn decode_selected_wallpaper(
    path: PathBuf,
    session: MotionSession,
    preview: DrawingArea,
    revision: u64,
) {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn({
        let path = path.clone();
        move || {
            // Bounded decode: DCT-scaled for JPEG, so the 8000x6000 catalog
            // entries cost a fraction of a full decode instead of seconds.
            let image =
                crate::capture::editor::window::background_panel::load_background_preview_image(
                    &path,
                    PREVIEW_WALLPAPER_MAX_EDGE,
                );
            let _ = sender.send((path, image));
        }
    });
    glib::timeout_add_local(Duration::from_millis(16), move || {
        match receiver.try_recv() {
            Ok((loaded_path, Some(image))) => {
                let mut runtime = session.runtime.borrow_mut();
                let still_selected = runtime.background_revision == revision
                    && runtime.motion.appearance.background_fill_type
                        == MotionBackgroundFillType::Wallpaper
                    && runtime.motion.appearance.wallpaper_image_name.as_deref()
                        == Some(loaded_path.to_string_lossy().as_ref());
                if still_selected {
                    runtime.set_background_surface(
                        Some(loaded_path.to_string_lossy().into_owned()),
                        crate::capture::editor::render::rgba_image_to_surface(&image),
                        false,
                    );
                    preview.queue_draw();
                }
                glib::ControlFlow::Break
            }
            Ok((_, None)) | Err(mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        }
    });
}

fn motion_thumbnail_rounded_rectangle(
    context: &Context,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    radius: f64,
) {
    // Thumbnails preview the same smooth card outline as the canvas.
    crate::capture::editor::render::rounded_rect_path(context, x, y, width, height, radius);
}

/// The Image tab: one full-width row that opens the image chooser and shows
/// the picked file as its leading chip, matching the video editor's Image
/// page. The section title and "Choose…" button the page used to carry are
/// gone — the tab's own label already names the page, and the row reads as
/// the same single control the video editor shows.
fn motion_image_section(
    window: &ApplicationWindow,
    session: &MotionSession,
    preview: &DrawingArea,
    none_button: &Button,
    sync_tiles: &Rc<dyn Fn()>,
    on_interact: &Rc<dyn Fn()>,
) -> GtkBox {
    let page = GtkBox::new(Orientation::Vertical, 0);
    page.set_hexpand(true);

    let row = Button::new();
    row.add_css_class("recording-editor-bg-image-row");
    row.set_has_frame(false);
    row.set_hexpand(true);
    let inner = GtkBox::new(Orientation::Horizontal, 10);
    let thumb = DrawingArea::new();
    thumb.add_css_class("recording-editor-bg-custom-swatch");
    thumb.set_content_width(28);
    thumb.set_content_height(28);
    thumb.set_valign(Align::Center);
    thumb.set_can_target(false);
    // The chip reads the runtime at draw time instead of capturing a surface:
    // coming back to this tab after switching fills repaints it from whatever
    // is current, rather than leaving the last pick frozen in the row.
    thumb.set_draw_func({
        let runtime = session.runtime.clone();
        move |_, cr, width, height| {
            let surface = {
                let runtime = runtime.borrow();
                if runtime.motion.appearance.background_fill_type == MotionBackgroundFillType::Image
                {
                    runtime.background_surface.clone()
                } else {
                    None
                }
            };
            if let Some(surface) = surface.as_ref() {
                paint_image_row_thumb(cr, surface, width, height);
            }
        }
    });
    let label = Label::new(Some(&t("Select image...")));
    label.set_hexpand(true);
    label.set_xalign(0.0);
    label.set_valign(Align::Center);
    let icon = Image::from_icon_name(icon_names::shipped::FOLDER_OPEN_REGULAR);
    icon.set_pixel_size(13);
    icon.set_valign(Align::Center);
    inner.append(&thumb);
    inner.append(&label);
    inner.append(&icon);
    row.set_child(Some(&inner));
    page.append(&row);
    let image_error = appearance_hint("");
    image_error.set_visible(false);
    page.append(&image_error);
    let chooser_slot = Rc::new(RefCell::new(None::<FileChooserNative>));

    // The picker writes the image fill and decodes its preview exactly as the
    // old Choose… button did; only the row's chrome changed.
    row.connect_clicked({
        let window = window.downgrade();
        let session = session.clone();
        let preview = preview.clone();
        let none_button = none_button.clone();
        let thumb = thumb.clone();
        let notify = on_interact.clone();
        let sync_tiles = sync_tiles.clone();
        let chooser_slot = chooser_slot.clone();
        let image_error = image_error.clone();
        move |_| {
            if chooser_slot.borrow().is_some() {
                return;
            }
            notify();
            let chooser = FileChooserNative::new(
                Some(&t("Choose Background Image")),
                window.upgrade().as_ref(),
                FileChooserAction::Open,
                Some(&t("Choose")),
                Some(&t("Cancel")),
            );
            let filter = FileFilter::new();
            filter.set_name(Some(&t("Images")));
            for pattern in ["*.png", "*.jpg", "*.jpeg", "*.webp"] {
                filter.add_pattern(pattern);
            }
            chooser.add_filter(&filter);
            let session = session.clone();
            let preview = preview.clone();
            let none_button = none_button.clone();
            let thumb = thumb.clone();
            let notify_response = notify.clone();
            let sync_tiles = sync_tiles.clone();
            let image_error = image_error.clone();
            let chooser_slot_response = Rc::downgrade(&chooser_slot);
            chooser.connect_response(move |dialog, response| {
                let path = (response == ResponseType::Accept)
                    .then(|| dialog.file().and_then(|file| file.path()))
                    .flatten();
                dialog.destroy();
                if let Some(slot) = chooser_slot_response.upgrade() {
                    slot.borrow_mut().take();
                }
                let Some(path) = path else {
                    return;
                };
                let path = path.to_string_lossy().into_owned();
                let Some(surface) =
                    super::super::motion_render::load_motion_background_preview_surface(
                        &path,
                        PREVIEW_WALLPAPER_MAX_EDGE,
                    )
                else {
                    image_error.set_text(&t(
                        "Could not open that image. Choose a PNG, JPEG, or WebP file.",
                    ));
                    image_error.set_visible(true);
                    return;
                };
                image_error.set_visible(false);
                notify_response();
                let mut runtime = session.runtime.borrow_mut();
                runtime.begin_motion_edit();
                runtime.motion.appearance.custom_background_image = Some(path.clone());
                runtime.motion.appearance.wallpaper_image_name = None;
                runtime.motion.appearance.background_fill_type = MotionBackgroundFillType::Image;
                // Decode at the preview edge and hand the pixels to the shared
                // runtime, so the canvas, this chip, and Motion all paint the
                // same file.
                runtime.set_background_surface(Some(path), Some(surface), false);
                drop(runtime);
                none_button.remove_css_class("active-background-option");
                // An image is not a wallpaper, so no tile may stay ringed.
                sync_tiles();
                thumb.queue_draw();
                preview.queue_draw();
            });
            *chooser_slot.borrow_mut() = Some(chooser.clone());
            chooser.show();
        }
    });
    page.add_tick_callback({
        let runtime = session.runtime.clone();
        let previous: RefCell<Option<String>> = RefCell::new(None);
        let row = row.downgrade();
        move |_, _| {
            let runtime = runtime.borrow();
            let path = (runtime.motion.appearance.background_fill_type
                == MotionBackgroundFillType::Image)
                .then_some(runtime.motion.appearance.custom_background_image.as_deref())
                .flatten();
            if previous.borrow().as_deref() != path {
                *previous.borrow_mut() = path.map(str::to_owned);
                let name = path
                    .and_then(|path| std::path::Path::new(path).file_name())
                    .and_then(|name| name.to_str());
                label.set_text(name.unwrap_or(&t("Select image...")));
                if let Some(row) = row.upgrade() {
                    row.set_tooltip_text(name);
                }
                thumb.queue_draw();
            }
            glib::ControlFlow::Continue
        }
    });
    page
}

/// Paint the picked file into the Image row's chip: cover-cropped like the
/// wallpaper cards, so a portrait shot still fills the square.
fn paint_image_row_thumb(
    cr: &gtk4::cairo::Context,
    surface: &gtk4::cairo::ImageSurface,
    width: i32,
    height: i32,
) {
    let source_w = surface.width().max(1) as f64;
    let source_h = surface.height().max(1) as f64;
    let scale = (f64::from(width) / source_w).max(f64::from(height) / source_h);
    let _ = cr.save();
    motion_thumbnail_rounded_rectangle(cr, 0.0, 0.0, f64::from(width), f64::from(height), 7.0);
    cr.clip();
    cr.translate(
        (f64::from(width) - source_w * scale) * 0.5,
        (f64::from(height) - source_h * scale) * 0.5,
    );
    cr.scale(scale, scale);
    let _ = cr.set_source_surface(surface, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
}

#[cfg(test)]
use super::session::LookPanels;

#[cfg(test)]
mod tests {
    #[test]
    fn motion_frame_readout_matches_export_after_appearance_changes() {
        use crate::recording::editor::model::MotionBackgroundFillType;

        let session = super::MotionSession::new(true, 0.0);
        let mut runtime = session.runtime.borrow_mut();
        runtime.snapshot = Some(image::RgbaImage::new(642, 388));
        assert_eq!(super::appearance_frame_size(&runtime, false), (642, 388));
        for padding in [0.0, 40.0, 100.0] {
            runtime.motion.appearance.background_fill_type = MotionBackgroundFillType::Color;
            runtime.motion.appearance.background_padding = padding;
            let expected = super::super::super::motion_render::motion_frame_output_size(
                642.0,
                388.0,
                &runtime.motion,
            );
            assert_eq!(super::appearance_frame_size(&runtime, true), expected);
            assert_eq!(super::appearance_frame_size(&runtime, false), (642, 388));
        }
        runtime.snapshot = Some(image::RgbaImage::new(388, 642));
        let (width, height) = super::appearance_frame_size(&runtime, true);
        assert!(height > width);
        assert_eq!((width % 2, height % 2), (0, 0));
    }

    #[test]
    fn wallpaper_thumbnail_corners_match_the_circular_selection_border() {
        use gtk4::cairo::{Context, Format, ImageSurface};

        let source = ImageSurface::create(Format::ARgb32, 112, 56).unwrap();
        let source_context = Context::new(&source).unwrap();
        source_context.set_source_rgb(1.0, 1.0, 1.0);
        source_context.paint().unwrap();
        drop(source_context);

        for size in [56, 12] {
            let mut thumbnail = ImageSurface::create(Format::ARgb32, size, size).unwrap();
            let context = Context::new(&thumbnail).unwrap();
            super::paint_wallpaper_thumb(&context, &source, size, size);
            drop(context);

            let stride = thumbnail.stride() as usize;
            let pixels = thumbnail.data().unwrap();
            let pixel = |x: i32, y: i32| {
                let offset = y as usize * stride + x as usize * 4;
                u32::from_ne_bytes(pixels[offset..offset + 4].try_into().unwrap())
            };
            let inset = if size == 56 { 2 } else { 0 };
            for (x, y) in [
                (inset, inset),
                (size - 1 - inset, inset),
                (inset, size - 1 - inset),
                (size - 1 - inset, size - 1 - inset),
            ] {
                assert_eq!(pixel(x, y), 0, "tile corners must follow circular arcs");
            }
            assert_eq!(pixel(size / 2, size / 2), u32::MAX);
            assert!(pixel(size / 2, 0) >> 24 >= 240);
            assert!(pixel(0, size / 2) >> 24 >= 240);
        }
    }

    /// The Image tab is the video editor's Image page: one full-width row
    /// carrying a leading chip, the label, and the folder glyph. The old
    /// section title over a separate Choose… button read as two controls for
    /// one action.
    #[test]
    fn image_tab_is_a_single_select_row() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("recording-editor-bg-image-row")
                && production_source.contains("t(\"Select image...\")")
                && production_source.contains("FOLDER_OPEN_REGULAR")
                && production_source.contains("paint_image_row_thumb(")
                && !production_source.contains("t(\"Choose…\")"),
            "the Image tab must be the video editor's single Select image... row",
        );
    }

    /// The None row is the video editor's, shared by class rather than copied:
    /// the recording stylesheet is installed in this window too, so both
    /// Background panels clear the fill from one rule and one look.
    #[test]
    fn none_row_reuses_the_video_editor_chrome() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source
                .contains("none_button.add_css_class(\"recording-editor-bg-none-row\")"),
            "the None row must reuse the video editor's row chrome",
        );
        assert!(
            !production_source
                .contains("none_button.add_css_class(\"editor-background-section-action-button\")"),
            "None must not fall back to the small uppercase section-action button",
        );
        assert!(
            production_source.contains("background_section.append(&none_button);"),
            "the None row must sit in the Background section, under the tabs",
        );
    }

    /// Every Background slider must be parented into the section that owns it.
    /// The noise control was built and wired but never appended, so it silently
    /// vanished from the Appearance panel while still mutating state.
    #[test]
    fn background_sliders_are_parented_into_the_background_section() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        for control in ["padding", "blur", "noise"] {
            let needle = format!("background_section.append(&{control}.widget());");
            assert!(
                production_source.contains(&needle),
                "Background {control} slider must be appended to the Background section",
            );
        }
        assert!(
            production_source.contains("background_page.append(&radius.widget());"),
            "The radius slider follows the border tiles on the Background page",
        );
    }

    #[test]
    fn frame_picker_collapses_to_manual_dims_with_expandable_shape_grid() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("editor-frame-dim-row")
                && production_source.contains("editor-frame-dim-pill")
                && production_source.contains("w_entry")
                && production_source.contains("h_entry")
                && production_source.contains("frame_revealer")
                && production_source.contains("reveals_child")
                && production_source.contains("editor-frame-grid")
                && production_source.contains("frame_ratio_shape")
                && production_source.contains("\"Instagram\"")
                && production_source.contains("\"Twitter\"")
                && production_source.contains("\"YouTube\"")
                && production_source.contains("\"Pinterest\""),
            "Frame should collapse to W/H inputs with an arrow revealing shape tiles plus social groups",
        );
        assert!(
            !production_source.contains("frame_rows"),
            "old two-chip Frame rows should be replaced by the expandable grid",
        );
        assert!(
            !production_source.contains("t(\"Original canvas\")")
                && !production_source.contains("editor-frame-standard-button"),
            "Standard is the bare W/H state (original canvas dims); no separate Original button",
        );
    }

    #[test]
    fn frame_shape_tiles_fit_the_fixed_sidebar_width() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("set_column_homogeneous(true)")
                && production_source.contains("set_column_spacing(6)")
                && production_source.contains("index % 3")
                && production_source.contains("MAX_W")
                && production_source.contains("MAX_H")
                && production_source.contains("set_max_width_chars(8)")
                && production_source.contains("EllipsizeMode::End")
                && production_source.contains("set_hexpand(false)"),
            "ratio tiles must stay in a 3-column homogeneous grid with small capped shapes and ellipsized labels so expand never widens the panel",
        );
    }

    /// Disclosure clicks also deactivate the current Static canvas tool.
    #[test]
    fn appearance_pointer_interaction_deactivates_static_tool() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("fn render_frame_style_swatch(")
                && production_source.contains("fn paint_frame_style_swatch(")
                && production_source.contains("set_source_surface(surface, 0.0, 0.0)")
                && production_source.contains("Some((size, _)) if *size == key"),
            "frame-style swatches must render once per size and blit during the reveal",
        );
        assert!(production_source.contains("capture.connect_pressed(move |_, _, _, _| notify());"));
    }

    #[test]
    fn frame_selection_is_single_exact_with_fixed_social_sizes() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("TwitterTweet")
                && production_source.contains("TwitterCover")
                && production_source.contains("YouTubeBanner")
                && production_source.contains("YouTubeThumbnail")
                && production_source.contains("YouTubeVideo")
                && production_source.contains("InstagramPost")
                && production_source.contains("InstagramPortrait")
                && production_source.contains("InstagramStory")
                && production_source.contains("PinterestLong")
                && production_source.contains("PinterestOptimal")
                && production_source.contains("PinterestSquare"),
            "social tiles must own distinct fixed-size presets so W/H shows the picked size",
        );
        assert!(
            production_source.contains("*preset == frame.preset")
                && production_source.contains("runtime.motion.frame.preset == preset"),
            "selection and toggle must be exact-preset single-select, not aspect-wide multi-highlight",
        );
    }

    #[test]
    fn frame_selection_paints_on_diagrams_without_button_borders() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("frame_ratio_shape(aspect, selected")
                && production_source.contains("selected: Rc<Cell<bool>>")
                && production_source.contains("set_line_width(2.0)")
                && production_source.contains("should_reset"),
            "active ratio must stroke the diagram draw with toggle-back to Standard, not a button border",
        );
        let css = include_str!("../../css/12-background-choices.css");
        assert!(
            css.contains(".editor-frame-dim-pill:focus-within")
                && css.contains("outline: none")
                && css.contains("button.editor-frame-tile:hover"),
            "frame inputs/tiles must be borderless filled controls with inset focus, matching hex-entry/slider style",
        );
        assert!(
            !css.contains("button.editor-frame-tile.active-background-option {")
                || !css
                    .split("button.editor-frame-tile.active-background-option {")
                    .nth(1)
                    .unwrap_or("")
                    .split('}')
                    .next()
                    .unwrap_or("")
                    .contains("box-shadow: inset"),
            "tile buttons must not paint their own selection ring; the diagram stroke carries it",
        );
    }

    #[test]
    fn wallpaper_thumbs_share_cache_and_load_off_critical_path() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("WALLPAPER_PREVIEW_CACHE")
                && production_source.contains("cached_wallpaper_preview_surface")
                && production_source.contains("glib::timeout_add_local")
                && production_source.contains("load_motion_wallpaper_asynchronously(")
                && production_source.contains("PREVIEW_WALLPAPER_MAX_EDGE")
                && production_source.contains("already_selected"),
            "wallpaper thumbs must share one cache and never sync-decode full images on open/click",
        );
    }

    /// The wallpaper grid is its own bounded page: 70 thumbnails must scroll
    /// inside a fixed-height frame so Padding/Radius and the other tools stay
    /// reachable without scrolling the whole sidebar. The frame height is fixed
    /// rather than content-sized because the tiles arrive a few frames apart —
    /// a content-sized frame opens one row tall and stays there. The grid markup
    /// itself is the video editor's.
    #[test]
    fn wallpaper_grid_scrolls_inside_its_own_page() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains(".height_request(WALLPAPER_PAGE_HEIGHT)")
                && production_source
                    .contains("source_stack.add_named(&wallpaper_page, Some(\"wallpapers\"))"),
            "the wallpaper catalog must live in a fixed-height page inside the source stack",
        );
        assert!(
            production_source.contains("grid.set_column_spacing(8)")
                && production_source.contains("grid.set_row_spacing(8)")
                && production_source.contains("grid.set_column_homogeneous(true)")
                && production_source
                    .contains("grid.add_css_class(\"recording-editor-bg-wallpaper-grid\")"),
            "the catalog must use the video editor's grid gaps and chrome",
        );
        assert!(
            production_source.contains("button.set_hexpand(false)")
                && production_source.contains("button.set_halign(Align::Center)"),
            "tiles must stay 56px and centred in their cell, like the video editor's",
        );
    }

    /// Selecting None, applying a custom fill, or picking an image has to drop
    /// the ring from the wallpaper tile, exactly as the video editor's refresh
    /// does. The ring used to be added on click and never taken off, so a tile
    /// stayed highlighted after the fill had moved on.
    #[test]
    fn the_wallpaper_ring_follows_the_fill() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        let sync_start = production_source
            .find("let sync_wallpaper_tiles: Rc<dyn Fn()>")
            .expect("the panel needs one place that maps the fill onto the tile rings");
        let sync_body = &production_source[sync_start..];
        assert!(
            sync_body.contains("tile.add_css_class(\"active-background-option\")")
                && sync_body.contains("tile.remove_css_class(\"active-background-option\")"),
            "the sync must be able to both set and clear a ring",
        );
        // None and the custom fill route through the panel-level closure; the
        // catalog's arriving tiles and the image picker route through theirs.
        assert!(
            production_source.matches("sync();").count() >= 2,
            "None and the custom fill must resync the tile rings",
        );
        assert!(
            production_source.matches("sync_tiles();").count() >= 2,
            "the catalog and the image picker must resync the tile rings too",
        );
    }

    /// The Shadow section offers exactly the four styles and nothing else: the
    /// retired pattern presets, the card's separate opacity/blur/position
    /// sliders and the placement split are gone.
    #[test]
    fn the_shadow_section_offers_the_four_styles_only() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("for preset in MotionSceneShadowPreset::ALL"),
            "the styles drive the preset row",
        );
        assert!(
            production_source.contains("build_light_pad("),
            "the light position is chosen on the pad, not with offset sliders",
        );
        for retired in [
            "MotionSceneShadowPlacement",
            "Shadow position X",
            "Shadow position Y",
            "Shadow softness",
            "Shadow rotation",
            "Shadow size",
            "Diagonal",
            "Vignette",
        ] {
            assert!(
                !production_source.contains(retired),
                "{retired} must not survive the redesign",
            );
        }
    }

    /// A look must open the Transform, Style and Shadow cards it changed and
    /// close the ones it left alone. The inspector is rebuilt after a look, so
    /// the switches are late-bound into the shared builder and the new panel
    /// registers the listener the chip announces through.
    #[test]
    fn a_look_drives_the_cards_it_changed() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        for (title, reveal) in [("Shadow", "Some(&shadow_reveal)")] {
            let call = production_source
                .find(&format!("\"{title}\","))
                .unwrap_or_else(|| panic!("the {title} card is built"));
            assert!(
                production_source[call..call + 300].contains(reveal),
                "the {title} card must hand its revealer to the look",
            );
        }
        assert!(
            production_source.contains("if let Some(reveal) = reveal")
                && production_source.contains("*reveal.borrow_mut() = Some(set_open.clone());"),
            "the shared builder must hand out its switch",
        );
        assert!(
            production_source.contains("move |_| set_open(!revealer.reveals_child())"),
            "a chevron click must go through the same switch",
        );
        assert!(
            production_source.contains("session.set_look_panel_listener(Rc::new(move |panels| {")
                && production_source.contains("panels.transform")
                && production_source.contains("panels.style")
                && production_source.contains("panels.shadow")
                && production_source.contains("select_tab(AppearanceTab::Style)")
                && production_source.contains("select_tab(AppearanceTab::Transform)"),
            "the still panel must map every announced card onto its revealer",
        );
        let chip = include_str!("../look_chip.rs");
        assert!(
            chip.contains("session.announce_look(panels)"),
            "the look chip must announce the cards it changed",
        );
    }

    /// The switch opens and closes a card, and a chevron click still wins
    /// until the next look.
    #[test]
    fn a_reveal_handle_drives_a_card_and_a_click_still_wins() {
        use gtk4::prelude::*;
        use gtk4::Revealer;
        use std::cell::RefCell;
        use std::rc::Rc;

        fn find_revealer(widget: &gtk4::Widget) -> Option<Revealer> {
            if let Some(revealer) = widget.downcast_ref::<Revealer>() {
                return Some(revealer.clone());
            }
            let mut child = widget.first_child();
            while let Some(current) = child {
                if let Some(found) = find_revealer(&current) {
                    return Some(found);
                }
                child = current.next_sibling();
            }
            None
        }

        let Some(()) = crate::test_support::with_gtk(|| {
            let body = super::motion_appearance_body();
            let reveal: super::RevealAction = Rc::new(RefCell::new(None));
            let card =
                super::motion_disclosure_row_with_badge("Frame", &body, false, Some(&reveal));
            let revealer = find_revealer(card.upcast_ref()).expect("the card reveals its body");
            assert!(!revealer.reveals_child(), "cards start closed");

            let set_open = reveal
                .borrow()
                .clone()
                .expect("the card hands out its switch");
            set_open(true);
            assert!(revealer.reveals_child(), "a look opens the card");
            set_open(false);
            assert!(
                !revealer.reveals_child(),
                "a look closes a card it left alone"
            );

            set_open(true);
            let header = card
                .first_child()
                .and_then(|child| child.downcast::<gtk4::Button>().ok())
                .expect("the card starts with its header");
            header.emit_clicked();
            assert!(!revealer.reveals_child(), "a chevron click still wins");
        }) else {
            eprintln!("skipping: GTK unavailable");
            return;
        };
    }

    /// The chip edits through its own clone of the session, so the listener
    /// has to be shared by every clone for the announcement to reach the panel.
    #[test]
    fn a_look_announcement_reaches_the_panel_through_a_session_clone() {
        use std::cell::RefCell;
        use std::rc::Rc;

        let session = super::MotionSession::new(true, 0.0);
        let seen = Rc::new(RefCell::new(None));
        let captured = seen.clone();
        session.set_look_panel_listener(Rc::new(move |panels| {
            *captured.borrow_mut() = Some(panels);
        }));

        let chip_session = session.clone();
        let panels = super::LookPanels {
            transform: true,
            style: false,
            shadow: true,
        };
        chip_session.announce_look(panels);
        assert_eq!(*seen.borrow(), Some(panels));

        // A session with no panel registered swallows the announcement.
        super::MotionSession::new(true, 0.0).announce_look(panels);
    }

    /// The panel exposes Background and Style only: the pose belongs to the
    /// left Transform panel, so Motion must not reach its export size through
    /// a Transform tab that is no longer there.
    #[test]
    fn the_panel_exposes_two_tabs_and_keeps_motion_export_quality_on_style() {
        let source = include_str!("appearance.rs");
        let production_source = source.split("#[cfg(test)]").next().unwrap_or(source);
        assert!(
            production_source.contains("appearance_tab_strip(&page_stack, false)"),
            "neither editor may expose a Transform tab",
        );
        assert!(
            production_source.contains("style_page.append(&export_quality);")
                && production_source.contains("layout_page.append(&export_quality);"),
            "Motion must place the export size on Style and still keep the still panel's page",
        );
        assert!(
            production_source
                .contains("if still_panel {\n        page_stack.add_named(&layout_page"),
            "the Transform page must only exist for the still panel",
        );
    }
}
