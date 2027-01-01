//! The Cloud step: the offer, the device-code sign-in and the linked account.

use rune::{col, row, text, Align, Direction, El, Tx};

use super::pages::{browser_error, skip, Page};
use super::theme::Theme;
use super::widgets::{danger, feature_row, font, heading, primary, secondary, spinner};
use super::{art, CopyButton, Message, State};
use crate::capture::editor::window::icon_names::custom;
use crate::cloud::auth::{DeviceLogin, LoginError};
use crate::cloud::listing::CloudAccount;
use crate::config::{is_cloud_logged_in, AppConfig};
use crate::i18n::{t, tfmt};
use crate::onboarding::cloud::{capitalize, connected_note, error_message};
use crate::onboarding::OnboardingStep;

/// What the Cloud step is showing.
pub(super) enum CloudView {
    Intro,
    Connected(Account),
    Connecting(Connect),
}

/// The linked account, read once when the step opens.
pub(super) struct Account {
    email: String,
    plan: String,
    note: String,
}

/// One device-code sign-in.
#[derive(Default)]
pub(super) struct Connect {
    pub requested: bool,
    pub login: Option<DeviceLogin>,
    pub failure: Option<String>,
    polling: bool,
    next_poll: f64,
    expires_at: f64,
}

impl Connect {
    /// The login while its code can still be used.
    fn live_login(&self) -> Option<&DeviceLogin> {
        self.login.as_ref().filter(|_| self.failure.is_none())
    }
}

impl CloudView {
    pub(super) fn for_config(config: &AppConfig) -> Self {
        if !is_cloud_logged_in(config) {
            return Self::Intro;
        }
        let tier = config.cloud_plan_tier.trim();
        let plan = if tier.is_empty() {
            t("Free")
        } else {
            capitalize(tier)
        };
        let email = if config.cloud_user_email.trim().is_empty() {
            t("Signed in")
        } else {
            config.cloud_user_email.clone()
        };
        Self::Connected(Account {
            email,
            plan,
            note: connected_note(config),
        })
    }
}

fn interval(login: &DeviceLogin) -> f64 {
    login.interval_secs.max(1) as f64
}

impl State {
    /// Show the device-code view and ask the server for a code.
    pub(super) fn start_connect(&mut self) {
        self.session += 1;
        self.browser_error = None;
        self.copied = None;
        self.cloud = CloudView::Connecting(Connect::default());
        self.request_login();
    }

    /// Ask for a code if the device-code view is still waiting to do so. A
    /// window opened by the Cloud link gets here once it can be woken.
    pub(super) fn request_login(&mut self) {
        let CloudView::Connecting(connect) = &mut self.cloud else {
            return;
        };
        if std::mem::replace(&mut connect.requested, true) {
            return;
        }
        let session = self.session;
        let begin = self.services.begin_login;
        self.background(move || {
            Some(Message::LoginStarted {
                session,
                result: begin(),
            })
        });
    }

    fn cancel_connect(&mut self) {
        self.session += 1;
        self.browser_error = None;
        self.copied = None;
        self.cloud = CloudView::Intro;
    }

    pub(super) fn login_started(&mut self, result: Result<DeviceLogin, LoginError>) {
        let login = match result {
            Ok(login) => login,
            Err(error) => return self.fail_login(&error),
        };
        let now = self.clock;
        let CloudView::Connecting(connect) = &mut self.cloud else {
            return;
        };
        connect.next_poll = now + interval(&login);
        connect.expires_at = now + login.expires_in_secs.max(1) as f64;
        let uri = login.browser_uri().to_string();
        connect.login = Some(login);
        self.open_in_browser(uri);
    }

    pub(super) fn polled(&mut self, result: Result<Option<CloudAccount>, LoginError>, tx: &mut Tx) {
        match result {
            Ok(Some(_)) => {
                (self.services.on_connected)();
                // No input caused this change, so ask for its crossfade.
                tx.animated();
                self.go(OnboardingStep::Cloud, tx);
            }
            Ok(None) => {
                if let CloudView::Connecting(connect) = &mut self.cloud {
                    connect.polling = false;
                }
            }
            Err(error) => self.fail_login(&error),
        }
    }

