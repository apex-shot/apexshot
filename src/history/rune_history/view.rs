//! The window: the libraries, the grid of the chosen one under date headings,
//! and the panel for the chosen item, with the menu, the delete question and
//! notices above them.
//!
//! The panel is always there. Opening it on a click would move the grid under
//! the pointer between the two clicks of a double-click.

use rune::{
    col, el, row, text_input, Align, Color, Cursor, Cx, Direction, DragItem, El, GridSection,
    GridSectionItem, ScrollSpec, SurfaceFit, TextStyle, Tx,
};

use super::model::{Action, Item, Section, Source};
use super::{Preview, State, Thumb};
use crate::capture::editor::rune_image_editor::theme::{theme, Theme};
use crate::history::scan;
use crate::i18n::{t, tfmt};
use crate::rune_ui::{
    button, field_fill, glyph, icon_button, ink, nav_row, notice_card, pressable, styled,
    update_card, Glyph, RADIUS,
};

pub(super) const HEADER_HEIGHT: f32 = 56.0;
const SIDEBAR_WIDTH: f32 = 232.0;
const PANEL_WIDTH: f32 = 280.0;
const SEARCH_WIDTH: f32 = 300.0;
/// The grid width from which the title fits beside the centred search.
const TITLED_WIDTH: f32 = 540.0;
const PANEL_INSET: f32 = 16.0;
const PREVIEW_HEIGHT_LIMIT: f32 = 220.0;
const PADDING: f32 = 20.0;
const GAP: f32 = 12.0;
const MIN_CARD: f32 = 170.0;
const HEADING_HEIGHT: f32 = 34.0;
/// The name and date under a thumbnail.
const CARD_TEXT: f32 = 42.0;
const MENU_WIDTH: f32 = 212.0;

/// How many cards sit side by side in a window `width` wide, and how wide each
/// one is.
pub(super) fn columns(width: f32) -> (usize, f32) {
    let room = (width - SIDEBAR_WIDTH - PANEL_WIDTH - PADDING * 2.0).max(MIN_CARD);
    let columns = (((room + GAP) / (MIN_CARD + GAP)).floor() as usize).max(1);
    let card = ((room - GAP * (columns - 1) as f32) / columns as f32).floor();
    (columns, card)
}

/// Thumbnails are baked at 260 by 150.
fn thumb_height(card: f32) -> f32 {
    (card * 150.0 / 260.0).round()
}

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let dark = s
        .config
        .forced_dark_theme()
        .unwrap_or_else(|| cx.system_dark());
    let th = &theme(dark);
    cx.foreground(th.text);
    let window = cx.window_size();

    let body = row()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(library(s, th, window.0))
        .child(panel(s, th));
    let mut root = row()
        .key("history")
        .w_full()
        .h_full()
        .fill(th.sidebar)
        .on_layout(|s: &mut State, rect| s.width = rect[2])
        .child(sidebar(s, th))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .h_full()
                .child(header(s, th, window.0))
                .child(body),
        )
        .children(menu(s, th, window))
        .children(confirm(s, th))
        .children(corner(s, th));
    if crate::i18n::is_rtl(&s.config.ui_language) {
        root = root.dir(Direction::Rtl);
    }
    root
}

