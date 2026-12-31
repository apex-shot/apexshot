//! Renders each design to a PNG for review:
//! `APEXSHOT_CARD_SNAPSHOTS=<dir> cargo test --features rune-cards --lib
//! snapshot_every_card -- --ignored`

use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};
use rune::{el, App, AppSpec, Color, Cx, El};

use super::content;
use super::shell::theme;
use super::styles;

/// Which window, and which way of drawing it.
#[derive(Clone, Copy)]
struct Sheet {
    style: char,
    index: usize,
    dark: bool,
}

fn view(sheet: &Sheet, _: &mut Cx<Sheet>) -> El {
    let th = theme(sheet.dark);
    let desk = if sheet.dark { 0x1E1E20 } else { 0xD6D7DB };
    let windows = content::all();
    let card = match sheet.style {
        'a' => styles::with_icon(&th, &windows[sheet.index]),
        'b' => styles::with_stage(&th, &windows[sheet.index]),
        'c' => styles::with_keycap(&th, &windows[sheet.index]),
        _ => styles::monitor_picker(&th),
    };
    el().w_full()
        .h_full()
        .fill(Color::srgb(desk))
        .center()
        .child(card)
}

fn render(directory: &str, name: &str, size: (f32, f32), sheet: Sheet) {
    let app = App::new(AppSpec::without_init("Cards", size, view)).with_state(sheet);
    let config = HeadlessStepperConfig {
        size: Some(size),
        scale: 2.0,
        dark: sheet.dark,
        ..Default::default()
    };
    let mut stepper = HeadlessStepper::new(app, config).expect("a headless window");
    for _ in 0..20 {
        stepper.step_frame().expect("a frame");
    }
    let frame = stepper.read_rgba_buffer().expect("pixels");
    image::save_buffer(
        std::path::Path::new(directory).join(format!("{name}.png")),
        &frame.bytes,
        frame.width,
        frame.height,
        image::ColorType::Rgba8,
    )
    .expect("a PNG");
}

#[test]
#[ignore = "writes PNGs and needs a graphics adapter"]
fn snapshot_every_card() {
    let Ok(directory) = std::env::var("APEXSHOT_CARD_SNAPSHOTS") else {
        return;
    };
    let windows = content::all();
    for (theme, dark) in [("dark", true), ("light", false)] {
        for (style, size) in [
            ('a', (420.0, 450.0)),
            ('b', (400.0, 500.0)),
            ('c', (550.0, 290.0)),
        ] {
            for (index, window) in windows.iter().enumerate() {
                let sheet = Sheet { style, index, dark };
                let name = format!("{theme}-{style}-{}", window.name);
                render(&directory, &name, size, sheet);
            }
        }
        let sheet = Sheet {
            style: 'm',
            index: 0,
            dark,
        };
        render(
            &directory,
            &format!("{theme}-monitors"),
            (500.0, 320.0),
            sheet,
        );
    }
}
