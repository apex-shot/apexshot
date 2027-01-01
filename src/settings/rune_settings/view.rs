//! The window: a grouped sidebar with search, the chosen page beside it, and
//! the dropdown, search palette and save notices above both.
//!
//! Surfaces follow the editors: one flat panel colour, hairlines between
//! regions and filled controls. The open page is marked as in the classic
//! window, grey with an orange icon.

use rune::{
    col, el, row, text_input, Align, Color, Cursor, Cx, Direction, El, ScrollSpec, Side, TextStyle,
    Tx,
};

use super::controls::{
    button, checkbox, field_fill, hairline, icon_button, ink, radio, segment, segment_tray, select,
    slider_face, styled, theme_card, toggle, RADIUS,
};
use super::pages::{self, Choices, Control, Row, Section};
use super::{about_page, cloud_page, search, shortcuts_page, studio_page, usage_page};
use super::{Field, Page, State, GROUPS};
use crate::capture::editor::rune_image_editor::theme::{theme, Theme};
use crate::i18n::{empty_shortcut_label, t};
use crate::rune_ui::{glyph, nav_row, notice_card, update_card, Glyph};
use crate::settings::account::chip_model;

pub(super) const HEADER_HEIGHT: f32 = 56.0;
/// The space either side of a row and the titles above it.
pub(super) const INSET: f32 = 10.0;
const SIDEBAR_WIDTH: f32 = 232.0;
const COLUMN_WIDTH: f32 = 680.0;

pub(super) fn view(s: &State, cx: &mut Cx<State>) -> El {
    let th = &theme(s.forced_dark().unwrap_or_else(|| cx.system_dark()));
    cx.foreground(th.text);
    cx.press_on_return();

    let mut root = row()
        .key("settings")
        .w_full()
        .h_full()
        .fill(th.sidebar)
        .child(sidebar(s, th))
        .child(content(s, th))
        .children(dropdown(s, th))
        .children(palette(s, th))
        .children(shortcuts_page::popover(s, th, cx))
        .children(cloud_page::sign_in_card(s, th))
        .children(corner(s, th));
    // The language on screen, not one still waiting to be saved.
    if crate::i18n::is_rtl(&s.saver.applied.ui_language) {
        root = root.dir(Direction::Rtl);
    }
    root
}

