//! Renders each card to a PNG for review:
//! `APEXSHOT_CARD_SNAPSHOTS=<dir> cargo test --features rune-cards --lib
//! snapshot_every_card -- --ignored`

use rune::tooling::{HeadlessStepper, HeadlessStepperConfig};
use rune::{el, App, AppSpec, Color, Cx, El};

use super::window::Appearance;
use super::{ai_names, cloud_limit, display_picker, sign_in, studio, update};
use crate::ai_names::CardKind;
use crate::capture::editor::rune_image_editor::theme::{theme, Theme};
use crate::cloud::auth::DeviceLogin;
use crate::cloud::upload::{CloudLimit, CloudLimitKind};
use crate::rune_ui::card::{self, Card, WIDTH};
use crate::update::UpdateInfo;
use crate::update_window::download::Downloaded;
use crate::update_window::install::{InstallMethod, PackageFormat};
use crate::update_window::release::{ReleaseAsset, SelectedAssets};

type Sample = fn(&Theme) -> Card;

fn offer(pasting: bool, th: &Theme) -> Card {
    let mut state = studio::State::new(
        "Unlock ApexShot Studio".into(),
        "Professional tools for presenting your captures.".into(),
        studio::Services::system(),
        Appearance::load(),
    );
    state.pasting = pasting;
    studio::content(&state, th)
}

