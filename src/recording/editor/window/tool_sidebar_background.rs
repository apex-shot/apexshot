// Background panel for the recording (video) editor.
//
// Accessed through the left tool rail next to Cursor; opens on the right
// just like the Cursor panel. The fill is picked from one of three sources —
// a bundled wallpaper, a hand-drawn custom fill, or an image from disk —
// above the Padding and Radius controls.
//
// Included into `tool_sidebar.rs`, so parent imports (gtk, state, FillSlider,
// color dots, `t`, ..) are already in scope; only truly new items are
// imported here.

use std::path::{Path, PathBuf};

use crate::capture::editor::window::icon_names;
use crate::recording::editor::model::background_render::render_gradient;
use crate::recording::editor::model::VideoGradient;
use crate::recording::editor::window::custom_wallpaper_popover::bitmap_to_surface;

/// Tallest the Wallpaper tab's grid viewport grows before it scrolls. About
/// four rows of 56px tiles plus their spacing, which keeps the shared Padding
/// and Radius rows in view under the grid on a normal window.
const BACKGROUND_WALLPAPER_GRID_MAX_HEIGHT: i32 = 320;

fn video_wallpaper_files() -> Vec<&'static str> {
    crate::capture::editor::window::background_panel::MOTION_WALLPAPER_FILES
        .iter()
        .copied()
        .filter(|name| name.starts_with("wallpaper-"))
        .collect()
}

fn wallpaper_full_path(file_name: &str) -> PathBuf {
    crate::capture::editor::window::background_panel::background_gradient_asset_path(file_name)
}

fn wallpaper_thumb_path(file_name: &str) -> PathBuf {
    crate::capture::editor::window::background_panel::motion_wallpaper_preview_asset_path(file_name)
}

fn wallpaper_file_name(path: &Path) -> Option<String> {
    path.file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.to_owned())
}

struct BackgroundPanel {
    widget: GtkBox,
    refresh: Rc<dyn Fn()>,
}

/// Which source page the panel is showing. This is view state, deliberately
/// separate from the model's fill: picking the Wallpaper tab should reveal
/// the grid even when no wallpaper is selected yet.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BgPage {
    Wallpaper,
    Custom,
    Image,
}

/// What the Custom row's chip is previewing. The fill decides: a flat color is
/// drawn as itself, a gradient is rasterized so its ramp shows, and an unset
/// fill leaves the chip empty.
enum FillPreview {
    Empty,
    Color((u8, u8, u8)),
    Gradient(VideoGradient),
}