fn sidebar(s: &State, th: &Theme) -> El {
    let mut list = col().w_full().px(10.0).py(6.0).gap(2.0);
    let groups = [
        (
            t("Capture"),
            &[Section::Screenshots, Section::Recordings][..],
        ),
        (t("Edits"), &[Section::MotionEdits, Section::VideoEdits][..]),
        (t("ApexShot"), &[Section::Cloud][..]),
    ];
    for (title, sections) in groups {
        list = list.child(row().h(30.0).px(10.0).pb(5.0).items_end().child(styled(
            title,
            11.0,
            600.0,
            th.text_muted,
        )));
        for &section in sections {
            let library = &s.libraries[section as usize];
            // The server pages the Cloud listing, so its count may grow.
            let count = library.loaded.then(|| {
                let more = section == Section::Cloud && s.cloud.more;
                format!("{}{}", library.items.len(), if more { "+" } else { "" })
            });
            list = list.child(
                nav_row(
                    format!("nav-{section:?}"),
                    section.icon(),
                    section.title(),
                    s.section == section,
                    count,
                    th,
                )
                .on_press(move |s: &mut State, _: &mut Tx| s.open_section(section)),
            );
        }
    }
    col()
        .key("sidebar")
        .w(SIDEBAR_WIDTH)
        .h_full()
        .border_sides([0.0, 1.0, 0.0, 0.0], th.border)
        .child(
            row()
                .w_full()
                .h(HEADER_HEIGHT)
                .px(20.0)
                .items_center()
                .border_sides([0.0, 0.0, 1.0, 0.0], th.border)
                .window_drag()
                .child(styled(t("History"), 14.0, 600.0, th.text)),
        )
        .child(
            col()
                .key("nav-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(list),
        )
}

/// The search sits centred over the grid it filters, the window's own buttons
/// over the panel. A narrow window drops the title: the sidebar names the
/// library already.
fn header(s: &State, th: &Theme, window: f32) -> El {
    let grid = (window - SIDEBAR_WIDTH - PANEL_WIDTH).max(0.0);
    let searchable = s.section != Section::Cloud;
    let mut input = text_input(&s.search, TextStyle::new(12.5, 400.0))
        .key("search-input")
        .grow(1.0)
        .min_w(0.0)
        .px(0.0)
        .color(th.text)
        .placeholder(s.section.search_placeholder(), th.text_muted)
        .disabled(!searchable);
    if searchable {
        input = input
            .on_edit(|s: &mut State| &mut s.search)
            .on_input_change(|s: &mut State, _: &mut Tx| s.relayout());
    }
    let search = row()
        .key("search")
        .w(SEARCH_WIDTH.min((grid - PADDING * 2.0).max(0.0)))
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .radius(RADIUS)
        .fill(field_fill(th))
        .opacity(if searchable { 1.0 } else { 0.5 })
        // Ahead of the field, which would otherwise take Escape and Return.
        .on_key_preview(|s: &mut State, event, tx: &mut Tx| s.search_key(event, tx))
        .child(glyph(Glyph::Search, 14.0, th.text_muted))
        .child(input);
    let side = || row().w(0.0).grow(1.0).min_w(0.0).items_center();
    let mut lead = side();
    if grid >= TITLED_WIDTH {
        lead = lead.child(styled(s.section.title(), 15.0, 600.0, th.text).truncate());
    }
    row()
        .w_full()
        .h(HEADER_HEIGHT)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], th.border)
        .window_drag()
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .px(PADDING)
                .items_center()
                .child(lead)
                .child(search)
                .child(side()),
        )
        .child(
            row()
                .w(PANEL_WIDTH)
                .pr(14.0)
                .gap(8.0)
                .items_center()
                .justify_end()
                .child(
                    icon_button("refresh", &t("Refresh"), Glyph::RefreshCw, true, th)
                        .on_press(|s: &mut State, _: &mut Tx| s.refresh()),
                )
                .child(
                    icon_button("window-minimize", &t("Minimize"), Glyph::Minus, true, th)
                        .on_press(|_: &mut State, tx: &mut Tx| tx.minimize()),
                )
                .child(
                    icon_button("window-close", &t("Close"), Glyph::X, true, th)
                        .on_press(|_: &mut State, tx: &mut Tx| tx.close_window()),
                ),
        )
}

/// A page with nothing to list: a mark, a heading and a sentence.
fn message(key: &'static str, mark: Glyph, title: String, words: String, th: &Theme) -> El {
    col()
        .key(key)
        .w_full()
        .pt(110.0)
        .px(PADDING)
        .gap(10.0)
        .items_center()
        .child(glyph(mark, 34.0, th.text_muted))
        .child(
            styled(title, 14.0, 600.0, th.text)
                .align(Align::Center)
                .wrap(),
        )
        .child(
            styled(words, 12.5, 400.0, th.text_secondary)
                .align(Align::Center)
                .wrap()
                .max_w(400.0),
        )
}

