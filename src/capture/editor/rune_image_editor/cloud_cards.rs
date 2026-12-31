//! The ApexShot Cloud cards: connect this device before an upload, and the
//! card that says a free limit is reached or close.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};

use rune::{
    col, el, row, text, Align, Color, Cursor, El, Pixels, SurfaceFit, TextStyle, Tx, Waker,
};

use super::modal::{self, Modal, ModalHost};
use super::theme::Theme;
use super::widgets;
use crate::capture::editor::render::cairo_argb_to_rgba_image;
use crate::cloud::upload::{CloudLimit, CloudLimitKind};
use crate::i18n::{t as tr, tfmt};

const WIDTH: f32 = 480.0;
const RADIUS: f32 = 14.0;
const HERO: f32 = 150.0;
const CTA_WIDTH: f32 = 320.0;
/// How long "Connected as …" stays before the card leaves.
const CONNECTED_HOLD: Duration = Duration::from_millis(1500);

enum LoginMsg {
    Started {
        code: String,
        uri: String,
        expires_in: u64,
    },
    BrowserFailed,
    Connected(String),
    Failed(String),
}

pub(crate) struct SignIn<S> {
    step: Step,
    retry: Option<Box<dyn Fn(&mut S, &mut Tx)>>,
    inbox: Option<mpsc::Receiver<LoginMsg>>,
    cancel: Arc<AtomicBool>,
}

enum Step {
    Intro,
    Device(Device),
    Connected { email: String, since: Instant },
}

#[derive(Default)]
struct Device {
    code: String,
    uri: String,
    deadline: Option<Instant>,
    shown_seconds: u64,
    browser_failed: bool,
    error: Option<String>,
    copied: bool,
}

impl<S> Drop for SignIn<S> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

pub(crate) struct LimitCard {
    pub limit: CloudLimit,
    pub almost: bool,
}

/// The card asking to connect this device, running `retry` once it has.
pub(crate) fn sign_in<S>(retry: impl Fn(&mut S, &mut Tx) + 'static) -> Modal<S> {
    crate::usage_telemetry::record_upload_click_signed_out();
    Modal::SignIn(SignIn {
        step: Step::Intro,
        retry: Some(Box::new(retry)),
        inbox: None,
        cancel: Default::default(),
    })
}

/// A full or nearly full free limit.
pub(crate) fn limit<S>(limit: CloudLimit, almost: bool) -> Modal<S> {
    crate::usage_telemetry::record_upgrade_card_shown();
    Modal::Limit(LimitCard { limit, almost })
}

fn login(wake: Waker, cancel: Arc<AtomicBool>) -> mpsc::Receiver<LoginMsg> {
    use crate::cloud::auth::{begin_device_login, poll_device_login, LoginError};
    use crate::cloud::sign_in::login_error_message;
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let tell = |message| {
            let sent = send.send(message).is_ok();
            wake();
            sent
        };
        let failed = |error: &LoginError| {
            eprintln!("[cloud] sign-in failed: {error}");
            LoginMsg::Failed(login_error_message(error))
        };
        let login = match begin_device_login() {
            Ok(login) => login,
            Err(error) => {
                tell(failed(&error));
                return;
            }
        };
        if cancel.load(Ordering::Acquire) {
            return;
        }
        let uri = login.browser_uri().to_string();
        tell(LoginMsg::Started {
            code: login.user_code.clone(),
            uri: uri.clone(),
            expires_in: login.expires_in_secs,
        });
        if crate::utils::open::open_url(&uri).is_err() {
            tell(LoginMsg::BrowserFailed);
        }
        let deadline = Instant::now() + Duration::from_secs(login.expires_in_secs.max(1));
        loop {
            let next = Instant::now() + Duration::from_secs(login.interval_secs.max(1));
            while Instant::now() < next {
                if cancel.load(Ordering::Acquire) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            if Instant::now() >= deadline {
                tell(failed(&LoginError::Expired));
                return;
            }
            match poll_device_login(&login.device_code) {
                Ok(None) => {}
                Ok(Some(account)) => {
                    #[cfg(target_os = "windows")]
                    if let Err(error) = crate::settings::actions::sync_shell_settings_on_start() {
                        eprintln!("[cloud] could not refresh the shell settings: {error}");
                    }
                    tell(LoginMsg::Connected(account.email.trim().to_string()));
                    return;
                }
                Err(error) => {
                    tell(failed(&error));
                    return;
                }
            }
        }
    });
    receive
}