fn sidebar(s: &State, th: &Theme) -> El {
    let mut list = col().w_full().px(10.0).py(10.0).gap(2.0).child(
        row()
            .key("search-open")
            .role("button")
            .label(t_search())
            .focusable(true)
            .w_full()
            .h(32.0)
            .px(9.0)
            .gap(8.0)
            .items_center()
            .radius(RADIUS)
            .fill(field_fill(th))
            .hover(th.hover)
            .cursor(Cursor::Pointer)
            .child(glyph(Glyph::Search, 14.0, th.text_muted))
            .child(styled(t_search(), 12.0, 400.0, th.text_muted).grow(1.0))
            .child(styled("Ctrl K", 11.0, 500.0, th.text_muted))
            .on_press(|s: &mut State, tx: &mut Tx| s.open_search(tx)),
    );
    for (group, pages) in GROUPS {
        list = list.child(row().h(30.0).px(INSET).pb(5.0).items_end().child(styled(
            group.title(),
            11.0,
            600.0,
            th.text_muted,
        )));
        for &page in pages {
            list = list.child(nav_item(page, s.page == page, th));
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
                .child(styled(t("Settings"), 14.0, 600.0, th.text)),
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
        .child(account(s, th))
}

fn t_search() -> String {
    t("Search settings…")
}

/// A page in the sidebar.
fn nav_item(page: Page, active: bool, theme: &Theme) -> El {
    nav_row(
        format!("nav-{page:?}"),
        page.icon(),
        page.title(),
        active,
        None,
        theme,
    )
    .on_press(move |s: &mut State, _: &mut Tx| s.go(page))
}

/// The signed-in account, or the way to sign in.
fn account(s: &State, th: &Theme) -> El {
    let chip = chip_model(&s.config);
    let page = if chip.signed_in {
        Page::Usage
    } else {
        Page::Cloud
    };
    let mut account = row()
        .key("account")
        .role("button")
        .label(chip.title.clone())
        .focusable(true)
        .mx(10.0)
        .my(8.0)
        .padding(8.0)
        .gap(10.0)
        .items_center()
        .radius(9.0)
        .hover(th.hover)
        .cursor(Cursor::Pointer)
        .child(avatar(chip.initials, 28.0, th))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(styled(chip.title, 12.0, 600.0, th.text).truncate())
                .child(styled(chip.detail, 11.0, 400.0, th.text_muted).truncate()),
        );
    if let Some(chosen) = chip.badge {
        account = account.child(badge(chosen, th));
    }
    col()
        .w_full()
        .border_sides([1.0, 0.0, 0.0, 0.0], th.border)
        .child(account.on_press(move |s: &mut State, _: &mut Tx| s.go(page)))
}

pub(super) fn avatar(initials: String, size: f32, th: &Theme) -> El {
    el().size(size, size)
        .radius(size / 2.0)
        .fill(th.selected)
        .center()
        .child(styled(initials, size * 0.42, 600.0, th.text))
}

/// A plan's name in the accent colour.
pub(super) fn badge(name: String, th: &Theme) -> El {
    el().px(8.0)
        .py(2.0)
        .radius(999.0)
        .fill(th.accent.alpha(0.16))
        .child(styled(name, 11.0, 600.0, th.accent))
}

fn content(s: &State, th: &Theme) -> El {
    let header = row()
        .w_full()
        .h(HEADER_HEIGHT)
        .pl(28.0)
        .pr(14.0)
        .gap(8.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], th.border)
        .window_drag()
        .child(styled(s.page.title(), 15.0, 600.0, th.text))
        .child(el().grow(1.0))
        // The one orange button in the window.
        .child(
            button("quick-capture", &t("Quick Capture"), true, true, th)
                .on_press(|s: &mut State, tx: &mut Tx| s.quick_capture(tx)),
        )
        .child(
            icon_button("window-minimize", &t("Minimize"), Glyph::Minus, true, th)
                .on_press(|_: &mut State, tx: &mut Tx| tx.minimize()),
        )
        .child(
            icon_button("window-close", &t("Close"), Glyph::X, true, th)
                .on_press(|s: &mut State, tx: &mut Tx| s.close(tx)),
        );
    let body = match s.page {
        Page::About => about_page::view(th),
        Page::Usage => usage_page::view(s, th),
        Page::Studio => studio_page::view(s, th),
        Page::Cloud => col()
            .child(cloud_page::account(s, th))
            .child(sections(s, th)),
        Page::Shortcuts => col()
            .child(
                col().w_full().px(INSET).pb(18.0).child(
                    styled(
                        if s.desktop.windows {
                            t("Use shortcuts while ApexShot is running in the background.")
                        } else {
                            t("Shortcuts set here are the same hotkeys ApexShot uses. If one does not work, your desktop environment may already be using it. Open your system keyboard settings and disable conflicting shortcuts if you want to reuse them in ApexShot.")
                        },
                        12.0,
                        400.0,
                        th.text_muted,
                    )
                    .wrap(),
                ),
            )
            .children(shortcuts_page::health_notice(s, th))
            .child(sections(s, th)),
        _ => sections(s, th),
    };
    col()
        .key("content")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .child(header)
        .child(
            // Keyed by page, so each one opens at its top.
            col()
                .key(format!("page-{:?}", s.page))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    col()
                        .w_full()
                        .px(18.0)
                        .pt(20.0)
                        .pb(40.0)
                        .items_center()
                        .child(body.w_full().max_w(COLUMN_WIDTH)),
                ),
        )
}

/// The hairline between two groups on a page.
pub(super) fn divider(th: &Theme) -> El {
    col().w_full().px(INSET).py(16.0).child(hairline(th))
}

pub(super) fn section_title(title: String, hint: Option<String>, th: &Theme) -> El {
    let mut heading = col()
        .w_full()
        .px(INSET)
        .pb(6.0)
        .gap(3.0)
        .child(styled(title, 13.0, 600.0, th.text));
    if let Some(hint) = hint {
        heading = heading.child(styled(hint, 12.0, 400.0, th.text_muted).wrap());
    }
    heading
}

