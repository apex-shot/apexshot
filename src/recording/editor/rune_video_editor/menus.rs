//! Header actions stay out of the editing panels.
use super::{
    background, export,
    image_editor::{self, modal::ModalHost, options},
    session,
    theme::Theme,
    widgets as w, Clip, Editor,
};
use crate::i18n::{t as tr, tfmt};
use crate::recording::editor::{
    model::VideoBackground,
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
    default_preset: Option<String>,
    name: TextEdit,
    error: String,
    confirm_delete: Option<usize>,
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

impl Editor {
    pub(super) fn open_menu(&mut self, menu: Menu) {
        // An export Studio does not allow gets the card instead of the dialog.
        if menu == Menu::Export {
            let Some(c) = &self.clip else { return };
            let capabilities = crate::studio_entitlement::capabilities_for_video(&c.model);
            if !self.studio_gate(capabilities, |s, _| s.open_menu(Menu::Export), None) {
                return;
            }
        }
        let Some(c) = &mut self.clip else { return };
        c.pause();
        self.menus.open = Some(menu);
        self.menus.error.clear();
        self.menus.confirm_delete = None;
        match menu {
            Menu::Presets => {
                self.menus.presets = presets::list();
                self.menus.default_preset = crate::config::load_config().rec_video_default_preset;
                self.menus.name = TextEdit::default();
            }
            Menu::Export => {
                c.output = export::Output::new(&c.model);
                if let (None, None, Some(wake)) = (self.codecs, &self.probing, self.wake.clone()) {
                    self.probing = Some(export::probe_codecs(wake));
                }
            }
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
    fn toggle_default_preset(&mut self, index: usize) {
        let Some(p) = self.menus.presets.get(index) else {
            return;
        };
        let mut config = crate::config::load_config();
        let next = (config.rec_video_default_preset.as_ref() != Some(&p.id)).then(|| p.id.clone());
        config.rec_video_default_preset = next.clone();
        match crate::config::save_config(&config) {
            Ok(_) => self.menus.default_preset = next,
            Err(e) => self.menus.error = format!("Could not save settings: {e}"),
        }
    }
    fn delete_preset(&mut self, index: usize) {
        let Some(p) = self.menus.presets.get(index) else {
            return;
        };
        match presets::delete(&p.id) {
            Ok(()) => {
                self.menus.presets.remove(index);
                self.menus.confirm_delete = None;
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

/// The question takes the whole popover, so no row can be pressed under it.
fn delete_page(index: usize, name: &str, t: &Theme) -> El {
    col()
        .w_full()
        .gap(8.)
        .child(w::label(
            &tfmt("Delete {name}?", &[("name", name)]),
            13.,
            600.,
            t.text,
        ))
        .child(w::label(
            &tr("This permanently removes the file from disk."),
            12.,
            400.,
            t.text_muted,
        ))
        .child(
            row()
                .w_full()
                .pt(8.)
                .gap(8.)
                .justify_end()
                .child(
                    w::text_button("keep-preset", tr("Cancel"), t, false)
                        .on_press(|s: &mut Editor, _: &mut Tx| s.menus.confirm_delete = None),
                )
                .child(
                    w::text_button("confirm-delete-preset", tr("Delete"), t, true)
                        .fill(t.danger)
                        .on_press(move |s: &mut Editor, _: &mut Tx| s.delete_preset(index)),
                ),
        )
}

fn preset_list(s: &Editor, c: &Clip, t: &Theme) -> El {
    if let Some((i, p)) = s
        .menus
        .confirm_delete
        .and_then(|i| s.menus.presets.get(i).map(|p| (i, p)))
    {
        return delete_page(i, &p.name, t);
    }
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
        let default = s.menus.default_preset.as_ref() == Some(&p.id);
        list = list.child(
            row()
                .w_full()
                .gap(4.)
                .child(
                    w::text_button(format!("style-{i}"), &p.name, t, selected)
                        .grow(1.)
                        .min_w(0.)
                        .on_press(move |s: &mut Editor, _: &mut Tx| s.apply_preset(i)),
                )
                .child(
                    w::text_button(
                        format!("default-{i}"),
                        if default { "Default ✓" } else { "Default" },
                        t,
                        false,
                    )
                    .help("New recordings open with this look")
                    .on_press(move |s: &mut Editor, _: &mut Tx| s.toggle_default_preset(i)),
                )
                .child(
                    w::plain_icon_button(
                        "delete-preset",
                        image_editor::icons::Icon::Trash,
                        "Delete preset",
                        t,
                    )
                    .key(format!("delete-{i}"))
                    .size(28., 28.)
                    .on_press(move |s: &mut Editor, _: &mut Tx| s.menus.confirm_delete = Some(i)),
                ),
        );
    }
    list
}

pub(super) fn popup(s: &Editor, c: &Clip, t: &Theme) -> Vec<El> {
    let Some(menu) = s.menus.open else {
        return vec![];
    };
    if menu == Menu::Export {
        return vec![export::dialog(s, c, t)];
    }
    let height = if s.menus.confirm_delete.is_some() {
        120.
    } else {
        (180. + 36. * s.menus.presets.len() as f32).min(380.)
    };
    let content = col().w_full().px(14.).py(14.).child(preset_list(s, c, t));
    vec![
        el().key("dismiss-menu")
            .pin(Some(0.), Some(0.), Some(0.), Some(0.))
            .on_press(|s: &mut Editor, _: &mut Tx| s.menus.open = None),
        options::frame_sheet::<Editor>(content, height, t).anchored(
            "presets",
            Side::Bottom,
            Align::Start,
            8.,
        ),
    ]
}