fn current<S: ModalHost>(s: &mut S) -> Option<&mut SignIn<S>> {
    match s.modals_mut().current_mut() {
        Some(Modal::SignIn(sign_in)) => Some(sign_in),
        _ => None,
    }
}

/// (Re)start the device flow with a fresh code.
fn start<S: ModalHost>(s: &mut S) {
    let Some(wake) = s.modal_waker() else {
        return;
    };
    let Some(card) = current(s) else { return };
    card.cancel.store(true, Ordering::Release);
    card.cancel = Default::default();
    card.inbox = Some(login(wake, card.cancel.clone()));
    card.step = Step::Device(Device::default());
}

/// Advance the sign-in card. Returns whether it needs a repaint.
pub(crate) fn poll<S: ModalHost>(s: &mut S, tx: &mut Tx) -> bool {
    let Some(card) = current(s) else { return false };
    let mut changed = false;
    let messages: Vec<_> = card.inbox.iter().flat_map(|rx| rx.try_iter()).collect();
    let mut connected = None;
    for message in messages {
        changed = true;
        let Step::Device(device) = &mut card.step else {
            continue;
        };
        match message {
            LoginMsg::Started {
                code,
                uri,
                expires_in,
            } => {
                device.code = code;
                device.uri = uri;
                device.shown_seconds = expires_in;
                device.deadline = Some(Instant::now() + Duration::from_secs(expires_in));
            }
            LoginMsg::BrowserFailed => device.browser_failed = true,
            LoginMsg::Failed(error) => {
                device.error = Some(error);
                device.deadline = None;
            }
            LoginMsg::Connected(email) => connected = Some(email),
        }
    }
    if let Some(email) = connected {
        card.step = Step::Connected {
            email,
            since: Instant::now(),
        };
        // Retry right away so closing the card early never drops the click;
        // anything it raises waits behind this card.
        if let Some(retry) = card.retry.take() {
            retry(s, tx);
        }
        tx.wake_after(CONNECTED_HOLD);
        return true;
    }
    match &mut card.step {
        Step::Device(device) => {
            if let Some(deadline) = device.deadline {
                let left = deadline
                    .saturating_duration_since(Instant::now())
                    .as_secs_f64()
                    .ceil() as u64;
                changed |= left != device.shown_seconds;
                device.shown_seconds = left;
                if left > 0 {
                    tx.wake_after(Duration::from_millis(250));
                }
            }
        }
        Step::Connected { since, .. } => {
            let held = since.elapsed();
            if held >= CONNECTED_HOLD {
                s.modals_mut().close();
                return true;
            }
            tx.wake_after(CONNECTED_HOLD - held);
        }
        Step::Intro => {}
    }
    changed
}

fn dither(dark: bool) -> Option<Pixels> {
    thread_local! {
        static FIELDS: std::cell::RefCell<[Option<Pixels>; 2]> = const {
            std::cell::RefCell::new([None, None])
        };
    }
    FIELDS.with(|fields| {
        let slot = &mut fields.borrow_mut()[usize::from(dark)];
        if slot.is_none() {
            // Twice the card's size, so the dots stay crisp on dense screens.
            let (width, height) = (WIDTH as u32 * 2, HERO as u32 * 2);
            let mut surface =
                cairo::ImageSurface::create(cairo::Format::ARgb32, width as i32, height as i32)
                    .ok()?;
            {
                let context = cairo::Context::new(&surface).ok()?;
                context.scale(2.0, 2.0);
                crate::dither_field::draw_dither(
                    &context,
                    f64::from(WIDTH),
                    f64::from(HERO),
                    0.0,
                    dark,
                );
            }
            let stride = surface.stride() as usize;
            let data = surface.data().ok()?;
            let image = cairo_argb_to_rgba_image(width, height, stride, data.as_ref());
            *slot = Some(Pixels::from_rgba(width, height, image.into_raw()));
        }
        slot.clone()
    })
}

fn ink(dark: bool, on_dark: f32, on_light: f32) -> Color {
    if dark {
        Color::WHITE.alpha(on_dark)
    } else {
        Color::srgb(0x1D2129).alpha(on_light)
    }
}

fn centered(words: &str, size: f32, weight: f32, color: Color) -> El {
    text(words.to_string())
        .w_full()
        .align(Align::Center)
        .wrap()
        .font(TextStyle::new(size, weight).lh(size * 1.35))
        .color(color)
}