fn build_background_panel(
    state: Arc<Mutex<VideoEditState>>,
    on_change: Rc<dyn Fn()>,
) -> BackgroundPanel {
    let panel = GtkBox::new(Orientation::Vertical, 0);
    panel.add_css_class("recording-editor-zoom-panel");
    panel.set_hexpand(true);
    panel.set_vexpand(true);

    let header = GtkBox::new(Orientation::Horizontal, 8);
    header.add_css_class("recording-editor-zoom-header");
    header.set_hexpand(true);
    let title = Label::new(Some(&t("Background")));
    title.add_css_class("recording-editor-zoom-title");
    title.set_xalign(0.0);
    title.set_hexpand(true);
    header.append(&title);
    panel.append(&header);

    // Which source the fill comes from. `None` lives in the model as the
    // absence of a fill, so it is reached by clearing rather than by holding a
    // tab: the tabs pick *what* fills, and the None row below turns it off.
    let source_row = GtkBox::new(Orientation::Horizontal, 0);
    source_row.add_css_class("recording-editor-bg-tabs");
    source_row.set_hexpand(true);
    source_row.set_homogeneous(true);
    let wallpaper_tab = bg_tab_button(&t("Wallpaper"));
    let custom_tab = bg_tab_button(&t("Custom"));
    let image_tab = bg_tab_button(&t("Image"));
    custom_tab.set_group(Some(&wallpaper_tab));
    image_tab.set_group(Some(&wallpaper_tab));
    wallpaper_tab.set_active(true);
    source_row.append(&wallpaper_tab);
    source_row.append(&custom_tab);
    source_row.append(&image_tab);

    let body = GtkBox::new(Orientation::Vertical, 8);
    body.add_css_class("recording-editor-zoom-body");
    body.add_css_class("recording-editor-cursor-tab-body");
    body.set_hexpand(true);
    body.append(&source_row);

    // "None" clears the fill. It is not a fourth source tab — the tabs pick
    // *what* fills, this turns filling off — so it sits under the strip and
    // belongs to every tab rather than to one page.
    let none_row = Button::with_label(&t("None"));
    none_row.add_css_class("recording-editor-bg-none-row");
    none_row.set_has_frame(false);
    none_row.set_hexpand(true);
    body.append(&none_row);

    // --- Wallpaper source: the bundled grid, four across like the mock. ---
    let wallpaper_page = GtkBox::new(Orientation::Vertical, 0);
    wallpaper_page.set_hexpand(true);

    let grid = Grid::new();
    grid.add_css_class("editor-motion-wallpaper-grid");
    grid.add_css_class("recording-editor-bg-wallpaper-grid");
    grid.set_column_spacing(8);
    grid.set_row_spacing(8);
    grid.set_column_homogeneous(true);
    grid.set_hexpand(false);
    grid.set_halign(Align::Fill);

    let syncing = Rc::new(Cell::new(false));
    let files = video_wallpaper_files();
    let cards: Vec<(String, ToggleButton)> = files
        .iter()
        .enumerate()
        .map(|(index, &file_name)| {
            let card = ToggleButton::new();
            card.add_css_class("editor-background-gradient-button");
            card.add_css_class("editor-background-preview-size-regular");
            card.add_css_class("editor-motion-wallpaper-thumbnail");
            card.set_has_frame(false);
            card.set_size_request(56, 56);
            card.set_hexpand(false);
            card.set_halign(Align::Center);
            card.set_valign(Align::Start);
            card.set_tooltip_text(Some(file_name));
            let thumb = DrawingArea::new();
            thumb.set_content_width(56);
            thumb.set_content_height(56);
            card.set_child(Some(&thumb));
            // Decode the small bundled thumb off the critical path so
            // opening the panel stays instant with 60 tiles.
            {
                let thumb = thumb.clone();
                let thumb_path = wallpaper_thumb_path(file_name);
                glib::idle_add_local_once(move || {
                    let Some(surface) = decode_wallpaper_thumb(&thumb_path) else {
                        return;
                    };
                    thumb.set_draw_func(move |_, cr, width, height| {
                        paint_wallpaper_thumb(cr, &surface, width, height);
                    });
                    thumb.queue_draw();
                });
            }
            {
                let state = state.clone();
                let on_change = on_change.clone();
                let syncing = syncing.clone();
                let file_name = file_name.to_string();
                card.connect_clicked(move |button| {
                    if syncing.get() || !button.is_active() {
                        return;
                    }
                    let full = wallpaper_full_path(&file_name);
                    let mut guard = state.lock().unwrap();
                    // Re-clicking the active wallpaper must not recomposite.
                    if guard.background == VideoBackground::Wallpaper(full.clone()) {
                        return;
                    }
                    guard.background = VideoBackground::Wallpaper(full);
                    drop(guard);
                    on_change();
                });
            }
            grid.attach(&card, (index % 4) as i32, (index / 4) as i32, 1, 1);
            (file_name.to_string(), card)
        })
        .collect();
    if let Some(first) = cards.first().map(|(_, card)| card.clone()) {
        for (_, card) in cards.iter().skip(1) {
            card.set_group(Some(&first));
        }
    }
    // The grid lives in its own capped viewport. `max_content_height` grows it
    // with its content up to the cap and scrolls past it, so the shared Padding
    // and Radius rows below stay in reach without a short catalog leaving a gap.
    let grid_scroll = ScrolledWindow::new();
    grid_scroll.add_css_class("recording-editor-bg-wallpaper-scroll");
    grid_scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    grid_scroll.set_propagate_natural_height(true);
    grid_scroll.set_max_content_height(BACKGROUND_WALLPAPER_GRID_MAX_HEIGHT);
    grid_scroll.set_hexpand(true);
    grid_scroll.set_child(Some(&grid));
    wallpaper_page.append(&grid_scroll);

    // --- Custom source: a summary row that opens the Custom Wallpaper dialog. ---
    let custom_page = GtkBox::new(Orientation::Vertical, 0);
    custom_page.set_hexpand(true);
    // A plain box, not a button: GTK does not nest one button inside another,
    // and the reference puts the affordance on a trailing Edit pill rather than
    // on the whole row.
    let custom_row = GtkBox::new(Orientation::Horizontal, 10);
    custom_row.add_css_class("recording-editor-bg-custom-row");
    custom_row.set_hexpand(true);
    let custom_swatch = DrawingArea::new();
    custom_swatch.add_css_class("recording-editor-bg-custom-swatch");
    custom_swatch.set_content_width(28);
    custom_swatch.set_content_height(28);
    custom_swatch.set_valign(Align::Center);
    custom_swatch.set_can_target(false);
    // Named for the fill the row is showing, so the row reads as a summary of
    // the current fill rather than as a command.
    let custom_label = Label::new(Some(&t("Color")));
    custom_label.set_hexpand(true);
    custom_label.set_xalign(0.0);
    custom_label.set_valign(Align::Center);
    let custom_edit = Button::with_label(&t("Edit"));
    custom_edit.add_css_class("recording-editor-bg-custom-edit");
    custom_edit.set_has_frame(false);
    custom_edit.set_valign(Align::Center);
    custom_edit.set_tooltip_text(Some(&t("Edit custom fill")));
    custom_row.append(&custom_swatch);
    custom_row.append(&custom_label);
    custom_row.append(&custom_edit);

    // --- Image source: pick any file on disk. ---
    let image_page = GtkBox::new(Orientation::Vertical, 0);
    image_page.set_hexpand(true);
    let image_row = Button::new();
    // Its own class rather than the Custom row's: that one is a plain box now,
    // and this row is still a single full-width button.
    image_row.add_css_class("recording-editor-bg-image-row");
    image_row.set_has_frame(false);
    image_row.set_hexpand(true);
    let image_inner = GtkBox::new(Orientation::Horizontal, 10);
    let image_thumb = DrawingArea::new();
    image_thumb.add_css_class("recording-editor-bg-custom-swatch");
    image_thumb.set_content_width(28);
    image_thumb.set_content_height(28);
    image_thumb.set_valign(Align::Center);
    image_thumb.set_can_target(false);
    let image_label = Label::new(Some(&t("Select image…")));
    image_label.set_hexpand(true);
    image_label.set_xalign(0.0);
    image_label.set_valign(Align::Center);
    let image_edit = Image::from_icon_name(icon_names::shipped::FOLDER_OPEN_REGULAR);
    image_edit.set_pixel_size(13);
    image_edit.set_valign(Align::Center);
    image_inner.append(&image_thumb);
    image_inner.append(&image_label);
    image_inner.append(&image_edit);
    image_row.set_child(Some(&image_inner));
    image_page.append(&image_row);

    // --- Padding and Radius: number pill + slider, per the mock. ---
    let padding_row = bg_value_row(&t("Padding"));
    padding_row.scale.set_range(0.0, 80.0);
    padding_row.scale.set_increments(1.0, 4.0);
    bind_bg_value(
        &padding_row,
        &syncing,
        &state,
        &on_change,
        |guard, value| guard.background_padding = value,
    );

    // Radius follows padding's units: both are slider values against a 400px
    // long edge, so the number in the pill matches what export draws. The 0-40
    // ceiling matches the image editor's Border Radius slider, and the mask
    // uses the same squircle corner profile.
    let radius_row = bg_value_row(&t("Radius"));
    radius_row.scale.set_range(0.0, 40.0);
    radius_row.scale.set_increments(1.0, 4.0);
    bind_bg_value(
        &radius_row,
        &syncing,
        &state,
        &on_change,
        |guard, value| guard.background_corner_radius = value,
    );

    // The Custom page opens with the fill row that summarizes it: picking a
    // new fill is the rarer action, so it heads the page rather than closing
    // it, and the shared rows below tune whatever is in place.
    custom_page.append(&custom_row);

    let pages = GtkBox::new(Orientation::Vertical, 0);
    pages.set_hexpand(true);
    pages.append(&wallpaper_page);
    pages.append(&custom_page);
    pages.append(&image_page);
    body.append(&pages);

    // Padding and Radius describe the fill, not the source, so every tab gets
    // them. They follow the pages inside the scroll rather than pinning to the
    // panel's bottom edge: a pinned footer left a tall field of empty space
    // between a short Custom or Image page and the sliders. Here they sit
    // right under whichever page is open, in their own card, and the wallpaper
    // grid scrolls in its own capped viewport above them so 60 tiles never
    // push them away.
    let frame_section = sidebar_section(&t("Frame"), true, false);
    let options = GtkBox::new(Orientation::Vertical, 6);
    options.add_css_class("recording-editor-bg-options");
    options.set_hexpand(true);
    options.append(&padding_row.widget);
    options.append(&radius_row.widget);
    frame_section.body.append(&options);
    body.append(&frame_section.root);

    let scroll = ScrolledWindow::new();
    scroll.add_css_class("recording-editor-zoom-scroll");
    scroll.set_policy(PolicyType::Never, PolicyType::Automatic);
    scroll.set_vexpand(true);
    scroll.set_hexpand(true);
    scroll.set_child(Some(&body));
    panel.append(&scroll);

    // Which tab is open, independent of the fill the model holds. The pages
    // follow this, so opening Wallpaper shows the grid whether or not a
    // wallpaper happens to be picked yet.
    let active_page = Rc::new(Cell::new(BgPage::Wallpaper));

    // A tab is purely a view change: record the page, then ask for a refresh
    // so the pages actually follow. The Wallpaper handler used to only record
    // the page, so going Custom and back left the custom page on screen — the
    // Custom tab only appeared to work because writing a fill happened to
    // refresh as a side effect.
    //
    // Browsing the tabs must not write a fill either. An earlier version did,
    // which meant clicking past Custom silently changed what gets exported.
    let set_page: Rc<dyn Fn(BgPage)> = {
        let active_page = active_page.clone();
        let on_change = on_change.clone();
        Rc::new(move |page: BgPage| {
            active_page.set(page);
            on_change();
        })
    };
    wallpaper_tab.connect_toggled({
        let set_page = set_page.clone();
        move |button| {
            if button.is_active() {
                set_page(BgPage::Wallpaper);
            }
        }
    });
    custom_tab.connect_toggled({
        let set_page = set_page.clone();
        move |button| {
            if button.is_active() {
                set_page(BgPage::Custom);
            }
        }
    });
    image_tab.connect_toggled(move |button| {
        if button.is_active() {
            set_page(BgPage::Image);
        }
    });

    // Clearing the fill is a write, unlike a tab switch: the row is an action,
    // not a page. Re-clicking it while already empty must not churn the model.
    none_row.connect_clicked({
        let state = state.clone();
        let on_change = on_change.clone();
        move |_| {
            {
                let mut guard = state.lock().unwrap();
                if guard.background.is_none() {
                    return;
                }
                guard.background = VideoBackground::None;
            }
            on_change();
        }
    });

    // Edit opens the Custom Wallpaper popover off the panel's left edge
    // rather than as a centered dialog, so the row being edited and the video
    // behind it both stay visible. The popover wires its own click: it needs
    // the Edit row's bounds to seat the card level with it after a scroll.
    crate::recording::editor::window::custom_wallpaper_popover::build_custom_fill_popover(
        &panel,
        &custom_edit,
        &t("Custom Wallpaper"),
        crate::recording::editor::window::custom_wallpaper_popover::FillOps::for_video(
            state.clone(),
        ),
        on_change.clone(),
    );

    let open_image_chooser = OpenBackgroundImageChooser::default();
    image_row.connect_clicked({
        let state = state.clone();
        let on_change = on_change.clone();
        let open_image_chooser = open_image_chooser.clone();
        move |button| {
            pick_background_image(
                button,
                state.clone(),
                on_change.clone(),
                open_image_chooser.clone(),
            )
        }
    });

    let refresh = {
        let wallpaper_tab = wallpaper_tab.clone();
        let custom_tab = custom_tab.clone();
        let image_tab = image_tab.clone();
        let wallpaper_page = wallpaper_page.clone();
        let custom_page = custom_page.clone();
        let image_page = image_page.clone();
        let custom_swatch = custom_swatch.clone();
        let custom_label = custom_label.clone();
        let none_row = none_row.clone();
        let image_thumb = image_thumb.clone();
        let padding_row_value = padding_row.clone();
        let radius_row_value = radius_row.clone();
        let cards = cards.clone();
        let syncing = syncing.clone();
        let active_page = active_page.clone();
        Rc::new(move || {
            let (background, padding, radius) = {
                let guard = state.lock().unwrap();
                (
                    guard.background.clone(),
                    guard.background_padding,
                    guard.background_corner_radius,
                )
            };
            syncing.set(true);
            let is_wallpaper = matches!(background, VideoBackground::Wallpaper(_));

            // A user-picked image and a bundled wallpaper share a variant, so
            // the Image tab is only implied when the chosen file is not one of
            // the bundled assets. The open page otherwise stays wherever the
            // user left it, so the wallpaper grid is not blank on first open.
            let picked = match &background {
                VideoBackground::Wallpaper(path) => wallpaper_file_name(path)
                    .map(|name| !video_wallpaper_files().contains(&name.as_str()))
                    .unwrap_or(false),
                _ => false,
            };
            // The open tab wins. An earlier version inferred the page from
            // the fill, which fought the user: switching to Custom wrote a
            // plain fill, refresh then pinned the page to Custom, and
            // returning to Wallpaper snapped straight back. The open tab is
            // the only thing that moves the page now; the fill follows it.
            match active_page.get() {
                BgPage::Wallpaper => wallpaper_tab.set_active(true),
                BgPage::Custom => custom_tab.set_active(true),
                BgPage::Image => image_tab.set_active(true),
            }

            wallpaper_page.set_visible(matches!(active_page.get(), BgPage::Wallpaper));
            custom_page.set_visible(matches!(active_page.get(), BgPage::Custom));
            image_page.set_visible(matches!(active_page.get(), BgPage::Image));

            // Both sliders are shared footer controls, so they show on every
            // source tab. Padding used to hide itself until a fill was picked;
            // as a plain fill control it must keep showing a value that was set
            // before any fill exists, or that value could never be adjusted.
            padding_row_value.sync_value(padding);
            radius_row_value.sync_value(radius);

            // The custom swatch previews whatever the dialog last applied, and
            // the name says what kind of fill it is.
            {
                let (preview, kind) = match &background {
                    VideoBackground::Plain { r, g, b } => {
                        (FillPreview::Color((*r, *g, *b)), t("Color"))
                    }
                    VideoBackground::Gradient(gradient) => {
                        (FillPreview::Gradient(gradient.clone()), t("Gradient"))
                    }
                    // No custom fill chosen yet. The name stays "Color" because
                    // that is what Edit opens today; the empty swatch is the
                    // signal that nothing is set.
                    _ => (FillPreview::Empty, t("Color")),
                };
                custom_label.set_text(&kind);
                custom_swatch.set_draw_func(move |_, cr, width, height| {
                    let (width, height) = (width as f64, height as f64);
                    match &preview {
                        FillPreview::Color(color) => {
                            draw_color_chip(cr, width, height, *color, 7.0);
                        }
                        // A gradient has to show its ramp: the chip used to
                        // draw the average of the end stops, which flattened
                        // every gradient to a color neither the preview nor the
                        // export ever draws. Rasterizing through the shared
                        // renderer keeps the chip identical to both.
                        FillPreview::Gradient(gradient) => {
                            draw_gradient_chip(cr, width, height, gradient, 7.0);
                        }
                        FillPreview::Empty => {}
                    }
                });
                custom_swatch.queue_draw();
            }

            // The Image tab shows the chosen file, or an empty slot.
            {
                let path = match &background {
                    VideoBackground::Wallpaper(path) if picked => Some(path.clone()),
                    _ => None,
                };
                let surface = path
                    .as_deref()
                    .and_then(decode_wallpaper_thumb);
                image_thumb.set_draw_func(move |_, cr, width, height| {
                    if let Some(surface) = &surface {
                        paint_wallpaper_thumb(cr, surface, width, height);
                    }
                });
                image_thumb.queue_draw();
            }

            // "None" lights up whenever no fill is set, whichever tab is open:
            // it is a state of the fill, not one of the source pages.
            if background.is_none() {
                none_row.add_css_class("active-background-option");
            } else {
                none_row.remove_css_class("active-background-option");
            }

            if is_wallpaper {
                let active = wallpaper_file_name_from_background(&background);
                for (file_name, card) in &cards {
                    let on = active.as_deref() == Some(file_name.as_str());
                    card.set_active(on);
                    if on {
                        card.add_css_class("active-background-option");
                    } else {
                        card.remove_css_class("active-background-option");
                    }
                }
            } else {
                for (_, card) in &cards {
                    card.set_active(false);
                    card.remove_css_class("active-background-option");
                }
            }
            syncing.set(false);
        }) as Rc<dyn Fn()>
    };

    BackgroundPanel {
        widget: panel,
        refresh,
    }
}