fn sections(s: &State, th: &Theme) -> El {
    let mut column = col();
    for (index, section) in pages::sections(s.page, &s.config, &s.desktop)
        .into_iter()
        .enumerate()
    {
        if index > 0 {
            column = column.child(divider(th));
        }
        column = column.child(section_block(s, section, th));
    }
    column
}

fn section_block(s: &State, section: Section, th: &Theme) -> El {
    let mut block = col()
        .w_full()
        .gap(2.0)
        .child(section_title(section.title, section.hint, th));
    if let Some(why) = section.locked {
        block = block.child(
            row().key("locked-note").w_full().px(INSET).py(4.0).child(
                row()
                    .w_full()
                    .px(12.0)
                    .py(10.0)
                    .gap(10.0)
                    .items_center()
                    .radius(RADIUS)
                    .fill(field_fill(th))
                    .child(glyph(Glyph::Lock, 16.0, th.text_secondary))
                    .child(
                        styled(why, 12.0, 500.0, th.text)
                            .grow(1.0)
                            .min_w(0.0)
                            .wrap(),
                    ),
            ),
        );
    }
    for item in section.rows {
        block = block.child(setting(s, item, th));
    }
    block
}

fn setting(s: &State, item: Row, theme: &Theme) -> El {
    let id = item.id;
    let marked = s.highlight.is_some_and(|(row, _)| row == id);
    let mut words = col()
        .gap(2.0)
        .min_w(0.0)
        .child(styled(item.title.clone(), 12.5, 500.0, theme.text).wrap());
    if let Some(hint) = item.hint.clone() {
        words = words.child(styled(hint, 12.0, 400.0, theme.text_muted).wrap());
    }
    if let Some(reason) = s.health.issue(id) {
        words = words.child(
            styled(reason.to_string(), 12.0, 500.0, theme.danger)
                .key(format!("issue-{id}"))
                .wrap(),
        );
    }
    if !item.enabled {
        words = words.opacity(0.5);
    }

    // Short controls sit beside the words; longer ones go under them.
    let beside = |words: El, control: El| {
        row()
            .w_full()
            .gap(16.0)
            .items_center()
            .child(words.grow(1.0))
            .child(control)
    };
    let under = |words: El, control: El| col().w_full().gap(10.0).child(words).child(control);
    let body = match item.control {
        Control::Note => col().w_full().child(words),
        Control::Switch { on, set } => {
            let mut toggle = toggle(id, &item.title, on, item.enabled, theme);
            if item.enabled {
                toggle = toggle.on_press(move |s: &mut State, tx: &mut Tx| {
                    s.edit((id, ""), tx, move |config| set(config, !on))
                });
            }
            beside(words, toggle)
        }
        Control::Select(choices) => {
            let open = s.menu == Some(id);
            let mut face = select(
                id,
                &item.title,
                choices.selected_label(),
                choices.options.iter().map(|choice| choice.label.as_str()),
                open,
                item.enabled,
                theme,
            );
            if item.enabled {
                face = face.on_press(move |s: &mut State, _: &mut Tx| {
                    s.menu = (s.menu != Some(id)).then_some(id);
                });
            }
            beside(words, face)
        }
        Control::Segments(choices) => beside(words, segments(id, choices, item.enabled, theme)),
        Control::Radios(choices) => {
            let mut list = col().w_full();
            for choice in choices.options {
                let (option, set) = (choice.id, choices.set);
                let on = option == choices.value;
                list = list.child(
                    radio(format!("{id}-{option}"), &choice.label, None, on, theme).on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            let option = option.clone();
                            s.edit((id, ""), tx, move |config| set(config, &option))
                        },
                    ),
                );
            }
            under(words, list)
        }
        Control::Themes(choices) => {
            let mut cards = row().w_full().gap(12.0);
            for choice in choices.options {
                let (option, set) = (choice.id, choices.set);
                cards = cards.child(
                    theme_card(
                        format!("{id}-{option}"),
                        &option,
                        &choice.label,
                        option == choices.value,
                        theme,
                    )
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        let option = option.clone();
                        s.edit((id, ""), tx, move |config| set(config, &option))
                    }),
                );
            }
            under(words, cards)
        }
        Control::Slider {
            value,
            min,
            max,
            step,
            text,
            set,
        } => {
            let fraction = ((value - min) / (max - min)).clamp(0.0, 1.0);
            let slider = el()
                .key(id)
                .role("slider")
                .label(item.title.clone())
                .focusable(true)
                .range_value(f64::from(value), f64::from(min), f64::from(max))
                .range_step(f64::from(step))
                .cursor(Cursor::Pointer)
                .child(slider_face(fraction, &text, theme))
                .on_drag(move |s: &mut State, drag, tx: &mut Tx| {
                    if drag.w > 0.0 {
                        let next = min + (drag.x / drag.w).clamp(0.0, 1.0) * (max - min);
                        s.edit((id, ""), tx, move |config| set(config, next));
                    }
                })
                .on_step(move |s: &mut State, steps, tx: &mut Tx| {
                    let next = (value + step * steps as f32).clamp(min, max);
                    s.edit((id, ""), tx, move |config| set(config, next));
                });
            beside(words, slider)
        }
        Control::Folder(field) => {
            let browse = button("browse", &t("Browse"), false, true, theme)
                .key(format!("{id}-browse"))
                .on_press(move |s: &mut State, tx: &mut Tx| s.choose_folder(field, tx));
            under(
                words,
                row()
                    .w_full()
                    .gap(8.0)
                    .child(text_field(s, field, theme))
                    .child(browse),
            )
        }
        Control::Entry(field) => under(words, text_field(s, field, theme)),
        Control::Secret(field) => {
            let shown = s.cloud.show_token;
            let show = checkbox(format!("{id}-show"), &t("Show"), shown, true, theme)
                .on_press(|s: &mut State, _: &mut Tx| s.cloud.show_token = !s.cloud.show_token);
            under(
                words,
                row()
                    .w_full()
                    .gap(12.0)
                    .items_center()
                    .child(text_field(s, field, theme))
                    .child(show),
            )
        }
        Control::Test => {
            let (test, said) = cloud_page::test_control(s, theme);
            if let Some((said, color)) = said {
                words = words.child(styled(said, 12.0, 500.0, color).key("test-result").wrap());
            }
            beside(words, test)
        }
        Control::Link { label, url } => {
            let open = button(id, &label, false, true, theme)
                .on_press(move |s: &mut State, _: &mut Tx| (s.services.open_url)(url));
            beside(words, open)
        }
        Control::Shortcut { value, set } => {
            let title = item.title.clone();
            let shown = if value.is_empty() {
                styled(empty_shortcut_label(), 12.0, 500.0, theme.text_muted)
            } else {
                shortcuts_page::keys(&value, theme)
            };
            // While it records, the row's keys fade and it says how to leave.
            let recording = shortcuts_page::recording_line(s, id, theme);
            let shown = if recording.is_some() {
                shown.opacity(0.4)
            } else {
                shown
            };
            let edge = if recording.is_some() {
                theme.accent
            } else {
                rune::Color::TRANSPARENT
            };
            if let Some((line, color)) = recording {
                words = words.child(
                    styled(line, 12.0, 500.0, color)
                        .wrap()
                        .key("shortcut-status"),
                );
            }
            let record = el()
                .key(id)
                .role("button")
                .label(item.title.clone())
                .focusable(true)
                .radius(RADIUS)
                .fill(field_fill(theme))
                .border(1.0, edge)
                .child(
                    row()
                        .min_w(168.0)
                        .h(32.0)
                        .px(8.0)
                        .items_center()
                        .justify_center()
                        .child(shown),
                );
            let record = if item.enabled {
                record
                    .hover(ink(theme).alpha(0.10))
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State, _: &mut Tx| {
                        s.record_shortcut(id, title.clone(), set)
                    })
            } else {
                record.opacity(0.5)
            };
            beside(words, record)
        }
        Control::Checks(checks) => {
            let mut boxes = row().gap(20.0);
            for check in checks {
                let (sub, set, on) = (check.id, check.set, check.on);
                let mut tick =
                    checkbox(format!("{id}-{sub}"), &check.label, on, item.enabled, theme);
                if item.enabled {
                    tick = tick.on_press(move |s: &mut State, tx: &mut Tx| {
                        s.edit((id, sub), tx, move |config| set(config, !on))
                    });
                }
                // A fixed column, so the boxes of every row line up.
                boxes = boxes.child(row().w(112.0).child(tick));
            }
            beside(words, boxes)
        }
    };
    body.key(format!("row-{id}"))
        .px(INSET)
        .py(8.0)
        .radius(RADIUS)
        .border(
            1.0,
            if marked {
                theme.accent
            } else {
                Color::TRANSPARENT
            },
        )
        .fill(if marked {
            theme.accent.alpha(0.10)
        } else {
            Color::TRANSPARENT
        })
}

