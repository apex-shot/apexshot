//! Header actions stay out of the editing panels.
use super::{
    background,
    image_editor::{self, options},
    session,
    theme::Theme,
    widgets as w, Clip, Editor, VideoEditState,
};
use crate::recording::editor::{
    model::{DimensionPreset, ExportQuality, VideoBackground},
    presets::{self, Preset},
};
use rune::{col, el, row, text_input, Align, El, Side, TextEdit, TextStyle, Tx};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Menu {
    Presets,
    Export,
}

#[derive(Default)]
pub(super) struct Menus {
    pub open: Option<Menu>,
    pub choice: Option<Choice>,
    presets: Vec<Preset>,
    name: TextEdit,
    error: String,
}

pub(super) struct Choice {
    key: &'static str,
    names: Vec<&'static str>,
    selected: Option<usize>,
    apply: Box<dyn Fn(&mut Clip, usize)>,
}

pub(super) fn select<T: Copy + PartialEq + 'static>(
    key: &'static str,
    items: &[(&'static str, T)],
    current: T,
    set: fn(&mut Clip, T),
    t: &Theme,
) -> El {
    let selected = items.iter().position(|(_, v)| *v == current);
    let caption = selected.map_or("Custom", |i| items[i].0);
    let items = items.to_vec();
    options::dropdown(key, caption, w::label(caption, 12., 500., t.text), false, t)
        .w_full()
        .justify_between()
        .fill(t.hover)
        .on_press(move |s: &mut Editor, _: &mut Tx| {
            let values = items.clone();
            s.menus.choice = Some(Choice {
                key,
                selected,
                names: items.iter().map(|p| p.0).collect(),
                apply: Box::new(move |c, i| set(c, values[i].1)),
            });
        })
}

pub(super) fn choice_popup(s: &Editor, t: &Theme) -> Vec<El> {
    let Some(choice) = &s.menus.choice else {
        return vec![];
    };
    let mut list = col()
        .w(154.)
        .padding(5.)
        .radius(9.)
        .fill(t.panel)
        .border(1., t.border);
    for (i, name) in choice.names.iter().enumerate() {
        list = list.child(
            options::list_row(
                format!("{}-item-{i}", choice.key),
                name,
                choice.selected == Some(i),
                t,
            )
            .w_full()
            .on_press(move |s: &mut Editor, _: &mut Tx| {
                if let (Some(c), Some(pick)) = (&mut s.clip, s.menus.choice.take()) {
                    (pick.apply)(c, i);
                }
            }),
        );
    }
    vec![
        el().key("dismiss-choice")
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
            .on_press(|s: &mut Editor, _: &mut Tx| s.menus.choice = None),
        list.anchored(choice.key, Side::Bottom, Align::End, 4.),
    ]
}

pub(super) struct Output {
    pub size: DimensionPreset,
    pub quality: ExportQuality,
}

impl Output {
    pub fn new(m: &VideoEditState) -> Self {
        Self {
            size: m.dimension_preset,
            quality: m.quality,
        }
    }
}

impl Editor {
    pub(super) fn open_menu(&mut self, menu: Menu) {
        let Some(c) = &mut self.clip else { return };
        c.pause();
        self.menus.open = Some(menu);
        self.menus.error.clear();
        match menu {
            Menu::Presets => {
                self.menus.presets = presets::list();
                self.menus.name = TextEdit::default();
            }
            Menu::Export => c.output = Output::new(&c.model),
        }
    }
    fn save_preset(&mut self, _: &mut Tx) {
        let Some(c) = &self.clip else { return };
        let name = self.menus.name.text.trim();
        if name.is_empty() {
            self.menus.error = "Enter a preset name".into();
            return;
        }
        if self
            .menus
            .presets
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(name))
        {
            self.menus.error = "That name is already in use".into();
            return;
        }
        let result = presets::from_state(&c.model, name).and_then(|mut p| {
            if matches!(c.model.background, VideoBackground::Wallpaper(_))
                && p.stage.selection.is_none()
            {
                return Err("Choose a bundled wallpaper or color first".into());
            }
            p.zoom_camera = Some(c.model.zoom_camera);
            presets::save(&p)
        });
        match result {
            Ok(()) => {
                self.status = format!("Preset saved: {name}");
                self.menus.open = None;
            }
            Err(e) => self.menus.error = e,
        }
    }
    fn apply_preset(&mut self, index: usize) {
        let (Some(c), Some(p), Some(wake)) = (
            &mut self.clip,
            self.menus.presets.get(index),
            self.wake.clone(),
        ) else {
            return;
        };
        let mut model = c.model.clone();
        presets::apply_to_state(&mut model, p);
        if let Some(camera) = p.zoom_camera {
            model.zoom_camera = camera.clamped();
        }
        if !session::supported(&model.to_project()) {
            self.menus.error = "This preset needs the default editor".into();
            return;
        }
        c.custom_image = None;
        c.wallpaper = None;
        c.decoding = if let VideoBackground::Wallpaper(path) = &model.background {
            let path = path.clone();
            Some(background(wake, move || {
                image_editor::wallpaper_pixels(&path)
            }))
        } else {
            None
        };
        c.model = model;
        self.status = format!("Applied {}", p.name);
        self.menus.open = None;
    }
}