fn bg_tab_button(label: &str) -> ToggleButton {
    let button = ToggleButton::with_label(label);
    button.add_css_class("recording-editor-bg-tab");
    button.set_has_frame(false);
    button.set_hexpand(true);
    button
}

fn wallpaper_file_name_from_background(background: &VideoBackground) -> Option<String> {
    match background {
        VideoBackground::Wallpaper(path) => wallpaper_file_name(path),
        _ => None,
    }
}

/// Paint a real gradient into the Custom row's chip.
///
/// The raster comes from the same renderer the live preview and the exported
/// still use, so stop positions, kind, angle, reversal and alpha all agree with
/// what the user set — a Cairo gradient here would be a second description of
/// the same fill and could drift. Half resolution is finer than a 28px chip can
/// show and keeps a redraw on every drag step cheap, matching the stop bar in
/// the Custom Wallpaper popover.
fn draw_gradient_chip(
    cr: &gtk4::cairo::Context,
    width: f64,
    height: f64,
    gradient: &VideoGradient,
    radius: f64,
) {
    // The chip's frame is inset by the hairline below, exactly as the flat
    // color chip's is, so both fills sit in the same box.
    let w = (width - 1.0).max(1.0);
    let h = (height - 1.0).max(1.0);
    let bitmap = render_gradient(
        gradient,
        ((w * 0.5).round() as u32).max(1),
        ((h * 0.5).round() as u32).max(1),
    );
    let surface = bitmap_to_surface(&bitmap);
    let _ = cr.save();
    fill_slider_rounded_rect(cr, 0.5, 0.5, w, h, radius);
    cr.clip();
    cr.translate(0.5, 0.5);
    // Scale the half-resolution raster back up over the chip's box.
    cr.scale(w / bitmap.width as f64, h / bitmap.height as f64);
    let _ = cr.set_source_surface(&surface, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();

    fill_slider_rounded_rect(cr, 0.5, 0.5, w, h, radius);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.28);
    cr.set_line_width(1.0);
    let _ = cr.stroke();
}