/// Empty cards where the real ones will land.
fn skeleton(width: f32, th: &Theme) -> El {
    let (columns, card) = columns(width);
    let mut grid = col().key("loading").w_full().px(PADDING).pt(HEADING_HEIGHT);
    for _ in 0..2 {
        let mut line = row().gap(GAP).pb(GAP);
        for _ in 0..columns {
            line = line.child(
                col()
                    .w(card)
                    .gap(8.0)
                    .child(
                        el().w_full()
                            .h(thumb_height(card))
                            .radius(10.0)
                            .fill(field_fill(th)),
                    )
                    .child(el().w(card * 0.7).h(10.0).radius(5.0).fill(field_fill(th))),
            );
        }
        grid = grid.child(line);
    }
    grid
}

/// What stands in for the grid, when there is no grid to show.
fn placeholder(s: &State, th: &Theme, width: f32) -> Option<El> {
    let library = s.library();
    let (title, words) = s.section.empty();
    if s.section == Section::Cloud {
        if s.config.cloud_destination == "xbackbone" {
            return Some(message(
                "cloud-elsewhere",
                Glyph::Cloud,
                t("This page covers ApexShot Cloud"),
                t("Your uploads currently go to a self-hosted XBackBone instance. Switch your upload destination to ApexShot Cloud in Settings to browse those uploads here."),
                th,
            ));
        }
        if !crate::config::is_cloud_logged_in(&s.config) {
            let sign_in = button("cloud-sign-in", &t("Sign in"), true, true, th)
                .mt(8.0)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    if let Err(error) = (s.services.connect)() {
                        s.show_toast(error.to_string(), true, tx);
                    }
                });
            return Some(
                message(
                    "cloud-signed-out",
                    Glyph::Cloud,
                    t("Sign in to ApexShot Cloud"),
                    t("Connect your ApexShot Cloud account to browse everything you have uploaded, right here in History."),
                    th,
                )
                .child(sign_in),
            );
        }
        if let Some(error) = &s.cloud.error {
            let retry = button("cloud-retry", &t("Retry"), false, true, th)
                .mt(8.0)
                .on_press(|s: &mut State, _: &mut Tx| s.list_cloud());
            return Some(
                message(
                    "cloud-failed",
                    Glyph::TriangleAlert,
                    t("Could not load your cloud uploads"),
                    error.clone(),
                    th,
                )
                .child(retry),
            );
        }
    }
    if !library.loaded {
        return Some(skeleton(width, th));
    }
    if library.items.is_empty() {
        return Some(message("empty", s.section.icon(), title, words, th));
    }
    if s.shown.is_empty() {
        return Some(message(
            "no-matches",
            Glyph::Search,
            t("No matching captures"),
            tfmt(
                "Nothing here matches “{search}”.",
                &[("search", s.search.text.trim())],
            ),
            th,
        ));
    }
    None
}

fn library(s: &State, th: &Theme, width: f32) -> El {
    // Keyed by library, so each one opens at its top.
    let mut scroll = col()
        .key(format!("library-{:?}", s.section))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .scroll(ScrollSpec::default());
    if let Some(standing_in) = placeholder(s, th, width) {
        return scroll.child(standing_in);
    }
    scroll = scroll.child(grid(s, th, width));
    if s.section == Section::Cloud && s.cloud.more {
        let busy = s.cloud.loading;
        let mut more = button("load-more", &t("Load more"), false, !busy, th);
        if !busy {
            more = more.on_press(|s: &mut State, _: &mut Tx| s.next_page());
        }
        scroll = scroll.child(row().w_full().pb(24.0).justify_center().child(more));
    }
    scroll
}

/// The cards under their date headings, drawing only what is near the screen.
fn grid(s: &State, th: &Theme, width: f32) -> El {
    let (columns, card_width) = columns(width);
    // Where each heading's items start among those on screen.
    let starts: Vec<usize> = s
        .groups
        .iter()
        .scan(0, |next, (_, count)| {
            let start = *next;
            *next += count;
            Some(start)
        })
        .collect();
    let keys = starts.clone();
    let th = *th;
    col()
        .key("grid")
        .w_full()
        .px(PADDING)
        .pb(24.0)
        .gap(GAP)
        .virtual_grid_sections(
            s.groups.iter().map(|(_, count)| {
                GridSection::new(*count)
                    .header_height(HEADING_HEIGHT)
                    .sticky()
            }),
            (card_width, thumb_height(card_width) + CARD_TEXT),
            move |s: &State, item| match item {
                GridSectionItem::Header(section) => format!("heading-{section}").into(),
                GridSectionItem::Tile { section, index } => keys
                    .get(section)
                    .and_then(|start| s.shown_item(start + index))
                    .map_or_else(
                        || format!("gone-{section}-{index}"),
                        |item| item.key.clone(),
                    )
                    .into(),
            },
            move |s: &State, item| match item {
                GridSectionItem::Header(section) => {
                    let title = s.groups.get(section).map(|(title, _)| title.clone());
                    row()
                        .w_full()
                        .h(HEADING_HEIGHT)
                        .items_center()
                        .fill(th.sidebar)
                        .child(styled(
                            title.unwrap_or_default(),
                            12.0,
                            600.0,
                            th.text_secondary,
                        ))
                }
                GridSectionItem::Tile { section, index } => starts
                    .get(section)
                    .and_then(|start| s.shown_item(start + index))
                    .map_or_else(el, |item| card(s, item, card_width, &th)),
            },
        )
        .virtual_grid_cols(columns)
}