fn segments(id: &'static str, choices: Choices, enabled: bool, th: &Theme) -> El {
    let mut tray = segment_tray(th);
    for choice in choices.options {
        let (option, set) = (choice.id, choices.set);
        let mut part = segment(
            format!("{id}-{option}"),
            &choice.label,
            option == choices.value,
            enabled,
            th,
        );
        if enabled {
            part = part.on_press(move |s: &mut State, tx: &mut Tx| {
                let option = option.clone();
                s.edit((id, ""), tx, move |config| set(config, &option))
            });
        }
        tray = tray.child(part);
    }
    tray
}

fn text_field(s: &State, field: Field, th: &Theme) -> El {
    let secret = field == Field::XbackboneToken;
    let mut input = text_input(s.field(field), TextStyle::new(12.5, 400.0))
        .key(format!("{}-input", field.id()))
        .grow(1.0)
        .min_w(0.0)
        .px(0.0)
        .color(th.text)
        .placeholder(field.placeholder(), th.text_muted)
        // Paths, addresses and patterns read left to right in every language.
        .dir(Direction::Ltr)
        .on_edit(move |s: &mut State| s.field_mut(field))
        .on_input_change(move |s: &mut State, tx: &mut Tx| s.typed(field, tx));
    if secret {
        input = input.secure().revealed(s.cloud.show_token);
    }
    row()
        .grow(1.0)
        .min_w(0.0)
        .h(30.0)
        .px(10.0)
        .items_center()
        .radius(RADIUS)
        .fill(field_fill(th))
        .child(input)
}