/// A labelled slider row. The filled slider draws its own name and value,
/// so the row is just the track — no separate number field to keep in sync.
#[derive(Clone)]
struct BgValueRow {
    widget: GtkBox,
    scale: FillSlider,
    syncing: Rc<Cell<bool>>,
}

fn bg_value_row(label: &str) -> BgValueRow {
    let row = GtkBox::new(Orientation::Horizontal, 8);
    row.add_css_class("recording-editor-bg-value-row");
    row.set_hexpand(true);

    // `FillSlider::new` shows a 0-100 percentage, which would render a 24px
    // padding on an 0-80 range as "30". Show the real value in px instead.
    let scale = FillSlider::new_with_value_text(label, |value, _, _| format!("{value:.0}px"));
    let track = scale.widget();
    track.set_hexpand(true);
    track.set_size_request(-1, 32);
    row.append(&track);

    BgValueRow {
        widget: row,
        scale,
        syncing: Rc::new(Cell::new(false)),
    }
}

impl BgValueRow {
    /// Push state into the widget without re-entering the write path.
    fn sync_value(&self, value: f64) {
        self.syncing.set(true);
        self.scale.set_value(value);
        self.syncing.set(false);
    }
}

/// Wire a row's slider to one state field.
fn bind_bg_value(
    row: &BgValueRow,
    syncing: &Rc<Cell<bool>>,
    state: &Arc<Mutex<VideoEditState>>,
    on_change: &Rc<dyn Fn()>,
    write: impl Fn(&mut VideoEditState, f64) + Clone + 'static,
) {
    let scale_row = row.clone();
    let scale_state = state.clone();
    let scale_change = on_change.clone();
    let scale_syncing = syncing.clone();
    let slider_write = write;
    row.scale.connect_value_changed(move |slider| {
        if scale_syncing.get() || scale_row.syncing.get() {
            return;
        }
        slider_write(&mut scale_state.lock().unwrap(), slider.value());
        scale_change();
    });
}