/// The card shell: the dot field behind the headline, then the body.
fn card<S: ModalHost>(
    key: &'static str,
    headline: &str,
    lede: &str,
    note: Option<&str>,
    body: El,
    t: &Theme,
    dark: bool,
) -> El {
    let mut hero = col().w_full().min_h(HERO).justify_end();
    if let Some(field) = dither(dark) {
        hero = hero.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h(HERO)
                .pixels_fit(&field, SurfaceFit::Stretch)
                .inert(),
        );
    }
    // The words sit under the close button; a long headline makes the hero
    // taller rather than running up into it.
    let mut words = col()
        .w_full()
        .items_center()
        .px(28.0)
        .pt(44.0)
        .pb(6.0)
        .gap(8.0);
    // A soft glow in the card's colour quiets the dots behind the words.
    let paper = if dark {
        Color::srgb(0x141414)
    } else {
        Color::srgb(0xF6F7FB)
    };
    let glow = |words: El, radii: &[f32]| {
        radii.iter().fold(words, |words, &blur| {
            words.text_shadow(0.0, 0.0, blur, paper)
        })
    };
    words = words
        .child(glow(
            centered(headline, 30.0, 400.0, modal::studio_text(dark)).max_w(380.0),
            &[22.0, 10.0, 4.0],
        ))
        .child(glow(
            centered(lede, 13.0, 400.0, modal::studio_secondary(dark)),
            &[12.0, 4.0],
        ));
    if let Some(note) = note {
        words = words.child(centered(note, 12.0, 400.0, modal::studio_muted(dark)));
    }
    hero = hero
        .child(words)
        .child(modal::modal_close_button::<S>(t, dark).pin(None, Some(12.0), Some(12.0), None));
    col()
        .key(key)
        .role("dialog")
        .label(headline.to_string())
        .w(WIDTH)
        .radius(RADIUS)
        .clip_rounded(RADIUS)
        .fill(paper)
        .border(1.0, modal::studio_border(dark))
        .shadow(
            16.0,
            44.0,
            Color::BLACK.alpha(if dark { 0.38 } else { 0.18 }),
        )
        .modal(false, |s: &mut S| s.modals_mut().close())
        .child(hero)
        .child(body.w_full().padding(18.0))
}

fn cta(key: &'static str, label: &str, dark: bool) -> El {
    modal::studio_primary_button(key, label, false, dark)
        .h(40.0)
        .radius(8.0)
}

fn code_cells(code: &str, dark: bool) -> El {
    let code = if code.is_empty() { "    -    " } else { code };
    let mut cells = row().w_full().justify_center().gap(6.0);
    for ch in code.chars() {
        if ch == '-' {
            cells = cells.child(el().h(46.0).px(2.0).center().child(widgets::label(
                "-",
                24.0,
                600.0,
                ink(dark, 0.35, 0.30),
            )));
            continue;
        }
        let mut cell = el()
            .w(40.0)
            .h(46.0)
            .radius(8.0)
            .center()
            .fill(if dark {
                Color::WHITE.alpha(0.06)
            } else {
                Color::srgb(0x111827).alpha(0.05)
            })
            .border(1.0, modal::studio_border(dark));
        if ch != ' ' {
            cell = cell.child(widgets::label(
                &ch.to_string(),
                24.0,
                600.0,
                modal::studio_text(dark),
            ));
        }
        cells = cells.child(cell);
    }
    cells
}

pub(crate) fn sign_in_card<S: ModalHost>(card_state: &SignIn<S>, t: &Theme, dark: bool) -> El {
    let (headline, lede, body) = match &card_state.step {
        Step::Intro => (
            tr("Sign in to get a share link"),
            tr("Your capture is saved. Connect a free ApexShot account and every upload becomes a link in your clipboard."),
            col()
                .items_center()
                .gap(8.0)
                .child(
                    cta("signin-connect", &tr("Connect account"), dark)
                        .w(CTA_WIDTH)
                        .autofocus()
                        .on_press(|s: &mut S, _: &mut Tx| start(s)),
                )
                .child(
                    modal::ghost_button("signin-not-now", &tr("Not now"), t, dark)
                        .on_press(|s: &mut S, _: &mut Tx| s.modals_mut().close()),
                ),
        ),
        Step::Device(device) => (
            tr("Authorize this device"),
            tr("Enter this code in your browser to link this device."),
            device_body::<S>(device, t, dark),
        ),
        Step::Connected { email, .. } => (
            if email.is_empty() {
                tr("Connected")
            } else {
                tfmt("Connected as {email}", &[("email", email)])
            },
            tr("Uploading your capture…"),
            col(),
        ),
    };
    card::<S>("signin-modal", &headline, &lede, None, body, t, dark)
}