fn names(kind: CardKind, named: usize) -> Card {
    ai_names::content(&ai_names::State {
        appearance: Appearance::load(),
        services: ai_names::Services::system(),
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
        services: cloud_limit::Services::system(),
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

fn signing_in(step: sign_in::Step, th: &Theme) -> Card {
    let mut state = sign_in::State::new(
        sign_in::Purpose::Upload,
        sign_in::Services::system(),
        Appearance::load(),
    );
    state.step = step;
    sign_in::content(&state, th)
}

fn waiting() -> sign_in::Step {
    let mut code = sign_in::Code::default();
    code.login = Some(DeviceLogin {
        device_code: String::new(),
        user_code: "KQ7D-M2XF".into(),
        verification_uri: "https://apexshot.org/device".into(),
        verification_uri_complete: None,
        interval_secs: 5,
        expires_in_secs: 900,
    });
    code.seconds_left = 872;
    sign_in::Step::Code(code)
}

fn asset(name: &str) -> ReleaseAsset {
    ReleaseAsset {
        name: name.into(),
        browser_download_url: String::new(),
        size: 48_200_000,
    }
}

fn updating(set: fn(&mut update::State), th: &Theme) -> Card {
    let mut state = update::State::new(
        UpdateInfo {
            version: "0.9.0".into(),
            release_url: "https://example.com/releases".into(),
            studio_release_timestamp: None,
            studio_key_fingerprint: None,
        },
        InstallMethod::PackageKit(PackageFormat::Deb),
        true,
        update::Services::system(),
        Appearance::load(),
    );
    state.assets = Some(SelectedAssets {
        package: asset("apexshot_0.9.0-1_amd64.deb"),
        checksums: asset("SHA256SUMS"),
        extension: None,
    });
    state.downloaded = Some(Downloaded {
        package: "apexshot_0.9.0-1_amd64.deb".into(),
        package_name: "apexshot_0.9.0-1_amd64.deb".into(),
        extension: None,
    });
    state.transfer = update::Transfer {
        name: "apexshot_0.9.0-1_amd64.deb".into(),
        status: "Downloading...".into(),
        received: 20_100_000,
        total: Some(48_200_000),
        rate: 3_400_000.0,
        done: 0.42,
    };
    set(&mut state);
    update::content(&state, th)
}

const SAMPLES: &[(&str, Sample)] = &[
    ("studio", |th| offer(false, th)),
    ("studio-license", |th| offer(true, th)),
    ("ai-names", |_| names(CardKind::TryAiNames, 0)),
    ("ai-trial-over", |_| names(CardKind::TrialEnded, 25)),
    ("storage", |_| full(CloudLimitKind::Storage)),
    ("uploads", |_| full(CloudLimitKind::MonthlyUploads)),
    ("sign-in", |th| signing_in(sign_in::Step::Intro, th)),
    ("sign-in-code", |th| signing_in(waiting(), th)),
    ("sign-in-failed", |th| {
        let why = "This code expired. Try again to get a new one.";
        signing_in(sign_in::Step::Failed(why.into()), th)
    }),
    ("sign-in-connected", |th| {
        let step = sign_in::Step::Connected {
            email: "sam@example.com".into(),
            close_at: 0.0,
        };
        signing_in(step, th)
    }),
    ("update", |th| updating(|_| {}, th)),
    ("update-downloading", |th| {
        updating(|s| s.page = update::Page::Downloading, th)
    }),
    ("update-ready", |th| {
        updating(
            |s| {
                s.transfer.received = 48_200_000;
                s.page = update::Page::Ready;
            },
            th,
        )
    }),
    ("update-recording", |th| {
        updating(|s| s.page = update::Page::Recording { running: true }, th)
    }),
    ("update-work", |th| {
        updating(
            |s| s.page = update::Page::Work(vec!["Image editor (2)".into(), "Settings".into()]),
            th,
        )
    }),
    ("update-installing", |th| {
        updating(
            |s| {
                s.status = "Installing...".into();
                s.now = 0.5;
                s.page = update::Page::Installing;
            },
            th,
        )
    }),
    ("update-done", |th| {
        updating(|s| s.page = update::Page::Done, th)
    }),
    ("update-failed", |th| {
        updating(
            |s| {
                s.failure = "The release did not publish checksums.".into();
                s.page = update::Page::Failed;
            },
            th,
        )
    }),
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

fn picker(dark: bool) -> display_picker::State {
    let screen = |name: &str, width, height, primary| display_picker::Screen {
        name: name.into(),
        width,
        height,
        primary,
    };
    let mut state = display_picker::State::new(
        vec![
            screen("eDP-1", 1920, 1200, true),
            screen("DP-2", 2560, 1440, false),
        ],
        Appearance::fixed(dark),
    );
    state.highlight = 1;
    state
}

/// Draw `app` headless and write it to `<directory>/<name>.png`.
fn write<S: 'static>(app: App<S>, size: (f32, f32), dark: bool, directory: &str, name: &str) {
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
    let size = (WIDTH + 40.0, 580.0);
    for (theme, dark) in [("dark", true), ("light", false)] {
        for &(name, sample) in SAMPLES {
            let app = App::new(AppSpec::without_init("Cards", size, view))
                .with_state(Sheet { sample, dark });
            write(app, size, dark, &directory, &format!("{theme}-{name}"));
        }
        // The picker follows the settings' theme, so it is drawn once per pass.
        let size = (460.0, 250.0);
        let app = App::new(AppSpec::without_init("Picker", size, display_picker::view))
            .with_state(picker(dark));
        write(app, size, dark, &directory, &format!("{theme}-picker"));
    }
}

mod editor_modals {
    use rune::{el, App, AppSpec, Color, Cx, El, Waker};

    use crate::capture::editor::rune_image_editor::icons::Icon;
    use crate::capture::editor::rune_image_editor::modal::{
        self, ConfirmKind, Modal, ModalHost, Modals, OutputAction,
    };
    use crate::capture::editor::rune_image_editor::theme::theme;
    use crate::studio_entitlement::{StudioCapabilities, StudioEntitlementError};

    struct Host {
        modals: Modals<Host>,
        dark: bool,
    }

    impl ModalHost for Host {
        fn modals(&self) -> &Modals<Self> {
            &self.modals
        }
        fn modals_mut(&mut self) -> &mut Modals<Self> {
            &mut self.modals
        }
        fn modal_waker(&self) -> Option<Waker> {
            None
        }
    }

    fn view(s: &Host, _: &mut Cx<Host>) -> El {
        let th = theme(s.dark);
        el().w_full()
            .h_full()
            .fill(Color::srgb(if s.dark { 0x1E1E20 } else { 0xD6D7DB }))
            .children(modal::view(s, &th, s.dark))
    }

    fn sample(name: &str) -> Modal<Host> {
        match name {
            "confirm" => Modal::confirm(
                ConfirmKind::Destructive,
                "Delete video clip?",
                "This removes the clip from the timeline. Your original recording stays intact.",
                "Delete",
                None,
                |_: &mut Host, _, _| {},
            ),
            "scan" => Modal::confirm(
                ConfirmKind::Search,
                "Nothing private found",
                "The scan found no matching content. Use Manual to cover anything it missed.",
                "Scan again",
                Some("Don't show this again"),
                |_: &mut Host, _, _| {},
            ),
            "notice" => Modal::notice(
                Icon::Warning,
                "Export failed",
                "ApexShot could not reserve a file for the export.",
                "Close",
            ),
            "saved" => Modal::output(
                "Image exported",
                "/home/sam/Pictures/apexshot/Screenshot 2026-12-31 at 21.40.png",
                Some(2),
                "Open folder",
                OutputAction::OpenFolder("/tmp".into()),
            ),
            _ => Modal::studio(
                StudioEntitlementError::NotActivated,
                StudioCapabilities::default(),
                None,
                None,
            ),
        }
    }

    #[test]
    #[ignore = "writes PNGs and needs a graphics adapter"]
    fn snapshot_editor_modals() {
        let Ok(directory) = std::env::var("APEXSHOT_CARD_SNAPSHOTS") else {
            return;
        };
        for (theme, dark) in [("dark", true), ("light", false)] {
            for name in ["confirm", "scan", "notice", "saved", "studio"] {
                let mut modals = Modals::default();
                modals.push(sample(name));
                let size = (420.0, 580.0);
                let app = App::new(AppSpec::without_init("Modals", size, view))
                    .with_state(Host { modals, dark });
                super::write(
                    app,
                    size,
                    dark,
                    &directory,
                    &format!("{theme}-modal-{name}"),
                );
            }
        }
    }
}