/// The one background-image chooser the panel may have up at a time.
#[derive(Clone, Default)]
struct OpenBackgroundImageChooser(Rc<RefCell<OpenBackgroundImageChooserState>>);

#[derive(Default)]
struct OpenBackgroundImageChooserState {
    active: bool,
    chooser: Option<gtk4::FileChooserNative>,
}

impl OpenBackgroundImageChooser {
    fn claim(&self) -> bool {
        let mut state = self.0.borrow_mut();
        if state.active {
            return false;
        }
        state.active = true;
        true
    }

    fn retain(&self, chooser: &gtk4::FileChooserNative) {
        self.0.borrow_mut().chooser = Some(chooser.clone());
    }

    fn release(&self) {
        let mut state = self.0.borrow_mut();
        state.active = false;
        state.chooser.take();
    }
}

/// Pick any image from disk to sit behind the video.
fn pick_background_image(
    widget: &impl IsA<Widget>,
    state: Arc<Mutex<VideoEditState>>,
    on_change: Rc<dyn Fn()>,
    open_image_chooser: OpenBackgroundImageChooser,
) {
    if !open_image_chooser.claim() {
        return;
    }
    let Some(chooser) = pick_image_chooser(widget) else {
        open_image_chooser.release();
        return;
    };
    let chooser_slot = Rc::downgrade(&open_image_chooser.0);
    let on_change = Rc::downgrade(&on_change);
    chooser.connect_response(move |dialog, response| {
        let selected_path = (response == gtk4::ResponseType::Accept)
            .then(|| dialog.file().and_then(|file| file.path()))
            .flatten();
        dialog.hide();
        let Some(chooser_slot) = chooser_slot.upgrade() else {
            return;
        };
        OpenBackgroundImageChooser(chooser_slot).release();
        let Some(path) = selected_path else {
            return;
        };
        state.lock().unwrap().background = VideoBackground::Wallpaper(path);
        if let Some(on_change) = on_change.upgrade() {
            on_change();
        }
    });
    open_image_chooser.retain(&chooser);
    chooser.show();
}