fn device_body<S: ModalHost>(device: &Device, t: &Theme, dark: bool) -> El {
    let ready = !device.code.is_empty() && device.error.is_none();
    let failed = device.error.is_some();
    let open = if failed {
        tr("Try again")
    } else {
        tr("Open browser")
    };
    let actions = row()
        .gap(8.0)
        .items_center()
        .child(
            cta("signin-open", &open, dark)
                .disabled(!ready && !failed)
                .opacity(if ready || failed { 1.0 } else { 0.45 })
                .on_press(|s: &mut S, _: &mut Tx| {
                    let Some(card) = current(s) else { return };
                    let Step::Device(device) = &mut card.step else {
                        return;
                    };
                    if device.error.is_some() {
                        start(s);
                    } else {
                        device.browser_failed = crate::utils::open::open_url(&device.uri).is_err();
                    }
                }),
        )
        .child(
            modal::ghost_button(
                "signin-copy",
                &if device.copied {
                    tr("Copied")
                } else {
                    tr("Copy code")
                },
                t,
                dark,
            )
            .disabled(!ready)
            .opacity(if ready { 1.0 } else { 0.45 })
            .on_press(|s: &mut S, _: &mut Tx| {
                if let Some(Step::Device(device)) = current(s).map(|c| &mut c.step) {
                    device.copied =
                        crate::utils::clipboard::copy_text_to_clipboard(&device.code).is_ok();
                }
            }),
        );
    let status = match &device.error {
        Some(error) => centered(
            error,
            13.0,
            400.0,
            Color::srgb(if dark { 0xFF8B7A } else { 0xB42318 }),
        ),
        None if device.code.is_empty() => {
            centered(&tr("Starting…"), 13.0, 400.0, ink(dark, 0.62, 0.62))
        }
        None => centered(
            &format!(
                "{}  ·  {}",
                tr("Waiting for you to authorize…"),
                tfmt(
                    "Expires in {time}",
                    &[(
                        "time",
                        &crate::cloud::sign_in::format_countdown(device.shown_seconds)
                    )]
                )
            ),
            13.0,
            400.0,
            if device.shown_seconds <= 60 {
                Color::srgb(if dark { 0xFFB020 } else { 0xB25C00 })
            } else {
                ink(dark, 0.62, 0.62)
            },
        ),
    };
    let mut body = col()
        .items_center()
        .gap(14.0)
        .child(
            code_cells(&device.code, dark)
                .key("signin-code")
                .cursor(Cursor::Pointer),
        )
        .child(actions);
    if device.browser_failed && !failed {
        body = body.child(centered(
            &tr("Couldn't open your browser. Copy the link and open it yourself."),
            12.0,
            400.0,
            ink(dark, 0.55, 0.55),
        ));
    }
    body.child(status)
}

pub(crate) fn limit_card<S: ModalHost>(card_state: &LimitCard, t: &Theme, dark: bool) -> El {
    let (headline, lede, note) =
        crate::cloud::upgrade::copy_for(&card_state.limit, card_state.almost);
    let mut links = row().gap(6.0).items_center().justify_center();
    if card_state.limit.kind == CloudLimitKind::Storage {
        links = links.child(
            modal::ghost_button("limit-manage", &tr("Manage uploads"), t, dark).on_press(
                |s: &mut S, _: &mut Tx| {
                    open_link(
                        crate::cloud::upgrade::DASHBOARD_URL,
                        "Could not open the dashboard",
                    );
                    s.modals_mut().close();
                },
            ),
        );
    }
    links = links.child(
        modal::ghost_button("limit-keep", &tr("Keep working"), t, dark)
            .on_press(|s: &mut S, _: &mut Tx| s.modals_mut().close()),
    );
    let body = col()
        .items_center()
        .gap(8.0)
        .child(
            cta("limit-go-pro", &tr("Go Pro"), dark)
                .w(CTA_WIDTH)
                .autofocus()
                .on_press(|s: &mut S, _: &mut Tx| {
                    crate::usage_telemetry::record_upgrade_clicked();
                    open_link(crate::cloud::upgrade::BILLING_URL, "Could not open billing");
                    s.modals_mut().close();
                }),
        )
        .child(links);
    card::<S>(
        "limit-modal",
        &headline,
        &lede,
        note.as_deref(),
        body,
        t,
        dark,
    )
}

fn open_link(url: &str, failure: &str) {
    if let Err(error) = crate::utils::open::open_url(url) {
        crate::utils::notify::desktop_notification(&tr(failure), &error);
    }
}