/// A name cut in the middle to about `width`, keeping the end: captures share
/// their beginnings and differ in the time and extension.
pub(super) fn short_name(name: &str, width: f32) -> String {
    let room = ((width / 6.6) as usize).max(12);
    let characters: Vec<char> = name.chars().collect();
    if characters.len() <= room {
        return name.to_string();
    }
    let tail = room / 2;
    let head = room - tail - 1;
    let mut short: String = characters[..head].iter().collect();
    short.push('\u{2026}');
    short.extend(&characters[characters.len() - tail..]);
    short
}

/// A file name or a row of numbers: it reads left to right in every language
/// and sits where the text around it starts.
fn data(words: El, s: &State) -> El {
    let words = words.dir(Direction::Ltr);
    if crate::i18n::is_rtl(&s.config.ui_language) {
        words.align(Align::End)
    } else {
        words
    }
}

/// When the file was made and how big it is.
fn meta_line(item: &Item) -> String {
    let when = scan::format_relative_time(item.when, std::time::SystemTime::now());
    match item.size {
        Some(size) => format!("{when} \u{b7} {}", scan::format_size(size)),
        None => when,
    }
}

fn card(s: &State, item: &Item, width: f32, th: &Theme) -> El {
    let selected = s.selected.as_deref() == Some(item.key.as_str());
    let picture = match s.thumbs.get(&item.key) {
        Some(Thumb::Ready(pixels)) => el()
            .w_full()
            .h_full()
            .pixels_fit(pixels, SurfaceFit::Fill)
            .inert(),
        Some(Thumb::Failed) => el().w_full().h_full().center().child(glyph(
            if item.is_video() {
                Glyph::Video
            } else {
                Glyph::Image
            },
            26.0,
            th.text_muted,
        )),
        _ => el().w_full().h_full(),
    };
    // Borders paint under children, so the ring sits outside the picture and
    // the hairline is laid over it.
    let mut frame = el()
        .w_full()
        .h(thumb_height(width))
        .radius(10.0)
        .padding(3.0)
        .border(
            2.0,
            if selected {
                th.accent
            } else {
                Color::TRANSPARENT
            },
        )
        .child(
            el().w_full()
                .h_full()
                .clip_rounded(7.0)
                .fill(field_fill(th))
                .child(picture),
        )
        .child(
            el().pin(Some(3.0), Some(3.0), Some(3.0), Some(3.0))
                .radius(7.0)
                .border(1.0, th.card_border)
                .inert(),
        );
    if item.is_video() {
        frame = frame.child(
            el().size(22.0, 22.0)
                .radius(11.0)
                .fill(Color::BLACK.alpha(0.62))
                .center()
                .pin(None, None, Some(9.0), Some(9.0))
                .child(glyph(Glyph::Play, 11.0, Color::WHITE)),
        );
    }
    if matches!(item.source, Source::Edit { .. }) {
        frame = frame.child(
            el().px(7.0)
                .py(2.0)
                .radius(999.0)
                .fill(Color::BLACK.alpha(0.62))
                .pin(Some(9.0), None, None, Some(9.0))
                .child(styled(t("Edited"), 10.5, 600.0, Color::WHITE)),
        );
    }
    let key = item.key.clone();
    let (press, double, secondary, visible, drag) = (
        key.clone(),
        key.clone(),
        key.clone(),
        key.clone(),
        key.clone(),
    );
    let mut card = col()
        .key(key)
        .role("option")
        .label(item.name.clone())
        .checked(selected)
        .focusable(true)
        .w(width)
        .gap(3.0)
        .radius(10.0)
        .cursor(Cursor::Pointer)
        .child(frame.mb(3.0))
        .child(data(
            styled(short_name(&item.name, width), 12.0, 500.0, th.text).truncate(),
            s,
        ))
        .child(styled(meta_line(item), 11.0, 400.0, th.text_muted).truncate())
        .on_press(move |s: &mut State, _: &mut Tx| s.select(press.clone()))
        .on_double_press(move |s: &mut State, tx: &mut Tx| {
            if let Some(action) = s.item(&double).map(Item::default_action) {
                s.act(action, &double, tx);
            }
        })
        .on_secondary_press(move |s: &mut State, press, _: &mut Tx| {
            s.open_menu(secondary.clone(), press.x, press.y)
        })
        .on_visible(move |s: &mut State, on_screen, _: &mut Tx| {
            if on_screen {
                s.want_thumbnail(&visible);
            }
        });
    // A file on this computer can be dragged into another app.
    if item.file().is_some() {
        card = card.drag_out(move |s: &State| {
            s.item(&drag)
                .and_then(Item::file)
                .map(|path| DragItem::new().file(path))
        });
    }
    card
}

