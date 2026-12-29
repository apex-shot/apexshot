//! Experimental Rune shell for the image editor.
//!
//! This module is gated behind the `rune-editor` feature and selected with
//! `APEXSHOT_EDITOR_BACKEND=rune`; the GTK editor remains the default while the
//! Rune implementation is brought to parity.

use rune::{App, AppSpec, Color, Cx, El, Pixels, SurfaceFit, Titlebar, Tx, col, el, row, text};
use std::path::PathBuf;

use super::EditorError;

const DEFAULT_WIDTH: f32 = 1560.0;
const DEFAULT_HEIGHT: f32 = 900.0;
const MIN_WIDTH: f32 = 980.0;
const MIN_HEIGHT: f32 = 560.0;
const TOP_CHROME_HEIGHT: f32 = 56.0;

struct RuneEditorState {
    pixels: Pixels,
    title: String,
    empty: bool,
}

impl RuneEditorState {
    fn load(path: Option<PathBuf>) -> Result<Self, EditorError> {
        let Some(path) = path else {
            return Ok(Self {
                pixels: Pixels::new(),
                title: "ApexShot Editor".to_string(),
                empty: true,
            });
        };
        if !path.exists() {
            return Err(EditorError::MissingFile(path));
        }
        let image =
            super::window::load_editor_image(&path).map_err(EditorError::ImageLoad)?;
        let (width, height) = image.dimensions();
        let title = path
            .file_name()
            .and_then(|name| name.to_str())
            .map(|name| format!("{name} — ApexShot Editor"))
            .unwrap_or_else(|| "ApexShot Editor".to_string());
        Ok(Self {
            pixels: Pixels::from_rgba(width, height, image.into_raw()),
            title,
            empty: false,
        })
    }
}

fn view(s: &RuneEditorState, cx: &mut Cx<RuneEditorState>) -> El {
    let dark = cx.system_dark();
    let t = rune::tok::theme(dark);
    let close = el()
        .key("close")
        .role("button")
        .label("Close")
        .focusable(true)
        .size(28.0, 28.0)
        .radius(14.0)
        .fill(rune::tok::accent(0, dark))
        .on_press(|_: &mut RuneEditorState, tx: &mut Tx| tx.close_window())
        .child(text("×").color(Color::WHITE));
    let chrome = row()
        .key("top-chrome")
        .w_full()
        .h(TOP_CHROME_HEIGHT)
        .px(16.0)
        .items_center()
        .justify_between()
        .window_drag()
        .child(text(s.title.as_str()).color(t.text))
        .child(close);
    let body = if s.empty {
        col()
            .key("empty-state")
            .grow(1.0)
            .w_full()
            .center()
            .gap(8.0)
            .child(text("Drop an image here").color(t.text))
            .child(text("or launch with an image path").color(t.text))
    } else {
        col()
            .key("canvas")
            .grow(1.0)
            .w_full()
            .min_h(0.0)
            .px(24.0)
            .py(16.0)
            .child(
                el()
                    .key("image")
                    .grow(1.0)
                    .w_full()
                    .min_h(0.0)
                    .pixels_fit(&s.pixels, SurfaceFit::Fit),
            )
    };
    col()
        .key("root")
        .w_full()
        .h_full()
        .fill(t.bg)
        .child(chrome)
        .child(body)
}

pub(super) fn open_image_editor(path: Option<PathBuf>) -> Result<(), EditorError> {
    crate::usage_telemetry::record_editor_opened();
    let state = RuneEditorState::load(path)?;
    let spec = AppSpec {
        min_size: Some((MIN_WIDTH, MIN_HEIGHT)),
        ..AppSpec::without_init("ApexShot Editor", (DEFAULT_WIDTH, DEFAULT_HEIGHT), view)
    };
    App::new(spec)
        .with_state(state)
        .titlebar(
            Titlebar::new(TOP_CHROME_HEIGHT)
                .own_frame(true)
                .controls(false),
        )
        .run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn renders_the_image_canvas_headlessly() {
        let state = RuneEditorState {
            pixels: Pixels::from_rgba(2, 2, vec![255; 16]),
            title: "test.png — ApexShot Editor".to_string(),
            empty: false,
        };
        let mut rt = Runtime::new(
            state,
            view,
            (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find("image").is_some());
        assert!(rt.find("close").is_some());
    }
}
