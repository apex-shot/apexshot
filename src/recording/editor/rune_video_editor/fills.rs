//! Adapt the shared fill picker to video project backgrounds.
use super::{
    background,
    image_editor::{
        self, appearance,
        fill::{self, Fill, FillHost, FillKind},
    },
    theme::Theme,
    widgets, Clip, Editor,
};
use crate::capture::editor::types::BackgroundStyle;
use crate::recording::editor::model::{
    background_render::render_gradient, VideoBackground, VideoGradient,
};
use rune::{el, Color, El, FileDialogOptions, Pixels, SurfaceFit, Tx};
use std::path::PathBuf;

impl FillHost for Editor {
    // The native video surface does not expose a pixel sampler.
    const SAMPLER: bool = false;
    fn fill_state(&self) -> &Option<Fill> {
        &self.fill
    }
    fn fill_mut(&mut self) -> &mut Option<Fill> {
        &mut self.fill
    }
    fn fill_style(&self) -> BackgroundStyle {
        match self.clip.as_ref().map(|c| &c.model.background) {
            Some(VideoBackground::Plain { r, g, b }) => {
                BackgroundStyle::PlainColor(fill::draw_color((*r, *g, *b)))
            }
            Some(VideoBackground::Gradient(g)) => BackgroundStyle::Gradient(g.clone()),
            _ => BackgroundStyle::None,
        }
    }
    fn write_fill(&mut self, style: BackgroundStyle) {
        let Some(c) = &mut self.clip else { return };
        c.model.background = match style {
            BackgroundStyle::PlainColor(color) => {
                let (r, g, b) = fill::bytes(color);
                VideoBackground::Plain { r, g, b }
            }
            BackgroundStyle::Gradient(g) => VideoBackground::Gradient(g),
            BackgroundStyle::None => VideoBackground::None,
            _ => return,
        };
        c.custom_image = None;
        c.decoding = None;
        c.wallpaper = None;
    }
    fn choose_fill_image(&mut self, tx: &mut Tx) {
        self.fill = None;
        let options = FileDialogOptions {
            title: "Choose background image".into(),
            ..Default::default()
        }
        .filter("Images", &["png", "jpg", "jpeg", "webp", "bmp"]);
        tx.open_file(options, |s: &mut Editor, result, _: &mut Tx| match result {
            Ok(Some(path)) => s.drop_fill_image(&[path]),
            Ok(None) => {}
            Err(e) => s.status = format!("Image picker: {e}"),
        });
    }
    fn drop_fill_image(&mut self, paths: &[PathBuf]) {
        let Some(path) = paths
            .iter()
            .find(|p| image_editor::is_supported_image(p))
            .cloned()
        else {
            return;
        };
        let (Some(c), Some(wake)) = (&mut self.clip, self.wake.clone()) else {
            return;
        };
        self.fill = None;
        // Keep the previous fill until the replacement actually decodes.
        c.custom_image = Some((
            path.clone(),
            background(wake, move || image_editor::wallpaper_pixels(&path)),
        ));
    }
}

pub(super) struct GradientPreview {
    spec: VideoGradient,
    dims: (u32, u32),
    pub pixels: Pixels,
}

impl Clip {
    pub(super) fn poll_background(&mut self, status: &mut String) -> bool {
        let mut changed = false;
        if let Some(result) = self
            .custom_image
            .as_ref()
            .and_then(|(_, rx)| match rx.try_recv() {
                Ok(result) => Some(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some(None),
            })
        {
            let (path, _) = self.custom_image.take().unwrap();
            if let Some(pixels) = result {
                self.decoding = None;
                self.wallpaper = Some(pixels);
                self.model.background = VideoBackground::Wallpaper(path);
            } else {
                *status = "Could not read this background image".into();
            }
            changed = true;
        }
        let VideoBackground::Gradient(spec) = &self.model.background else {
            return self.gradient.take().is_some() || changed;
        };
        let dims = self.model.output_dimensions();
        if self
            .gradient
            .as_ref()
            .is_some_and(|g| g.dims == dims && &g.spec == spec)
        {
            return changed;
        }
        // Preserve the frame aspect for directional gradients, without
        // allocating a full output-sized surface on each point drag.
        let scale = 480. / f64::from(dims.0.max(dims.1).max(1));
        let side = |n| (f64::from(n) * scale).round().max(1.) as u32;
        let bitmap = render_gradient(spec, side(dims.0), side(dims.1));
        let rgba = bitmap
            .pixels
            .chunks_exact(3)
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect();
        self.gradient = Some(GradientPreview {
            spec: spec.clone(),
            dims,
            pixels: Pixels::from_rgba(bitmap.width, bitmap.height, rgba),
        });
        true
    }
}

pub(super) fn fields(s: &Editor, c: &Clip, t: &Theme) -> [El; 2] {
    let swatch = || el().size(18., 18.).radius(4.);
    let color = match &c.model.background {
        VideoBackground::Plain { r, g, b } => Some((
            swatch().fill(Color::srgba_u8(*r, *g, *b, 255)),
            format!("#{r:02X}{g:02X}{b:02X}"),
        )),
        VideoBackground::Gradient(_) => c.gradient.as_ref().map(|g| {
            (
                swatch().pixels_fit(&g.pixels, SurfaceFit::Fill),
                "Gradient".into(),
            )
        }),
        _ => None,
    };
    let image = if c.custom_image.is_some() {
        Some((swatch().fill(t.hover), "Loading…".into()))
    } else if let VideoBackground::Wallpaper(path) = &c.model.background {
        let name = s
            .wallpapers
            .iter()
            .position(|w| &w.path == path)
            .map_or_else(
                || appearance::short_name(path),
                |i| format!("Wallpaper {}", i + 1),
            );
        let thumb = match &c.wallpaper {
            Some(p) => swatch().pixels_fit(p, SurfaceFit::Fill),
            None => swatch().fill(t.hover),
        };
        Some((thumb, name))
    } else {
        None
    };
    let field = |key, title, chosen, empty, kind| {
        widgets::property_row(
            title,
            appearance::picker_field(
                key,
                title,
                chosen,
                empty,
                if kind == FillKind::Image {
                    "clear-background-image"
                } else {
                    "clear-background-color"
                },
                t,
                move |s: &mut Editor, _| fill::open_background(s, kind),
                |s| s.write_fill(BackgroundStyle::None),
            ),
            t,
        )
    };
    [
        field(
            "background-color",
            "Color",
            color,
            "Choose color",
            FillKind::Color,
        ),
        field(
            "background-image",
            "Image",
            image,
            "Choose image",
            FillKind::Image,
        ),
    ]
}

pub(super) fn menu(s: &Editor, t: &Theme) -> Option<El> {
    let popup = fill::popover(s, t)?;
    Some(
        el().absolute(0., 0.)
            .w_full()
            .h_full()
            .on_press(|s: &mut Editor, _: &mut Tx| s.fill = None)
            .child(popup),
    )
}