pub(super) fn presets_button(s: &Editor, t: &Theme) -> El {
    let (key, label, menu) = ("presets", "Presets", Menu::Presets);
    options::dropdown(
        key,
        label,
        w::label(label, 13., 600., t.text),
        s.menus.open == Some(menu),
        t,
    )
    .disabled(s.loading.is_some() || s.export.is_some())
    .on_press(move |s: &mut Editor, _: &mut Tx| s.open_menu(menu))
}

fn preset_list(s: &Editor, c: &Clip, t: &Theme) -> El {
    let mut list = col()
        .w_full()
        .gap(8.)
        .child(w::label("Save current style", 13., 600., t.text))
        .child(w::label(
            "Background, cursor and camera motion",
            12.,
            400.,
            t.text_muted,
        ))
        .child(
            row()
                .w_full()
                .gap(6.)
                .child(
                    row()
                        .grow(1.)
                        .min_w(0.)
                        .h(32.)
                        .px(8.)
                        .radius(6.)
                        .fill(t.hover)
                        .items_center()
                        .child(
                            text_input(&s.menus.name, TextStyle::new(13., 400.))
                                .key("preset-name")
                                .label("Preset name")
                                .placeholder("Preset name", t.text_muted)
                                .grow(1.)
                                .min_w(0.)
                                .color(t.text)
                                .on_edit(|s: &mut Editor| &mut s.menus.name)
                                .on_submit(Editor::save_preset),
                        ),
                )
                .child(
                    w::text_button("save-preset", "Save", t, true).on_press(Editor::save_preset),
                ),
        );
    if !s.menus.error.is_empty() {
        list = list.child(w::label(&s.menus.error, 12., 500., t.text));
    }
    if !s.menus.presets.is_empty() {
        list = list
            .child(w::group_divider(t))
            .child(w::label("Saved presets", 13., 600., t.text));
    }
    for (i, p) in s.menus.presets.iter().enumerate() {
        let selected = presets::look_matches(&c.model, p)
            && p.zoom_camera.is_none_or(|v| v == c.model.zoom_camera);
        list = list.child(
            w::text_button(format!("style-{i}"), &p.name, t, selected)
                .on_press(move |s: &mut Editor, _: &mut Tx| s.apply_preset(i)),
        );
    }
    list
}

fn export(c: &Clip, t: &Theme) -> El {
    use DimensionPreset::*;
    use ExportQuality::*;
    let mut sizes = vec![
        ("Auto", Original),
        ("1080p", P1080),
        ("720p", P720),
        ("480p", P480),
    ];
    if c.model.dimension_preset == Custom {
        sizes[0] = ("Frame", Custom);
    }
    let mut preview = c.model.clone();
    preview.dimension_preset = c.output.size;
    let (width, height) = preview.output_dimensions();
    col()
        .w_full()
        .gap(10.)
        .child(w::label("Export MP4", 15., 600., t.text))
        .child(w::label(
            &format!("Resolution  ·  {width} × {height}"),
            12.,
            500.,
            t.text_secondary,
        ))
        .child(super::view::choices(
            "resolution",
            &sizes,
            c.output.size,
            |c, v| c.output.size = v,
            t,
        ))
        .child(w::label("Quality", 12., 500., t.text_secondary))
        .child(super::view::choices(
            "quality",
            &[("Balanced", Balanced), ("High", High), ("Ultra", Ultra)],
            c.output.quality,
            |c, v| c.output.quality = v,
            t,
        ))
        .child(
            w::text_button("export-file", "Choose destination…", t, true).on_press(
                |s: &mut Editor, tx: &mut Tx| {
                    s.menus.open = None;
                    s.export_dialog(tx)
                },
            ),
        )
}

pub(super) fn popup(s: &Editor, c: &Clip, t: &Theme) -> Vec<El> {
    let Some(menu) = s.menus.open else {
        return vec![];
    };
    let (anchor, height, content) = match menu {
        Menu::Presets => (
            "presets",
            (160. + 44. * s.menus.presets.len() as f32).min(380.),
            preset_list(s, c, t),
        ),
        Menu::Export => ("export", 260., export(c, t)),
    };
    vec![
        el().key("dismiss-menu")
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
            .on_press(|s: &mut Editor, _: &mut Tx| s.menus.open = None),
        options::frame_sheet::<Editor>(col().w_full().px(14.).py(14.).child(content), height, t)
            .anchored(
                anchor,
                Side::Bottom,
                if menu == Menu::Export {
                    Align::End
                } else {
                    Align::Start
                },
                8.,
            ),
    ]
}
