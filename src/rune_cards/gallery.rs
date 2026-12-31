//! Renders each card to a PNG for review:
//! `APEXSHOT_CARD_SNAPSHOTS=<dir> cargo test --features rune-cards --lib
//! snapshot_every_card -- --ignored`

use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};
use rune::{el, App, AppSpec, Color, Cx, El, TextEdit};

use super::card::{self, Card, WIDTH};
use super::window::Appearance;
use super::{ai_names, cloud_limit, studio};
use crate::ai_names::CardKind;
use crate::capture::editor::rune_image_editor::theme::{theme, Theme};
use crate::cloud::upload::{CloudLimit, CloudLimitKind};

type Sample = fn(&Theme) -> Card;

fn offer(pasting: bool, th: &Theme) -> Card {
    let state = studio::State {
        appearance: Appearance::load(),
        title: "Unlock ApexShot Studio".into(),
        body: "Professional tools for presenting your captures.".into(),
        pasting,
        token: TextEdit::new(String::new()),
        refused: None,
    };
    studio::content(&state, th)
}

fn names(kind: CardKind, named: usize) -> Card {
    ai_names::content(&ai_names::State {
        appearance: Appearance::load(),
        kind,
        named,
        studio: false,
    })
}

fn full(kind: CloudLimitKind) -> Card {
    let max = match kind {
        CloudLimitKind::MonthlyUploads => 10,
        _ => 500 * 1024 * 1024,
    };
    cloud_limit::content(&cloud_limit::State {
        appearance: Appearance::load(),
        limit: CloudLimit {
            kind,
            message: String::new(),
            used: Some(max),
            max: Some(max),
            resets_at: None,
        },
        almost: false,
    })
}

const SAMPLES: &[(&str, Sample)] = &[
    ("studio", |th| offer(false, th)),
    ("studio-license", |th| offer(true, th)),
    ("ai-names", |_| names(CardKind::TryAiNames, 0)),
    ("ai-trial-over", |_| names(CardKind::TrialEnded, 25)),
    ("storage", |_| full(CloudLimitKind::Storage)),
    ("uploads", |_| full(CloudLimitKind::MonthlyUploads)),
];

#[derive(Clone, Copy)]
struct Sheet {
    sample: Sample,
    dark: bool,
}

/// The card with the corners and hairline its window gives it.
fn view(sheet: &Sheet, _: &mut Cx<Sheet>) -> El {
    let th = theme(sheet.dark);
    let desk = if sheet.dark { 0x1E1E20 } else { 0xD6D7DB };
    el().w_full()
        .h_full()
        .fill(Color::srgb(desk))
        .center()
        .child(
            el().w(WIDTH)
                .radius(10.0)
                .clip_rounded(10.0)
                .border(1.0, th.border_strong)
                .child(card::view(&th, (sheet.sample)(&th), |_, button| button)),
        )
}

#[test]
#[ignore = "writes PNGs and needs a graphics adapter"]
fn snapshot_every_card() {
    let Ok(directory) = std::env::var("APEXSHOT_CARD_SNAPSHOTS") else {
        return;
    };
    let size = (WIDTH + 40.0, 540.0);
    for &(name, sample) in SAMPLES {
        for (theme, dark) in [("dark", true), ("light", false)] {
            let app = App::new(AppSpec::without_init("Cards", size, view))
                .with_state(Sheet { sample, dark });
            let config = HeadlessStepperConfig {
                size: Some(size),
                scale: 2.0,
                dark,
                ..Default::default()
            };
            let mut stepper = HeadlessStepper::new(app, config).expect("a headless window");
            for _ in 0..20 {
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
