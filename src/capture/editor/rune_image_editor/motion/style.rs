//! The style inspector edits the current line unless individual words are armed.
use super::super::{fill::FillKind, options, picker};
use super::{icons, widgets, Icon, Inspector, State, Theme};
use crate::capture::editor::{
    types::DrawColor,
    window::motion_mode::{font_entries, font_matches_query, FontEntry},
};
use crate::i18n;
use crate::recording::editor::model::{
    motion_text_word_spans, MotionTextSegment, MotionTextWordStyle, MAX_MOTION_TEXT_LETTER_SPACING,
    MAX_MOTION_TEXT_LINE_SPACING, MAX_MOTION_TEXT_SIZE, MIN_MOTION_TEXT_LETTER_SPACING,
    MIN_MOTION_TEXT_LINE_SPACING, MIN_MOTION_TEXT_SIZE,
};
use rune::{
    col, el, row, text_input, Align, Color, Cursor, El, ScrollSpec, Side, TextEdit, TextStyle, Tx,
};

#[derive(Default)]
pub(super) struct Controls {
    words: Vec<usize>,
    fonts: Vec<FontEntry>,
    search: TextEdit,
    open: bool,
}

impl Controls {
    pub(super) fn reset(&mut self) {
        self.words.clear();
        self.open = false;
    }

    fn toggle(&mut self, i: usize) {
        match self.words.binary_search(&i) {
            Ok(index) => {
                self.words.remove(index);
            }
            Err(index) => self.words.insert(index, i),
        }
    }

    fn first<'a>(&self, line: &'a MotionTextSegment) -> Option<&'a MotionTextWordStyle> {
        self.words
            .first()
            .and_then(|&i| line.format.word_styles.get(i))
    }
}

#[derive(Clone)]
enum Change {
    Font(String),
    Size(f64),
    Weight(u16),
    Italic(bool),
    Shadow(bool),
    Spacing(f64),
    Color([f64; 4]),
}

impl Inspector {
    pub(super) fn sync_content(&mut self) {
        let text = self.text.content.text.clone();
        let count = motion_text_word_spans(&text).len();
        self.style.words.retain(|&i| count > 1 && i < count);
        self.model.set_selected_text_value(text);
    }

    fn change(&mut self, change: Change) {
        let words = &self.style.words;
        let m = &mut self.model;
        if words.is_empty() {
            match change {
                Change::Font(name) => m.set_selected_text_font_family(name),
                Change::Size(v) => m.set_selected_text_size(v),
                Change::Weight(v) => m.set_selected_text_weight(v),
                Change::Italic(v) => m.set_selected_text_italic(v),
                Change::Shadow(v) => m.set_selected_text_shadow(v),
                Change::Spacing(v) => m.set_selected_text_letter_spacing(v),
                Change::Color(v) => m.set_selected_text_color(v),
            }
        } else if let Change::Size(value) = change {
            m.set_selected_text_words_size(words, value);
        } else {
            m.edit_selected_text_words(words, |style| match change {
                Change::Font(ref family) => style.font_family = Some(family.clone()),
                Change::Weight(weight) => {
                    style.weight = Some(weight);
                    style.bold = Some(weight >= 700);
                }
                Change::Italic(value) => style.italic = Some(value),
                Change::Shadow(value) => style.shadow = Some(value),
                Change::Spacing(value) => style.letter_spacing = Some(value),
                Change::Color([r, g, b, _]) => style.color = Some([r, g, b]),
                Change::Size(_) => unreachable!(),
            });
        }
    }

    pub(super) fn clear_words(&mut self) {
        let Some(index) = self.model.selected_text else {
            return;
        };
        let styles = &mut self.model.text_segments[index].format.word_styles;
        for &i in &self.style.words {
            if let Some(style) = styles.get_mut(i) {
                *style = Default::default();
            }
        }
        while styles.last().is_some_and(|s| *s == Default::default()) {
            styles.pop();
        }
        self.style.words.clear();
    }