    fn fail_login(&mut self, error: &LoginError) {
        eprintln!("[onboarding] Cloud sign-in failed: {error}");
        // Anything still in flight belongs to the ended session.
        self.session += 1;
        self.browser_error = None;
        if let CloudView::Connecting(connect) = &mut self.cloud {
            connect.failure = Some(error_message(error));
        }
    }

    /// Poll on the server's interval and end on the code's own expiry, asking
    /// to be woken for whichever comes first. True when the view changed.
    pub(super) fn run_login_timers(&mut self, now: f64, tx: &mut Tx) -> bool {
        let session = self.session;
        let CloudView::Connecting(connect) = &mut self.cloud else {
            return false;
        };
        if connect.failure.is_some() {
            return false;
        }
        let Some(login) = &connect.login else {
            return false;
        };
        if now >= connect.expires_at {
            self.fail_login(&LoginError::Expired);
            return true;
        }
        let mut due = None;
        if now >= connect.next_poll {
            connect.next_poll = now + interval(login);
            if !connect.polling {
                connect.polling = true;
                due = Some(login.device_code.clone());
            }
        }
        tx.wake_at(connect.next_poll.min(connect.expires_at));
        if let Some(device_code) = due {
            let poll = self.services.poll_login;
            self.background(move || {
                Some(Message::Polled {
                    session,
                    result: poll(&device_code),
                })
            });
        }
        false
    }
}

pub(super) fn page(s: &State, theme: &Theme, scale: f32) -> Page {
    match &s.cloud {
        CloudView::Intro => intro(s, theme, scale),
        CloudView::Connected(account) => connected(s, account, theme),
        CloudView::Connecting(connect) => connecting(s, connect, theme),
    }
}

fn intro(s: &State, theme: &Theme, scale: f32) -> Page {
    let width = s.content_width();
    let icon = |name| art::icon(name, 18.0, theme.badge_ink, scale);
    let options = col()
        .mt(super::SECTION_GAP)
        .child(feature_row(
            icon(custom::APEXSHOT_CLOUD),
            t("ApexShot Cloud"),
            t("Hosted by us. Connect with a one-time code from your browser."),
            Some(225.0),
            theme,
        ))
        .child(feature_row(
            icon(custom::XBACKBONE),
            t("XBackBone"),
            t("Self-host for full control of storage. Set it up later in Settings → Cloud."),
            Some(225.0),
            theme,
        ));
    let connect = primary("connect-cloud", t("Connect ApexShot Cloud"), true, theme)
        .on_press(|s: &mut State, _: &mut Tx| s.start_connect());
    Page {
        body: vec![
            heading(
                t("Share captures as links"),
                t("Every capture becomes a link in your clipboard. Free: 20 uploads a month."),
                width,
                300.0,
                theme,
            ),
            options,
        ],
        primary: vec![connect],
        secondary: vec![skip(OnboardingStep::Cloud, theme)],
        ..Page::default()
    }
}

fn connected(s: &State, account: &Account, theme: &Theme) -> Page {
    let width = s.content_width();
    let pill = col().mt(super::SECTION_GAP).items_center().child(
        row().px(12.0).py(3.0).radius(999.0).fill(theme.pill).child(
            text(tfmt("{plan} plan", &[("plan", &account.plan)]))
                .font(font(11.0, 600.0, 14.0))
                .color(theme.pill_ink),
        ),
    );
    let email = col().mt(10.0).items_center().child(
        text(account.email.clone())
            .font(font(15.0, 500.0, 20.0))
            .color(theme.text),
    );
    let advance = primary("continue", t("Continue"), true, theme)
        .on_press(|s: &mut State, tx: &mut Tx| s.go(OnboardingStep::ChromeExtension, tx));
    Page {
        body: vec![
            heading(
                t("You're connected"),
                account.note.clone(),
                width,
                300.0,
                theme,
            ),
            pill,
            email,
        ],
        primary: vec![advance],
        ..Page::default()
    }
}

/// The framed row a code or a link sits in, beside its copy button.
fn frame(theme: &Theme) -> El {
    row().items_center().radius(8.0).fill(theme.frame).py(8.0)
}