fn pick_image_chooser(widget: &impl IsA<Widget>) -> Option<gtk4::FileChooserNative> {
    let root = widget.root()?;
    let window = root.downcast::<Window>().ok();
    let cancel = t("Cancel");
    let chooser = gtk4::FileChooserNative::new(
        Some(&t("Select background image")),
        window.as_ref(),
        gtk4::FileChooserAction::Open,
        Some(&t("Select")),
        Some(&cancel),
    );
    let filter = gtk4::FileFilter::new();
    filter.set_name(Some(&t("Images")));
    for mime in ["image/png", "image/jpeg", "image/webp"] {
        filter.add_mime_type(mime);
    }
    for pattern in ["*.png", "*.jpg", "*.jpeg", "*.webp"] {
        filter.add_pattern(pattern);
    }
    chooser.add_filter(&filter);
    Some(chooser)
}


// Small bundled thumbs decode fast; a missing thumb leaves the tile empty
// rather than decoding a multi-megapixel wallpaper on the UI thread.
fn decode_wallpaper_thumb(path: &Path) -> Option<gtk4::cairo::ImageSurface> {
    let image = image::open(path).ok()?.into_rgba8();
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return None;
    }
    let stride = gtk4::cairo::Format::ARgb32.stride_for_width(width).ok()?;
    // Premultiplied ARgb32 bytes, matching the image editor's conversion.
    let data: Vec<u8> = image
        .pixels()
        .flat_map(|pixel| {
            let [r, g, b, a] = pixel.0;
            let a = a as u32;
            let pr = ((r as u32 * a + 127) / 255) as u8;
            let pg = ((g as u32 * a + 127) / 255) as u8;
            let pb = ((b as u32 * a + 127) / 255) as u8;
            [pb, pg, pr, a as u8]
        })
        .collect();
    gtk4::cairo::ImageSurface::create_for_data(
        data,
        gtk4::cairo::Format::ARgb32,
        width as i32,
        height as i32,
        stride,
    )
    .ok()
}