/// The options of the open dropdown, anchored to it from the root so nothing
/// clips them.
fn dropdown(s: &State, th: &Theme) -> Option<El> {
    let id = s.menu?;
    let choices = pages::sections(s.page, &s.config, &s.desktop)
        .into_iter()
        .flat_map(|section| section.rows)
        .find(|item| item.id == id)
        .and_then(|item| match item.control {
            Control::Select(choices) => Some(choices),
            _ => None,
        })?;
    // The list is as wide as the control that opened it.
    let width = rune::memo::layout_with(id, |[_, _, width, _]| width.to_bits()).map(f32::from_bits);
    let mut list = col()
        .key("menu")
        .role("menu")
        .padding(4.0)
        .gap(1.0)
        .radius(9.0)
        .fill(th.panel)
        .border(1.0, th.border_strong)
        .shadow(8.0, 28.0, th.shadow);
    if let Some(width) = width {
        list = list.w(width);
    }
    for choice in choices.options {
        let (option, set) = (choice.id, choices.set);
        let on = option == choices.value;
        list = list.child(
            row()
                .key(format!("menu-{option}"))
                .role("menuitemradio")
                .label(choice.label.clone())
                .checked(on)
                .focusable(true)
                .w_full()
                .h(30.0)
                .px(10.0)
                .gap(16.0)
                .radius(RADIUS)
                .items_center()
                .justify_between()
                .hover(th.hover)
                .cursor(Cursor::Pointer)
                .child(styled(choice.label, 12.5, 500.0, th.text))
                .child(if on {
                    glyph(Glyph::Check, 14.0, th.accent)
                } else {
                    el().size(14.0, 14.0)
                })
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.menu = None;
                    let option = option.clone();
                    s.edit((id, ""), tx, move |config| set(config, &option));
                }),
        );
    }
    Some(
        list.anchored(id, Side::Bottom, Align::End, 4.0)
            .modal(true, |s: &mut State| s.menu = None),
    )
}

