//! The motion editor's top-centre frame chip, with video output dimensions.
use super::{
    crop::Crop,
    image_editor::{icons::Icon, options},
    theme::Theme,
    widgets as w, Clip, Editor,
};
use crate::recording::editor::{
    model::DimensionPreset,
    window::frame_picker::{ratio_size, PICKER_RATIO_ORDER, SOCIAL_GROUPS},
};
use rune::{col, el, row, Align, El, Side, TextEdit, Tx};

#[derive(Default)]
pub(super) struct Picker {
    pub open: bool,
    width: TextEdit,
    height: TextEdit,
    invalid: bool,
    // Multiple named presets can have the same dimensions.
    chosen: Option<&'static str>,
}

fn dimension(text: &str) -> Option<u32> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|n| (16..=7680).contains(n))
}

impl Editor {
    fn toggle_frame(&mut self, _: &mut Tx) {
        let Some(c) = &mut self.clip else { return };
        if self.loading.is_some() {
            return;
        }
        self.frame.open = !self.frame.open;
        if !self.frame.open {
            return;
        }
        c.pause();
        c.model.set_add_zoom_tool(false);
        let (width, height) = c.model.output_dimensions();
        self.frame.width = TextEdit::default();
        self.frame.height = TextEdit::default();
        self.frame.width.text = width.to_string();
        self.frame.height.text = height.to_string();
        self.frame.invalid = false;
    }

    fn submit_frame(&mut self) {
        let Some(c) = &mut self.clip else { return };
        let (Some(width), Some(height)) = (
            dimension(&self.frame.width.text),
            dimension(&self.frame.height.text),
        ) else {
            self.frame.invalid = true;
            return;
        };
        if (width, height) != c.model.output_dimensions() {
            c.model.apply_aspect_ratio(width, height);
            self.frame.chosen = None;
        }
        self.frame.open = false;
    }

    fn start_crop(&mut self, _: &mut Tx) {
        if self.export.is_some() || self.loading.is_some() {
            return;
        }
        let Some(c) = &mut self.clip else { return };
        c.pause();
        c.model.set_add_zoom_tool(false);
        self.frame.open = false;
        self.crop = Some(Crop::new(&c.model));
    }
}

pub(super) fn bar(s: &Editor, c: &Clip, t: &Theme) -> El {
    if let Some(crop) = &s.crop {
        return crop.bar(t);
    }
    let caption = if c.model.dimension_preset == DimensionPreset::Custom {
        let (width, height) = c.model.canvas_dimensions();
        format!("{width} × {height}")
    } else {
        c.model.canvas_label().to_owned()
    };
    options::pill(t)
        .key("frame-bar")
        .gap(0.0)
        .child(
            options::dropdown(
                "frame-ratio",
                "Canvas ratio",
                options::frame_face(&caption, t),
                s.frame.open,
                t,
            )
            .h(34.0)
            .on_press(Editor::toggle_frame),
        )
        .child(w::divider(t))
        .child(
            w::icon_button(
                "tool-crop",
                Icon::Crop,
                "Crop recording",
                c.model.crop.is_some(),
                t,
            )
            .disabled(s.export.is_some() || s.loading.is_some())
            .on_press(Editor::start_crop),
        )
}

fn selected(c: &Clip, chosen: Option<&'static str>) -> Option<&'static str> {
    if !c.model.has_fixed_frame() {
        return None;
    }
    let size = c.model.canvas_dimensions();
    let ratios = PICKER_RATIO_ORDER
        .into_iter()
        .filter(|label| ratio_size(label) == Some(size));
    let social = SOCIAL_GROUPS
        .into_iter()
        .flat_map(|(_, frames)| frames)
        .filter(|p| (p.width, p.height) == size)
        .map(|p| p.key);
    let mut matches = ratios.chain(social);
    let first = matches.next();
    chosen
        .filter(|key| matches.any(|candidate| candidate == *key))
        .or(first)
}

fn tile(
    key: &'static str,
    name: &str,
    detail: Option<&str>,
    size: (u32, u32),
    active: bool,
    t: &Theme,
) -> El {
    options::ratio_tile(
        format!("frame-{key}"),
        size.0 as f32 / size.1 as f32,
        name,
        detail,
        active,
        t,
    )
    .on_press(move |s: &mut Editor, _: &mut Tx| {
        let Some(c) = &mut s.clip else { return };
        if active {
            c.model.reset_aspect_ratio();
            s.frame.chosen = None;
        } else {
            c.model.apply_aspect_ratio(size.0, size.1);
            s.frame.chosen = Some(key);
        }
        s.frame.open = false;
    })
}

pub(super) fn menu(s: &Editor, c: &Clip, t: &Theme) -> Vec<El> {
    if !s.frame.open {
        return Vec::new();
    }
    let active = selected(c, s.frame.chosen);
    let mut body = col().w_full().px(12.0).py(12.0).gap(10.0).child(
        row()
            .gap(6.0)
            .child(options::size_field(
                "frame-width",
                "W",
                &s.frame.width,
                |s: &mut Editor| &mut s.frame.width,
                Editor::submit_frame,
                t,
            ))
            .child(options::size_field(
                "frame-height",
                "H",
                &s.frame.height,
                |s: &mut Editor| &mut s.frame.height,
                Editor::submit_frame,
                t,
            )),
    );
    if s.frame.invalid {
        body = body.child(w::label(
            "Use 16–7680 pixels for each side.",
            12.0,
            500.0,
            t.danger,
        ));
    }
    body = body.child(
        row()
            .w_full()
            .justify_between()
            .child(
                w::text_button("frame-original", "Original", t, false).on_press(
                    |s: &mut Editor, _: &mut Tx| {
                        if let Some(c) = &mut s.clip {
                            c.model.reset_aspect_ratio();
                        }
                        s.frame = Picker::default();
                    },
                ),
            )
            .child(
                w::text_button("frame-apply", "Apply size", t, true)
                    .on_press(|s: &mut Editor, _: &mut Tx| s.submit_frame()),
            ),
    );
    for group in PICKER_RATIO_ORDER.chunks(3) {
        let mut line = row().w_full().justify_between();
        for &ratio in group {
            if let Some(size) = ratio_size(ratio) {
                line = line.child(tile(ratio, ratio, None, size, active == Some(ratio), t));
            }
        }
        body = body.child(line);
    }
    for (heading, group) in SOCIAL_GROUPS {
        let mut line = row().w_full().gap(12.0);
        for p in group {
            line = line.child(tile(
                p.key,
                p.name,
                Some(p.ratio),
                (p.width, p.height),
                active == Some(p.key),
                t,
            ));
        }
        body = body
            .child(w::vdivider(t))
            .child(w::label(heading, 12.0, 700.0, t.text))
            .child(line);
    }
    vec![
        el().key("frame-dismiss")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .on_press(|s: &mut Editor, _: &mut Tx| s.frame.open = false),
        options::frame_sheet::<Editor>(body, s.canvas[1].clamp(240.0, 560.0), t).anchored(
            "frame-bar",
            Side::Bottom,
            Align::Center,
            8.0,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_frame_input_uses_the_video_picker_limits() {
        assert_eq!(dimension(" 1921 "), Some(1921));
        assert_eq!(dimension("16"), Some(16));
        assert_eq!(dimension("7680"), Some(7680));
        for bad in ["15", "7681", "2.5", "", "-4"] {
            assert_eq!(dimension(bad), None);
        }
    }
}