// Cover-fit paint with the same rounded corners as the image editor tiles.
fn paint_wallpaper_thumb(
    cr: &gtk4::cairo::Context,
    surface: &gtk4::cairo::ImageSurface,
    width: i32,
    height: i32,
) {
    let source_w = surface.width().max(1) as f64;
    let source_h = surface.height().max(1) as f64;
    let scale = (width as f64 / source_w).max(height as f64 / source_h);
    let _ = cr.save();
    wallpaper_thumb_rounded_rect(cr, 0.0, 0.0, width as f64, height as f64, 11.0);
    cr.clip();
    cr.translate(
        (width as f64 - source_w * scale) * 0.5,
        (height as f64 - source_h * scale) * 0.5,
    );
    cr.scale(scale, scale);
    let _ = cr.set_source_surface(surface, 0.0, 0.0);
    let _ = cr.paint();
    let _ = cr.restore();
}

fn wallpaper_thumb_rounded_rect(
    cr: &gtk4::cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    r: f64,
) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -std::f64::consts::FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
    cr.arc(
        x + r,
        y + h - r,
        r,
        std::f64::consts::FRAC_PI_2,
        std::f64::consts::PI,
    );
    cr.arc(
        x + r,
        y + r,
        r,
        std::f64::consts::PI,
        3.0 * std::f64::consts::FRAC_PI_2,
    );
    cr.close_path();
}