/// The main action, or a lone second one, across the panel.
fn action_button(item: &Item, action: Action, primary: bool, th: &Theme) -> El {
    let label = item.label(action);
    let enabled = item.available(action);
    let (fill, hover, color) = if primary {
        (th.accent, th.accent_hover, th.accent_text)
    } else {
        (ink(th).alpha(0.07), ink(th).alpha(0.12), th.text)
    };
    let mut face = pressable(format!("do-{}", action.id()), "button", &label, enabled)
        .w_full()
        .h(36.0)
        .radius(9.0)
        .fill(fill)
        .hover_fill(hover)
        .child(
            row()
                .w_full()
                .h_full()
                .gap(8.0)
                .items_center()
                .justify_center()
                .child(glyph(action.icon(), 15.0, color))
                .child(styled(label, 12.5, 600.0, color)),
        );
    if enabled {
        let key = item.key.clone();
        face = face.on_press(move |s: &mut State, tx: &mut Tx| s.act(action, &key, tx));
    }
    face
}

/// The other actions side by side in one bar. Two have room to be named;
/// more are named by their tooltips.
fn action_bar(item: &Item, actions: &[Action], th: &Theme) -> El {
    let named = actions.len() <= 2;
    let mut bar = row()
        .key("action-bar")
        .w_full()
        .padding(3.0)
        .gap(2.0)
        .radius(11.0)
        .border(1.0, th.card_border)
        .fill(ink(th).alpha(0.035));
    for &action in actions {
        let label = item.label(action);
        let enabled = item.available(action);
        let (color, hover) = if action == Action::Delete {
            (th.danger, th.danger.alpha(0.14))
        } else {
            (th.text_secondary, ink(th).alpha(0.09))
        };
        let mut face = col()
            .w_full()
            .h_full()
            .gap(4.0)
            .items_center()
            .justify_center()
            .child(glyph(action.icon(), 16.0, color));
        if named {
            face = face.child(styled(label.clone(), 11.0, 500.0, color).truncate());
        }
        let mut tile = pressable(format!("do-{}", action.id()), "button", &label, enabled)
            .w(0.0)
            .grow(1.0)
            .h(if named { 52.0 } else { 34.0 })
            .radius(8.0)
            .hover(hover)
            .child(face);
        if !named {
            tile = tile.help(label);
        }
        if enabled {
            let key = item.key.clone();
            tile = tile.on_press(move |s: &mut State, tx: &mut Tx| s.act(action, &key, tx));
        }
        bar = bar.child(tile);
    }
    bar
}