    pub(in crate::capture::editor::rune_image_editor) fn text_color(&self) -> Option<DrawColor> {
        let line = self.model.selected_text_segment()?;
        let [r, g, b, a] = line.format.color;
        let [r, g, b] = self
            .style
            .first(line)
            .and_then(|w| w.color)
            .unwrap_or([r, g, b]);
        Some(DrawColor::new(r, g, b, a))
    }

    pub(in crate::capture::editor::rune_image_editor) fn apply_text_color(
        &mut self,
        [r, g, b]: [f64; 3],
    ) {
        if let Some(line) = self.model.selected_text_segment() {
            self.change(Change::Color([r, g, b, line.format.color[3]]));
        }
    }

    pub(in crate::capture::editor::rune_image_editor) fn close_fonts(&mut self) {
        self.style.open = false;
    }

    pub(in crate::capture::editor::rune_image_editor) fn font_popup(
        &self,
        t: &Theme,
    ) -> Option<El> {
        if !self.style.open {
            return None;
        }
        let line = self.model.selected_text_segment()?;
        let current = self
            .style
            .first(line)
            .and_then(|w| w.font_family.as_ref())
            .unwrap_or(&line.format.font_family);
        let accent = if t.bg == Color::WHITE {
            Color::srgb(0xAD470A)
        } else {
            Color::srgb(0xF0A07A)
        };
        let mut list = col().w_full().gap(2.0);
        let mut category = "";
        for (i, entry) in self.style.fonts.iter().enumerate() {
            if !font_matches_query(&entry.name, &self.style.search.text) {
                continue;
            }
            if category != entry.category {
                if !category.is_empty() {
                    list = list.child(widgets::vdivider(t));
                }
                category = entry.category;
                list = list.child(row().w_full().px(10.0).h(28.0).items_center().child(
                    widgets::label(&i18n::t(category), 12.0, 500.0, t.text_secondary),
                ));
            }
            let selected = *current == entry.name;
            let family = entry.name.clone();
            let mut item = row()
                .key(format!("motion-family-{i}"))
                .role("button")
                .label(family.clone())
                .checked(selected)
                .focusable(true)
                .w_full()
                .h(50.0)
                .items_center()
                .px(10.0)
                .gap(8.0)
                .radius(10.0)
                .fill(if selected {
                    t.accent.alpha(0.18)
                } else {
                    Color::TRANSPARENT
                })
                .hover(if selected {
                    t.accent.alpha(0.23)
                } else {
                    t.hover
                })
                .cursor(Cursor::Pointer)
                .child(
                    el().size(34.0, 34.0)
                        .radius(7.0)
                        .center()
                        .fill(t.hover)
                        .child(
                            widgets::label(
                                "Aa",
                                18.0,
                                400.0,
                                if selected { accent } else { t.text },
                            )
                            .span_family(0..2, family.clone()),
                        ),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            widgets::label(
                                &family,
                                13.0,
                                500.0,
                                if selected { accent } else { t.text },
                            )
                            .truncate(),
                        )
                        .child(
                            widgets::label(
                                &entry.summary,
                                11.0,
                                400.0,
                                if selected {
                                    accent.alpha(0.75)
                                } else {
                                    t.text_muted
                                },
                            )
                            .truncate(),
                        ),
                )
                .on_press(move |s: &mut State, _: &mut Tx| {
                    s.motion.change(Change::Font(family.clone()));
                    s.close_menu();
                });
            if selected {
                item = item.child(icons::icon(Icon::Check, 14.0, accent));
            }
            list = list.child(item);
        }
        if category.is_empty() {
            list = list.child(widgets::label(
                &i18n::t("No fonts found"),
                12.0,
                400.0,
                t.text_secondary,
            ));
        }
        let popup = col()
            .key("motion-font-popup")
            .w(256.0)
            .h(344.0)
            .px(8.0)
            .py(8.0)
            .radius(16.0)
            .gap(6.0)
            .fill(t.card)
            .border(1.0, t.border)
            .on_press(|_: &mut State, _: &mut Tx| {})
            .child(
                row()
                    .w_full()
                    .h(32.0)
                    .px(8.0)
                    .radius(6.0)
                    .fill(t.hover)
                    .items_center()
                    .child(
                        text_input(&self.style.search, TextStyle::new(13.0, 400.0))
                            .key("motion-font-search")
                            .grow(1.0)
                            .min_w(0.0)
                            .color(t.text)
                            .placeholder(i18n::t("Search fonts"), t.text_muted)
                            .on_edit(|s: &mut State| &mut s.motion.style.search)
                            .on_input_change(|_: &mut State, tx: &mut Tx| {
                                tx.scroll_to_instant("motion-font-list", 0.0, 0.0)
                            }),
                    ),
            )
            .child(
                col()
                    .key("motion-font-list")
                    .w_full()
                    .min_h(0.0)
                    .grow(1.0)
                    .scroll(ScrollSpec::default())
                    .child(list),
            )
            .anchored_fit("motion-font-row", Side::Left, Align::Start, 24.0);
        Some(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .on_press(|s: &mut State, _: &mut Tx| s.close_menu())
                .child(popup),
        )
    }
}

