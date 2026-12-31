//! Renders each design to a PNG for review:
//! `APEXSHOT_CARD_SNAPSHOTS=<dir> cargo test --features rune-cards --lib
//! snapshot_every_card -- --ignored`

use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};
use rune::{el, App, AppSpec, Color, Cx, El};

use super::cards;
use super::shell::Look;

#[derive(Clone, Copy)]
struct Sheet {
    draw: fn(&Look) -> El,
    dark: bool,
}

fn view(sheet: &Sheet, _: &mut Cx<Sheet>) -> El {
    let look = Look::new(sheet.dark);
    let desk = if sheet.dark { 0x0E0E10 } else { 0xE4E5E9 };
    el().w_full()
        .h_full()
        .fill(Color::srgb(desk))
        .center()
        .child((sheet.draw)(&look))
}

type Design = (&'static str, (f32, f32), fn(&Look) -> El);

const DESIGNS: &[Design] = &[
    ("studio", (420.0, 560.0), cards::studio_offer),
    ("storage", (420.0, 540.0), cards::storage_full),
    ("sign-in", (420.0, 510.0), cards::sign_in),
    ("device-code", (420.0, 570.0), cards::device_code),
    ("connected", (420.0, 420.0), cards::connected),
    ("update", (420.0, 490.0), cards::update_available),
    ("downloading", (420.0, 480.0), cards::update_downloading),
    ("update-failed", (420.0, 480.0), cards::update_failed),
    ("ai-names", (420.0, 530.0), cards::ai_names),
    ("ai-trial-over", (420.0, 530.0), cards::ai_trial_over),
    ("monitors", (600.0, 460.0), cards::monitor_picker),
];

#[test]
#[ignore = "writes PNGs and needs a graphics adapter"]
fn snapshot_every_card() {
    let Ok(directory) = std::env::var("APEXSHOT_CARD_SNAPSHOTS") else {
        return;
    };
    for &(name, size, draw) in DESIGNS {
        for (theme, dark) in [("dark", true), ("light", false)] {
            let app = App::new(AppSpec::without_init("Cards", size, view))
                .with_state(Sheet { draw, dark });
            let config = HeadlessStepperConfig {
                size: Some(size),
                scale: 2.0,
                dark,
                ..Default::default()
            };
            let mut stepper = HeadlessStepper::new(app, config).expect("a headless window");
            for _ in 0..30 {
                stepper.step_frame().expect("a frame");
            }
            let frame = stepper.read_rgba_buffer().expect("pixels");
            image::save_buffer(
                std::path::Path::new(&directory).join(format!("{theme}-{name}.png")),
                &frame.bytes,
                frame.width,
                frame.height,
                image::ColorType::Rgba8,
            )
            .expect("a PNG");
        }
    }
}