fn connecting(s: &State, connect: &Connect, theme: &Theme) -> Page {
    let width = s.content_width();
    let login = connect.live_login();
    let failed = connect.failure.is_some();
    let code = connect
        .login
        .as_ref()
        .map_or_else(|| "— — — —".to_string(), |login| login.user_code.clone());

    let copy_code = secondary(
        "copy-code",
        s.copy_label(CopyButton::Code, t("Copy code")),
        login.is_some(),
        theme,
    );
    let copy_code = match login {
        Some(login) => {
            let value = login.user_code.clone();
            copy_code.on_press(move |s: &mut State, tx: &mut Tx| {
                s.copy(CopyButton::Code, value.clone(), tx)
            })
        }
        None => copy_code,
    };
    let code_frame = col().mt(super::SECTION_GAP).items_center().child(
        frame(theme)
            .pl(16.0)
            .pr(8.0)
            .gap(12.0)
            .child(
                text(code)
                    .key("code")
                    // A code is read left to right in every language.
                    .dir(Direction::Ltr)
                    .font(font(24.0, 600.0, 32.0).mono().tracking(2.0))
                    .color(theme.text),
            )
            .child(copy_code),
    );

    let mut body = vec![
        heading(
            t("Connect your account"),
            t("Enter this code in your browser to link this device."),
            width,
            width,
            theme,
        ),
        code_frame,
    ];

    if let Some(login) = login {
        let uri = login.browser_uri().to_string();
        let copy_link = secondary(
            "copy-link",
            s.copy_label(CopyButton::Link, t("Copy link")),
            true,
            theme,
        )
        .on_press(move |s: &mut State, tx: &mut Tx| s.copy(CopyButton::Link, uri.clone(), tx));
        body.push(
            col().mt(14.0).items_center().child(
                frame(theme)
                    .px(12.0)
                    .gap(10.0)
                    .child(
                        text(login.verification_uri.clone())
                            .key("link")
                            .dir(Direction::Ltr)
                            .font(font(13.0, 400.0, 16.0))
                            .color(theme.link_ink)
                            .selectable(true)
                            .wrap()
                            .max_w(230.0),
                    )
                    .child(copy_link),
            ),
        );
        body.extend(browser_error(s, theme));
    }

    let status = match (&connect.failure, &connect.login) {
        (Some(failure), _) => failure.clone(),
        (None, Some(_)) => t("Waiting for you to authorize…"),
        (None, None) => t("Starting…"),
    };
    let mut status_row = row().items_center().justify_center().gap(8.0);
    if !failed {
        status_row = status_row.child(spinner(theme));
    }
    let status = text(status)
        .key("status")
        .font(font(13.0, 400.0, 20.0))
        .color(theme.muted)
        .wrap()
        .max_w(width - 24.0);
    body.push(col().mt(super::SECTION_GAP).child(status_row.child(status)));

    if let Some(login) = login {
        let minutes = login.expires_in_secs.div_ceil(60).max(1);
        body.push(
            col().mt(6.0).items_center().child(
                text(tfmt(
                    "Code expires in {minutes} min",
                    &[("minutes", &minutes.to_string())],
                ))
                .font(font(13.0, 400.0, 20.0))
                .color(theme.muted)
                .align(Align::Center),
            ),
        );
    }

    let cancel = danger("cancel-connect", t("Cancel"), theme)
        .on_press(|s: &mut State, _: &mut Tx| s.cancel_connect());
    body.push(col().mt(12.0).items_center().child(cancel));

    let open = primary("open-browser", t("Open browser"), login.is_some(), theme);
    let open = match login {
        Some(login) => {
            let uri = login.browser_uri().to_string();
            open.on_press(move |s: &mut State, _: &mut Tx| s.open_in_browser(uri.clone()))
        }
        None => open,
    };
    let mut actions = vec![open];
    if failed {
        actions.push(
            primary("retry-connect", t("Try again"), true, theme)
                .on_press(|s: &mut State, _: &mut Tx| s.start_connect()),
        );
    }
    Page {
        body,
        primary: actions,
        secondary: vec![skip(OnboardingStep::Cloud, theme)],
        ..Page::default()
    }
}