fn word_panel(m: &Inspector, line: &MotionTextSegment, t: &Theme) -> El {
    let selection = &m.style.words;
    let heading = match selection.len() {
        0 => i18n::t("Styling All"),
        1 => i18n::tfmt("Styling {count} Item", &[("count", "1")]),
        n => i18n::tfmt("Styling {count} Items", &[("count", &n.to_string())]),
    };
    let mut header = widgets::section_header(&heading, t).h(32.0);
    if !selection.is_empty() {
        header = header.child(
            widgets::plain_icon_button(
                "motion-clear-words",
                Icon::Trash,
                &i18n::t("Clear word styling"),
                t,
            )
            .size(22.0, 22.0)
            .on_press(|s: &mut State, _: &mut Tx| s.confirm_clear_words()),
        );
    }
    let mut panel = widgets::panel_section("text-words", t)
        .pb(12.0)
        .gap(8.0)
        .child(header);
    let spans = motion_text_word_spans(&line.text);
    if spans.len() > 1 {
        let mut flow = row().key("motion-words").w_full().flex_wrap().gap(6.0);
        for (i, (start, end)) in spans.into_iter().enumerate() {
            let word = &line.text[start..end];
            let selected = selection.contains(&i);
            let style = line.format.word_styles.get(i);
            let weight = style.and_then(|w| w.weight).unwrap_or(line.format.weight);
            let family = style
                .and_then(|w| w.font_family.as_ref())
                .unwrap_or(&line.format.font_family);
            let ink = t.text;
            flow = flow.child(
                row()
                    .key(format!("motion-word-{i}"))
                    .role("button")
                    .label(word.to_owned())
                    .help(word.to_owned())
                    .checked(selected)
                    .focusable(true)
                    .h(widgets::FIELD_HEIGHT)
                    .max_w(232.0)
                    .px(9.0)
                    .radius(widgets::FIELD_RADIUS)
                    .items_center()
                    .cursor(Cursor::Pointer)
                    .fill(widgets::field_fill(t))
                    .hover(t.press)
                    .border(1.0, t.text.alpha(if selected { 0.85 } else { 0.0 }))
                    .child(
                        widgets::label(word, 12.0, weight as f32, ink)
                            .span_family(0..word.len(), family.clone())
                            .truncate(),
                    )
                    .on_press(move |s: &mut State, _: &mut Tx| {
                        s.close_menu();
                        s.motion.style.toggle(i);
                    }),
            );
        }
        panel = panel.child(flow);
    }
    panel
}