fn palette(s: &State, th: &Theme) -> Option<El> {
    let search = s.search.as_ref()?;
    let hits = search::results(&search.query.text, &s.config, &s.desktop);
    let selected = search.selected.min(hits.len().saturating_sub(1));
    let mut list = col().key("search-results").w_full().padding(6.0).gap(1.0);
    if hits.is_empty() {
        list = list.child(row().h(38.0).px(10.0).items_center().child(styled(
            t("No matching settings"),
            12.5,
            400.0,
            th.text_muted,
        )));
    }
    for (index, hit) in hits.into_iter().enumerate() {
        let (page, found) = (hit.page, hit.row);
        list = list.child(
            row()
                .key(format!("hit-{index}"))
                .role("option")
                .label(hit.title.clone())
                .checked(index == selected)
                .w_full()
                .h(38.0)
                .px(10.0)
                .gap(10.0)
                .items_center()
                .radius(7.0)
                .fill(if index == selected {
                    th.selected
                } else {
                    Color::TRANSPARENT
                })
                .hover(th.hover)
                .cursor(Cursor::Pointer)
                .child(glyph(page.icon(), 15.0, th.text_secondary))
                .child(styled(hit.title, 13.0, 500.0, th.text))
                .child(el().grow(1.0))
                .child(styled(hit.place, 11.5, 400.0, th.text_muted))
                .on_press(move |s: &mut State, tx: &mut Tx| s.reveal(page, found, tx)),
        );
    }
    let panel = col()
        .key("search-panel")
        .role("dialog")
        .label(t_search())
        .w(520.0)
        .radius(12.0)
        .fill(th.panel)
        .border(1.0, th.border_strong)
        .shadow(16.0, 48.0, th.shadow)
        // Ahead of the field, which would otherwise keep the arrows.
        .on_key_preview(|s: &mut State, event, tx: &mut Tx| s.search_key(event, tx))
        .child(
            row()
                .w_full()
                .h(46.0)
                .px(16.0)
                .gap(10.0)
                .items_center()
                .child(glyph(Glyph::Search, 15.0, th.text_muted))
                .child(
                    text_input(&search.query, TextStyle::new(14.0, 400.0))
                        .key("search-input")
                        .grow(1.0)
                        .min_w(0.0)
                        .px(0.0)
                        .color(th.text)
                        .placeholder(t_search(), th.text_muted)
                        .on_edit(|s: &mut State| {
                            &mut s.search.get_or_insert_with(Default::default).query
                        })
                        .on_input_change(|s: &mut State, _: &mut Tx| {
                            if let Some(search) = &mut s.search {
                                search.selected = 0;
                            }
                        }),
                ),
        )
        .child(hairline(th))
        .child(list)
        .modal(true, |s: &mut State| s.search = None);
    Some(
        col()
            .key("search-scrim")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.45))
            .items_center()
            .pt(90.0)
            .child(panel),
    )
}

/// The card in the corner that says what was saved. A failed save stays until
/// it is retried; anything else leaves on its own.
fn notice(s: &State, th: &Theme) -> Option<El> {
    let inner = if let Some(error) = &s.save_error {
        notice_card("save-error", true, error, None, th).child(
            button("retry-save", &t("Retry"), false, true, th).on_press(
                |s: &mut State, _: &mut Tx| {
                    s.save();
                },
            ),
        )
    } else {
        let toast = s.toast.as_ref()?;
        notice_card(
            "toast",
            toast.failed,
            &toast.title,
            toast.detail.as_deref(),
            th,
        )
    };
    Some(inner)
}

/// What sits in the corner: a newer release above the save notice.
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
    let notice = notice(s, th);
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

/// A row that opens something elsewhere. The caller says what.
pub(super) fn link_row(
    key: &'static str,
    mark: Glyph,
    name: String,
    hint: Option<String>,
    th: &Theme,
) -> El {
    let mut words =
        col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(styled(name.clone(), 12.5, 500.0, th.text));
    if let Some(hint) = hint {
        words = words.child(styled(hint, 12.0, 400.0, th.text_muted).wrap());
    }
    el().key(key)
        .role("link")
        .label(name)
        .focusable(true)
        .w_full()
        .radius(RADIUS)
        .hover(th.hover)
        .press(th.press)
        .cursor(Cursor::Pointer)
        .child(
            row()
                .w_full()
                .min_h(38.0)
                .px(INSET)
                .py(6.0)
                .gap(12.0)
                .items_center()
                .child(glyph(mark, 16.0, th.text_secondary))
                .child(words)
                .child(glyph(Glyph::ArrowUpRight, 15.0, th.text_muted)),
        )
}