fn minutes(seconds: f64) -> String {
    let seconds = seconds.round() as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The preview at the shape of the capture, so nothing frames it but its own
/// edge.
fn preview_picture(s: &State, item: &Item, preview: Option<&Preview>, th: &Theme) -> El {
    // The thumbnail stands in until the full preview is decoded.
    let picture = preview
        .and_then(|preview| preview.picture.as_ref())
        .or_else(|| match s.thumbs.get(&item.key) {
            Some(Thumb::Ready(pixels)) => Some(pixels),
            _ => None,
        });
    let room = PANEL_WIDTH - PANEL_INSET * 2.0;
    let (wide, high) = preview
        .and_then(|preview| preview.dimensions)
        .filter(|&(wide, high)| wide > 0 && high > 0)
        .unwrap_or((260, 150));
    let shape = wide as f32 / high as f32;
    // A very tall or very wide capture keeps a usable box and fits inside it.
    let height = (room / shape).clamp(72.0, PREVIEW_HEIGHT_LIMIT);
    let width = (height * shape).clamp(120.0, room);
    let mut face = el()
        .key("preview")
        .size(width, height)
        .radius(10.0)
        .child(
            el().w_full()
                .h_full()
                .clip_rounded(10.0)
                .fill(field_fill(th))
                .center()
                .child(match picture {
                    Some(pixels) => el()
                        .w_full()
                        .h_full()
                        .pixels_fit(pixels, SurfaceFit::Fit)
                        .inert(),
                    None => glyph(Glyph::Image, 30.0, th.text_muted),
                }),
        )
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(10.0)
                .border(1.0, th.card_border)
                .inert(),
        );
    if let Some(seconds) = preview.and_then(|preview| preview.seconds) {
        face = face.child(
            el().px(7.0)
                .py(2.0)
                .radius(999.0)
                .fill(Color::BLACK.alpha(0.68))
                .pin(None, None, Some(8.0), Some(8.0))
                .child(styled(minutes(seconds), 11.0, 600.0, Color::WHITE)),
        );
    }
    row().w_full().justify_center().child(face)
}

/// The panel for the chosen item.
fn panel(s: &State, th: &Theme) -> El {
    let frame = col()
        .key("panel")
        .w(PANEL_WIDTH)
        .h_full()
        .border_sides([0.0, 0.0, 0.0, 1.0], th.border);
    let Some(item) = s.selected_item() else {
        return frame.child(
            col()
                .key("panel-empty")
                .w_full()
                .h_full()
                .px(24.0)
                .gap(10.0)
                .items_center()
                .justify_center()
                .child(glyph(Glyph::Image, 30.0, th.text_muted))
                .child(
                    styled(
                        t("Select a capture to see its details"),
                        12.5,
                        400.0,
                        th.text_muted,
                    )
                    .align(Align::Center)
                    .wrap(),
                ),
        );
    };
    let preview = s.preview.as_ref().filter(|preview| preview.key == item.key);

    let mut about = col().w_full().gap(4.0).child(data(
        styled(item.name.clone(), 13.0, 600.0, th.text)
            .key("panel-name")
            .wrap(),
        s,
    ));
    if let Some(when) = item.when {
        let date = chrono::DateTime::<chrono::Local>::from(when)
            .format("%b %-d, %Y \u{b7} %H:%M")
            .to_string();
        about = about.child(styled(date, 11.5, 400.0, th.text_muted));
    }
    let mut facts = Vec::new();
    if let Some((width, height)) = preview.and_then(|preview| preview.dimensions) {
        facts.push(format!("{width} \u{d7} {height}"));
    }
    if let Some(size) = item.size {
        facts.push(scan::format_size(size));
    }
    if !facts.is_empty() {
        about = about.child(data(
            styled(facts.join(" \u{b7} "), 11.5, 400.0, th.text_muted).key("panel-facts"),
            s,
        ));
    }

    let actions = item.actions();
    let mut buttons = col().w_full().gap(8.0);
    if let Some((&main, rest)) = actions.split_first() {
        buttons = buttons.child(action_button(item, main, true, th));
        match rest {
            [] => {}
            [only] => buttons = buttons.child(action_button(item, *only, false, th)),
            _ => buttons = buttons.child(action_bar(item, rest, th)),
        }
    }

    frame.child(
        col()
            .key("panel-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(
                col()
                    .w_full()
                    .padding(PANEL_INSET)
                    .gap(14.0)
                    .child(preview_picture(s, item, preview, th))
                    .child(about)
                    .child(buttons),
            ),
    )
}