fn font_button(family: &str, t: &Theme) -> El {
    row()
        .key("motion-font")
        .role("button")
        .label(i18n::t("Font family"))
        .focusable(true)
        .h(widgets::FIELD_HEIGHT)
        .w_full()
        .gap(8.0)
        .px(9.0)
        .radius(widgets::FIELD_RADIUS)
        .items_center()
        .fill(widgets::field_fill(t))
        .hover(t.press)
        .cursor(Cursor::Pointer)
        .child(widgets::label("Aa", 13.0, 600.0, t.text).span_family(0..2, family.to_owned()))
        .child(
            row()
                .grow(1.0)
                .min_w(0.0)
                .child(widgets::label(family, 12.0, 500.0, t.text).truncate()),
        )
        .child(icons::icon(Icon::ChevronDown, 13.0, t.text_secondary))
        .on_press(|s: &mut State, tx: &mut Tx| {
            s.close_menu();
            let style = &mut s.motion.style;
            if style.fonts.is_empty() {
                style.fonts = font_entries();
            }
            style.open = true;
            style.search = TextEdit::default();
            tx.scroll_to_instant("motion-font-list", 0.0, 0.0);
        })
}

fn toggle(key: &str, name: &str, on: bool, change: Change, t: &Theme) -> El {
    // A zero basis shares the tray equally, whatever each segment holds.
    widgets::segment(key.to_owned(), "", on, t)
        .label(name.to_owned())
        .help(name.to_owned())
        .w(0.0)
        .min_w(0.0)
        .grow(1.0)
        .on_press(move |s: &mut State, _: &mut Tx| s.motion.change(change.clone()))
}

pub(super) fn panel(m: &Inspector, t: &Theme) -> El {
    let line = m.model.selected_text_segment().unwrap();
    let f = &line.format;
    let word = m.style.first(line);
    let family = word
        .and_then(|w| w.font_family.as_deref())
        .unwrap_or(&f.font_family);
    let size = line.size * word.and_then(|w| w.size_scale).unwrap_or(1.0);
    let own_weight = word.and_then(|w| w.weight);
    let weight = own_weight.unwrap_or(f.weight);
    // As painted: a word's own weight beats the line's Bold.
    let bold = word
        .and_then(|w| w.bold)
        .unwrap_or(f.bold && own_weight.is_none())
        || weight >= 700;
    let italic = word.and_then(|w| w.italic).unwrap_or(f.italic);
    let shadow = word.and_then(|w| w.shadow).unwrap_or(f.shadow);
    let spacing = word
        .and_then(|w| w.letter_spacing)
        .unwrap_or(f.letter_spacing);
    let rgb = word
        .and_then(|w| w.color)
        .unwrap_or([f.color[0], f.color[1], f.color[2]]);
    let ink = |on| if on { t.text } else { t.text_muted };
    let mut weights = widgets::segment_tray("motion-weights", t);
    for (value, name) in [(300, "Light"), (400, "Regular"), (500, "Medium")] {
        let selected = !bold
            && value
                == match weight {
                    0..=349 => 300,
                    350..=449 => 400,
                    _ => 500,
                };
        let name = &i18n::t(name);
        weights = weights.child(
            toggle(
                &format!("motion-weight-{value}"),
                name,
                selected,
                Change::Weight(value),
                t,
            )
            .child(widgets::label(name, 11.0, value as f32, ink(selected))),
        );
    }
    let styles = widgets::segment_tray("motion-text-styles", t)
        .child(
            toggle(
                "motion-bold",
                &i18n::t("Bold"),
                bold,
                Change::Weight(if bold { 400 } else { 700 }),
                t,
            )
            .child(widgets::label("B", 13.0, 800.0, ink(bold))),
        )
        .child(
            toggle(
                "motion-italic",
                &i18n::t("Italic"),
                italic,
                Change::Italic(!italic),
                t,
            )
            .child(icons::icon(Icon::Italic, 14.0, ink(italic))),
        )
        .child(
            toggle(
                "motion-shadow",
                &i18n::t("Shadow"),
                shadow,
                Change::Shadow(!shadow),
                t,
            )
            .child(icons::icon(Icon::Shadow, 14.0, ink(shadow))),
        );
    let font = widgets::panel_section("text-font", t)
        .pb(12.0)
        .gap(8.0)
        .child(widgets::section_header(&i18n::t("Font"), t).h(32.0))
        .child(
            widgets::property_row(&i18n::t("Family"), font_button(family, t), t)
                .key("motion-font-row"),
        )
        .child(widgets::field_slider(
            "motion-text-size",
            &i18n::t("Size"),
            size as f32,
            MIN_MOTION_TEXT_SIZE as f32,
            MAX_MOTION_TEXT_SIZE as f32,
            format!("{:.1}", size * 10.0),
            t,
            |s, v| s.motion.change(Change::Size(v.into())),
            true,
            false,
        ))
        // Three named weights need the panel's whole width.
        .child(
            col()
                .w_full()
                .child(widgets::property_label(&i18n::t("Weight"), t))
                .child(weights),
        )
        .child(widgets::property_row(&i18n::t("Style"), styles, t))
        .child(widgets::field_slider(
            "motion-line-spacing",
            &i18n::t("Line"),
            f.line_spacing as f32,
            MIN_MOTION_TEXT_LINE_SPACING as f32,
            MAX_MOTION_TEXT_LINE_SPACING as f32,
            format!("{:.2}x", f.line_spacing),
            t,
            |s, v| s.motion.model.set_selected_text_line_spacing(v.into()),
            true,
            false,
        ))
        .child(widgets::field_slider(
            "motion-letter-spacing",
            &i18n::t("Spacing"),
            spacing as f32,
            MIN_MOTION_TEXT_LETTER_SPACING as f32,
            MAX_MOTION_TEXT_LETTER_SPACING as f32,
            format!("{spacing:.2}em"),
            t,
            |s, v| s.motion.change(Change::Spacing(v.into())),
            true,
            false,
        ));
    col()
        .key("motion-fonts")
        .w_full()
        .child(word_panel(m, line, t))
        .child(font)
        .child(widgets::group_divider(t))
        .child(
            widgets::panel_section("text-colors", t)
                .pb(12.0)
                .child(widgets::section_header(&i18n::t("Color"), t).h(36.0))
                .child(palette(rgb, t)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_weight_segments_share_the_tray_and_show_the_choice() {
        use crate::capture::editor::rune_image_editor::{view, DEFAULT_WIDTH};
        use rune::{Env, Runtime};

        let path =
            std::env::temp_dir().join(format!("apexshot-rune-weights-{}.png", std::process::id()));
        image::RgbaImage::from_pixel(400, 300, image::Rgba([40, 90, 160, 255]))
            .save(&path)
            .unwrap();
        let state = State::load(Some(path)).unwrap();
        let mut rt = Runtime::new(state, view, (DEFAULT_WIDTH, 1600.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let press = |rt: &mut Runtime<State>, key: &str| {
            rt.click(key);
            for _ in 0..2 {
                rt.invalidate();
                rt.frame(0.016);
            }
        };
        for key in ["switch-motion", "motion-text-tab", "motion-text-add"] {
            press(&mut rt, key);
        }
        press(&mut rt, "motion-weight-300");
        let line = rt.state.motion.model.selected_text_segment().unwrap();
        assert_eq!((line.format.weight, line.format.bold), (300, false));

        let elements = rt.elements();
        let segments = [
            ("motion-weight-300", "Light"),
            ("motion-weight-400", "Regular"),
            ("motion-weight-500", "Medium"),
        ]
        .map(|(key, name)| {
            let segment = elements
                .iter()
                .find(|element| element.key.as_deref() == Some(key))
                .expect(key);
            let [x, y, w, h] = segment.rect;
            let label = elements
                .iter()
                .find(|element| {
                    let [left, top, width, _] = element.rect;
                    element.text.as_deref() == Some(name)
                        && left + width / 2.0 > x
                        && left + width / 2.0 < x + w
                        && top >= y - 1.0
                        && top < y + h
                })
                .expect(name);
            // Room is left on both sides of the longest name.
            assert!(label.rect[2] + 6.0 <= w, "{name}: {} in {w}", label.rect[2]);
            (w, segment.fill.a > 0.0)
        });
        let [(light, chosen), (regular, other), (medium, third)] = segments;
        assert!((light - regular).abs() < 0.5 && (medium - regular).abs() < 0.5);
        assert!(chosen && !other && !third);
    }

    #[test]
    fn styling_selected_words_and_then_the_line_keeps_unrelated_overrides() {
        let mut m = Inspector::default();
        m.model.add_text_at(0.0).unwrap();
        m.select_text(0);
        m.text.content.text = "First middle last".into();
        m.sync_content();
        m.style.toggle(2);
        m.style.toggle(0);
        m.change(Change::Weight(700));
        m.change(Change::Size(1.5));
        m.change(Change::Font("Serif".into()));
        let line = m.model.selected_text_segment().unwrap();
        let styles = &line.format.word_styles;
        assert_eq!(styles[0], styles[2]);
        assert_eq!(styles[1], MotionTextWordStyle::default());
        assert_eq!(styles[0].font_family.as_deref(), Some("Serif"));
        assert_eq!(styles[0].size_scale, Some(1.5));
        m.style.toggle(2);
        m.clear_words();
        let line = m.model.selected_text_segment().unwrap();
        assert_eq!(line.format.word_styles[0], MotionTextWordStyle::default());
        assert_eq!(line.format.word_styles[2].weight, Some(700));
        m.change(Change::Weight(300));
        let line = m.model.selected_text_segment().unwrap();
        assert_eq!(line.format.weight, 300);
        assert_eq!(line.format.word_styles[2].weight, None);
        assert_eq!(line.format.word_styles[2].size_scale, Some(1.5));
        m.style.toggle(2);
        m.text.content.text = "Short".into();
        m.sync_content();
        assert!(m.style.words.is_empty());
    }
}

fn spectrum_tile() -> El {
    thread_local! {
        static TILE: rune::Pixels = picker::raster(65,65,|u,v|{
            let (x,y)=(2.0*u-1.0,2.0*v-1.0);
            let hue=(-y).atan2(x).rem_euclid(std::f32::consts::TAU)/std::f32::consts::TAU;
            picker::hsv_to_rgb(hue,x.hypot(y).min(1.0),1.0)
        });
    }
    TILE.with(|tile| {
        el().key("motion-color-spectrum")
            .w_full()
            .h_full()
            .radius(7.0)
            .pixels_fit(tile, rune::SurfaceFit::Stretch)
            .inert()
    })
}

fn palette(rgb: [f64; 3], t: &Theme) -> El {
    let mut palette = col().w_full().gap(6.0);
    for y in 0..4 {
        let mut line = row().w_full().gap(6.0);
        for x in 0..5 {
            let i = y * 5 + x;
            let tile = el()
                .role("button")
                .focusable(true)
                .w(0.0)
                .grow(1.0)
                .h(28.0)
                .radius(widgets::FIELD_RADIUS)
                .center()
                .cursor(Cursor::Pointer)
                .border(1.0, t.border);
            if i == 0 {
                line = line.child(
                    tile.key("motion-custom-color")
                        .label("Custom color")
                        .help("Custom color")
                        .child(spectrum_tile())
                        .on_press(|s: &mut State, _: &mut Tx| s.toggle_fill(FillKind::Text)),
                );
            } else {
                let hex = options::PALETTE[i - 1];
                let [_, r, g, b] = hex.to_be_bytes();
                let color = [r, g, b].map(|c| f64::from(c) / 255.0);
                let active = rgb.iter().zip(color).all(|(a, b)| (a - b).abs() < 0.002);
                let mut tile = tile
                    .key(format!("motion-color-{i}"))
                    .label(format!("#{hex:06X}"))
                    .checked(active)
                    .fill(Color::srgb(hex));
                if active {
                    tile = tile.child(icons::icon(
                        Icon::Check,
                        16.0,
                        if g > 150 { Color::BLACK } else { Color::WHITE },
                    ));
                }
                line = line.child(tile.on_press(move |s: &mut State, _: &mut Tx| {
                    s.close_menu();
                    s.motion.apply_text_color(color);
                }));
            }
        }
        palette = palette.child(line);
    }
    palette
}