/// The right-click menu, kept inside the window.
fn menu(s: &State, th: &Theme, window: (f32, f32)) -> Option<El> {
    let (x, y) = s.menu?;
    let item = s.selected_item()?;
    let actions = item.actions();
    let height = actions.len() as f32 * 31.0 + 8.0;
    let mut list = col()
        .key("menu")
        .role("menu")
        .w(MENU_WIDTH)
        .padding(4.0)
        .gap(1.0)
        .radius(9.0)
        .fill(th.panel)
        .border(1.0, th.border_strong)
        .shadow(8.0, 28.0, th.shadow)
        .pin(
            Some(x.min(window.0 - MENU_WIDTH - 8.0).max(8.0)),
            Some(y.min(window.1 - height - 8.0).max(8.0)),
            None,
            None,
        );
    for action in actions {
        let enabled = item.available(action);
        let label = item.label(action);
        let color = if action == Action::Delete {
            th.danger
        } else {
            th.text
        };
        let mut entry = pressable(format!("menu-{}", action.id()), "menuitem", &label, enabled)
            .w_full()
            .h(30.0)
            .radius(RADIUS)
            .hover(th.hover)
            .child(
                row()
                    .w_full()
                    .h_full()
                    .px(9.0)
                    .gap(10.0)
                    .items_center()
                    .child(glyph(action.icon(), 14.0, color))
                    .child(styled(label, 12.5, 500.0, color)),
            );
        if enabled {
            let key = item.key.clone();
            entry = entry.on_press(move |s: &mut State, tx: &mut Tx| s.act(action, &key, tx));
        }
        list = list.child(entry);
    }
    Some(list.modal(true, |s: &mut State| s.menu = None))
}

/// The question asked before anything is removed.
fn confirm(s: &State, th: &Theme) -> Option<El> {
    let key = s.confirm.as_deref()?;
    let item = s.item(key)?;
    let detail = if matches!(item.source, Source::Edit { .. }) {
        t("This removes the saved edit and keeps the original file.")
    } else {
        t("This permanently removes the file from disk.")
    };
    let delete = pressable("confirm-delete", "button", &t("Delete"), true)
        .h(30.0)
        .px(14.0)
        .radius(RADIUS)
        .fill(th.danger)
        .center()
        .child(styled(t("Delete"), 12.5, 600.0, Color::WHITE))
        .on_press(|s: &mut State, _: &mut Tx| s.confirm_delete());
    let panel = col()
        .key("confirm-card")
        .role("alertdialog")
        .label(t("Delete"))
        .w(420.0)
        .padding(20.0)
        .gap(10.0)
        .radius(14.0)
        .fill(th.panel)
        .border(1.0, th.border_strong)
        .shadow(16.0, 48.0, th.shadow)
        .child(
            styled(
                tfmt("Delete {name}?", &[("name", &item.name)]),
                14.0,
                600.0,
                th.text,
            )
            .wrap(),
        )
        .child(styled(detail, 12.5, 400.0, th.text_secondary).wrap())
        .child(
            row()
                .w_full()
                .pt(8.0)
                .gap(8.0)
                .justify_end()
                .child(
                    button("confirm-cancel", &t("Cancel"), false, true, th)
                        .on_press(|s: &mut State, _: &mut Tx| s.confirm = None),
                )
                .child(delete),
        )
        .modal(true, |s: &mut State| s.confirm = None);
    Some(
        col()
            .key("confirm-scrim")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.55))
            .items_center()
            .justify_center()
            .child(panel),
    )
}

/// What sits in the corner: a newer release above the notice.
fn corner(s: &State, th: &Theme) -> Option<El> {
    let update = s.update.as_ref().map(|update| {
        update_card(
            &update.version,
            update.notes.is_some(),
            |s: &mut State, _: &mut Tx| s.install_update(),
            |s: &mut State, _: &mut Tx| s.open_release_notes(),
            |s: &mut State, _: &mut Tx| s.dismiss_update(),
            th,
        )
    });
    let notice = s
        .toast
        .as_ref()
        .map(|toast| notice_card("toast", toast.failed, &toast.title, None, th));
    if update.is_none() && notice.is_none() {
        return None;
    }
    Some(
        col()
            .pin(None, None, Some(20.0), Some(20.0))
            .gap(10.0)
            .items_end()
            .children(update)
            .children(notice),
    )
}
