//! Cloud: the ApexShot Cloud account and its sign-in, above the upload and
//! XBackBone settings. The wording is the GTK page's and its sign-in card's.

use rune::{col, el, row, Align, Color, Cursor, Direction, El, Tx};

use super::controls::{button, field_fill, icon_button, styled, RADIUS};
use super::view::{avatar, badge, divider, link_row, INSET};
use super::{Page, State};
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::cloud::auth::{DeviceLogin, LoginError};
use crate::cloud::listing::CloudAccount;
use crate::config::{is_cloud_logged_in, AppConfig};
use crate::i18n::{t, tfmt};
use crate::rune_ui::{glyph, Glyph};
use crate::settings::account::chip_model;

/// The account and server work the page asks for.
#[derive(Clone, Copy)]
pub(super) struct Services {
    pub begin_login: fn() -> Result<DeviceLogin, LoginError>,
    pub poll_login: fn(&str) -> Result<Option<CloudAccount>, LoginError>,
    pub logout: fn() -> Result<(), String>,
    pub test_xbackbone: fn(&AppConfig) -> Result<(), String>,
    /// Open the sign-in page; false when no browser could be started.
    pub open_login: fn(&str) -> bool,
    /// Open History on its Cloud page.
    pub open_uploads: fn() -> std::io::Result<()>,
}

impl Services {
    pub(super) fn system() -> Self {
        Self {
            begin_login: crate::cloud::auth::begin_device_login,
            poll_login: crate::cloud::auth::poll_device_login,
            logout: || crate::cloud::auth::logout().map_err(|error| error.to_string()),
            test_xbackbone: crate::cloud::xbackbone::test_connection,
            open_login: |url| crate::utils::open::open_url(url).is_ok(),
            open_uploads: || {
                let exe = std::env::current_exe()?;
                std::process::Command::new(exe)
                    .args(["history", "--cloud"])
                    .spawn()
                    .map(|_| ())
            },
        }
    }
}

/// One device-code sign-in.
pub(super) struct SignIn {
    /// Answers for an earlier card are ignored.
    session: u64,
    login: Option<DeviceLogin>,
    failure: Option<String>,
    browser_failed: bool,
    polling: bool,
    next_poll: f64,
    expires_at: f64,
    /// Whole seconds left on the code, as shown.
    seconds_left: u64,
}

/// The page's own state, kept while the window is open.
#[derive(Default)]
pub(super) struct Cloud {
    pub signin: Option<SignIn>,
    session: u64,
    logging_out: bool,
    testing: bool,
    pub test_result: Option<Result<(), String>>,
    pub show_token: bool,
}

pub(super) enum Message {
    Started(u64, Result<DeviceLogin, LoginError>),
    Polled(u64, Result<Option<CloudAccount>, LoginError>),
    Browser(u64, bool),
    LoggedOut(Result<(), String>),
    Tested(Result<(), String>),
}

fn error_message(error: &LoginError) -> String {
    match error {
        LoginError::Expired => t("This code expired. Try again to get a new one."),
        LoginError::Denied => t("Authorization was denied in the browser."),
        LoginError::NotConfigured | LoginError::HttpRequest(_) | LoginError::Server(_) => {
            t("Couldn't reach ApexShot Cloud. Check your connection and try again.")
        }
        LoginError::Local(_) => t("Signed in, but this device could not save the account."),
    }
}

impl State {
    /// Run `job` off the window thread; it answers through the channel.
    fn cloud_job(&self, job: impl FnOnce() -> Message + Send + 'static) {
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        (self.services.spawn)(Box::new(move || {
            if sender.send(super::Message::Cloud(job())).is_ok() {
                if let Some(wake) = waker {
                    wake();
                }
            }
        }));
    }

    /// Show the sign-in card and ask for a code.
    pub(super) fn start_sign_in(&mut self) {
        self.cloud.session += 1;
        let session = self.cloud.session;
        self.copied = None;
        self.cloud.signin = Some(SignIn {
            session,
            login: None,
            failure: None,
            browser_failed: false,
            polling: false,
            next_poll: 0.0,
            expires_at: 0.0,
            seconds_left: 0,
        });
        let begin = self.services.cloud.begin_login;
        self.cloud_job(move || Message::Started(session, begin()));
    }

    /// The website's Cloud connect link: the Cloud page, signing in if needed.
    pub(super) fn connect_from_link(&mut self) {
        self.go(Page::Cloud);
        if !is_cloud_logged_in(&self.config) && self.cloud.signin.is_none() {
            self.start_sign_in();
        }
    }

    pub(super) fn close_sign_in(&mut self) {
        self.cloud.signin = None;
    }

    fn open_login_page(&mut self) {
        let Some(signin) = &mut self.cloud.signin else {
            return;
        };
        let Some(login) = &signin.login else {
            return;
        };
        let (session, url) = (signin.session, login.browser_uri().to_string());
        signin.browser_failed = false;
        let open = self.services.cloud.open_login;
        self.cloud_job(move || Message::Browser(session, open(&url)));
    }

    fn log_out(&mut self) {
        if std::mem::replace(&mut self.cloud.logging_out, true) {
            return;
        }
        let logout = self.services.cloud.logout;
        self.cloud_job(move || Message::LoggedOut(logout()));
    }

    /// Test what is in the XBackBone fields, saved or not.
    pub(super) fn test_xbackbone(&mut self) {
        if std::mem::replace(&mut self.cloud.testing, true) {
            return;
        }
        self.cloud.test_result = None;
        let config = self.config.clone();
        let test = self.services.cloud.test_xbackbone;
        self.cloud_job(move || Message::Tested(test(&config)));
    }

    /// Show the account as the file now has it.
    fn account_changed(&mut self) {
        self.save();
        self.reload();
    }

    pub(super) fn cloud_answered(&mut self, message: Message, tx: &mut Tx) {
        let now = tx.clock();
        let waiting = |signin: &Option<SignIn>, session: u64| {
            signin
                .as_ref()
                .is_some_and(|signin| signin.session == session)
        };
        match message {
            Message::Started(session, result) => {
                if !waiting(&self.cloud.signin, session) {
                    return;
                }
                let Some(signin) = &mut self.cloud.signin else {
                    return;
                };
                match result {
                    Ok(login) => {
                        signin.next_poll = now + login.interval_secs.max(1) as f64;
                        signin.expires_at = now + login.expires_in_secs.max(1) as f64;
                        signin.seconds_left = login.expires_in_secs.max(1);
                        signin.login = Some(login);
                        self.open_login_page();
                    }
                    Err(error) => {
                        eprintln!("[settings] Cloud sign-in failed: {error}");
                        signin.failure = Some(error_message(&error));
                    }
                }
            }
            Message::Polled(session, result) => {
                if !waiting(&self.cloud.signin, session) {
                    return;
                }
                match result {
                    Ok(Some(account)) => {
                        self.cloud.signin = None;
                        self.account_changed();
                        let email = account.email.trim().to_string();
                        self.show_toast(
                            t("Connected"),
                            (!email.is_empty()).then_some(email),
                            false,
                            super::NOTICE_SECONDS,
                        );
                    }
                    Ok(None) => {
                        if let Some(signin) = &mut self.cloud.signin {
                            signin.polling = false;
                        }
                    }
                    Err(error) => {
                        eprintln!("[settings] Cloud sign-in failed: {error}");
                        if let Some(signin) = &mut self.cloud.signin {
                            signin.failure = Some(error_message(&error));
                        }
                    }
                }
            }
            Message::Browser(session, opened) => {
                if let Some(signin) = &mut self.cloud.signin {
                    if signin.session == session {
                        signin.browser_failed = !opened;
                    }
                }
            }
            Message::LoggedOut(result) => {
                self.cloud.logging_out = false;
                match result {
                    Ok(()) => self.account_changed(),
                    Err(error) => self.show_toast(error, None, true, super::FAILURE_SECONDS),
                }
            }
            Message::Tested(result) => {
                self.cloud.testing = false;
                self.cloud.test_result = Some(result);
            }
        }
    }

    /// Poll on the server's interval, count the code down and end it on time.
    /// True when the card changed.
    pub(super) fn run_sign_in_timers(&mut self, now: f64, tx: &mut Tx) -> bool {
        let Some(signin) = &mut self.cloud.signin else {
            return false;
        };
        let Some(login) = &signin.login else {
            return false;
        };
        if signin.failure.is_some() {
            return false;
        }
        if now >= signin.expires_at {
            signin.failure = Some(error_message(&LoginError::Expired));
            return true;
        }
        let left = (signin.expires_at - now).ceil() as u64;
        let changed = std::mem::replace(&mut signin.seconds_left, left) != left;
        let mut due = None;
        if now >= signin.next_poll {
            signin.next_poll = now + login.interval_secs.max(1) as f64;
            if !signin.polling {
                signin.polling = true;
                due = Some((signin.session, login.device_code.clone()));
            }
        }
        // The next whole second of the countdown, or the next poll.
        let next_second = signin.expires_at - (left as f64 - 1.0);
        tx.wake_at(signin.next_poll.min(next_second));
        if let Some((session, device_code)) = due {
            let poll = self.services.cloud.poll_login;
            self.cloud_job(move || Message::Polled(session, poll(&device_code)));
        }
        changed
    }
}

/// The page above the upload settings.
pub(super) fn account(s: &State, th: &Theme) -> El {
    let chip = chip_model(&s.config);
    let email = s.config.cloud_user_email.trim();
    let (mark, state, detail) = if chip.signed_in {
        let detail = if email.is_empty() {
            t("Signed in")
        } else {
            email.to_string()
        };
        (avatar(chip.initials, 44.0, th), t("Connected"), detail)
    } else {
        let mark = el()
            .size(44.0, 44.0)
            .radius(22.0)
            .fill(th.selected)
            .center()
            .child(glyph(Glyph::Cloud, 20.0, th.text_secondary));
        (
            mark,
            t("Not connected"),
            t("Click Connect to link this device with a one-time code."),
        )
    };
    let mut name = row()
        .gap(8.0)
        .items_center()
        .child(styled(state, 15.0, 600.0, th.text).key("cloud-state"));
    if let Some(plan) = chip.badge {
        name = name.child(badge(plan, th));
    }
    let action = if chip.signed_in {
        let busy = s.cloud.logging_out;
        let mut logout = button("cloud-logout", &t("Logout"), false, !busy, th);
        if !busy {
            logout = logout.on_press(|s: &mut State, _: &mut Tx| s.log_out());
        }
        logout
    } else {
        button("cloud-connect", &t("Connect account"), false, true, th)
            .on_press(|s: &mut State, _: &mut Tx| s.start_sign_in())
    };
    let identity = row()
        .w_full()
        .px(INSET)
        .gap(14.0)
        .items_center()
        .child(mark)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(name)
                .child(styled(detail, 12.0, 400.0, th.text_muted).wrap()),
        )
        .child(action);
    let mut block = col().w_full().gap(2.0).child(identity);
    if chip.signed_in {
        block = block.child(el().h(12.0)).child(
            link_row(
                "view-uploads",
                Glyph::Cloud,
                t("View uploads"),
                Some(t("Everything you have uploaded to ApexShot Cloud")),
                th,
            )
            .on_press(|s: &mut State, _: &mut Tx| {
                if let Err(error) = (s.services.cloud.open_uploads)() {
                    eprintln!("[settings] Failed to open History: {error}");
                    s.show_toast(error.to_string(), None, true, super::FAILURE_SECONDS);
                }
            }),
        );
    }
    block.child(divider(th))
}

/// The XBackBone test's button, and what the last run said.
pub(super) fn test_control(s: &State, th: &Theme) -> (El, Option<(String, Color)>) {
    let testing = s.cloud.testing;
    let label = if testing {
        t("Testing…")
    } else {
        t("Test connection")
    };
    let mut test = button("xbackbone-test", &label, false, !testing, th);
    if !testing {
        test = test.on_press(|s: &mut State, _: &mut Tx| s.test_xbackbone());
    }
    let said = s.cloud.test_result.as_ref().map(|result| match result {
        Ok(()) => (t("Connected — token is valid."), th.accent),
        Err(error) => (error.clone(), th.danger),
    });
    (test, said)
}

/// One cell per character of the code, its dashes kept as dashes.
fn code_cells(code: &str, th: &Theme) -> El {
    let mut cells = row()
        .key("signin-code")
        .gap(5.0)
        .items_center()
        .dir(Direction::Ltr);
    for character in code.chars() {
        cells = cells.child(match character {
            '-' => el()
                .w(12.0)
                .center()
                .child(styled("–", 18.0, 600.0, th.text_muted)),
            ' ' => el().size(32.0, 42.0).radius(RADIUS).fill(field_fill(th)),
            other => el()
                .size(32.0, 42.0)
                .radius(RADIUS)
                .fill(field_fill(th))
                .center()
                .child(styled(other.to_string(), 20.0, 600.0, th.text)),
        });
    }
    cells
}

/// The sign-in card over the window.
pub(super) fn sign_in_card(s: &State, th: &Theme) -> Option<El> {
    let signin = s.cloud.signin.as_ref()?;
    let login = signin.login.as_ref().filter(|_| signin.failure.is_none());
    let code = login.map_or("    -    ", |login| login.user_code.as_str());

    let copy_label = |key: &'static str, idle: &str| {
        if s.copied.is_some_and(|(which, _)| which == key) {
            t("Copied")
        } else {
            t(idle)
        }
    };
    let ready = login.is_some();
    let mut copy = button(
        "signin-copy",
        &copy_label("signin-copy", "Copy code"),
        false,
        ready,
        th,
    );
    if ready {
        copy = copy.on_press(|s: &mut State, tx: &mut Tx| {
            let value = s
                .cloud
                .signin
                .as_ref()
                .and_then(|signin| signin.login.as_ref())
                .map(|login| login.user_code.clone());
            s.copy_value("signin-copy", value, tx);
        });
    }
    let actions = if signin.failure.is_some() {
        row().gap(8.0).child(
            button("signin-retry", &t("Try again"), true, true, th)
                .on_press(|s: &mut State, _: &mut Tx| s.start_sign_in()),
        )
    } else {
        let mut open = button("signin-open", &t("Open browser"), true, ready, th);
        if ready {
            open = open.on_press(|s: &mut State, _: &mut Tx| s.open_login_page());
        }
        row().gap(8.0).child(open).child(copy)
    };
    let (status, color) = match (&signin.failure, login) {
        (Some(failure), _) => (failure.clone(), th.danger),
        (None, Some(_)) => {
            let time = format!(
                "{}:{:02}",
                signin.seconds_left / 60,
                signin.seconds_left % 60
            );
            let waiting = t("Waiting for you to authorize…");
            let expires = tfmt("Expires in {time}", &[("time", &time)]);
            (format!("{waiting} · {expires}"), th.text_muted)
        }
        (None, None) => (t("Starting…"), th.text_muted),
    };

    let mut panel = col()
        .key("signin-card")
        .role("dialog")
        .label(t("Authorize this device"))
        .w(440.0)
        .padding(22.0)
        .gap(14.0)
        .items_center()
        .radius(14.0)
        .fill(th.panel)
        .border(1.0, th.border_strong)
        .shadow(16.0, 48.0, th.shadow)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(4.0)
                        .child(styled(t("Authorize this device"), 16.0, 700.0, th.text))
                        .child(
                            styled(
                                t("Enter this code in your browser to link this device."),
                                12.5,
                                400.0,
                                th.text_secondary,
                            )
                            .wrap(),
                        ),
                )
                .child(
                    icon_button("signin-close", &t("Close"), Glyph::X, true, th)
                        .on_press(|s: &mut State, _: &mut Tx| s.close_sign_in()),
                ),
        )
        .child(code_cells(code, th))
        .child(actions);
    if signin.browser_failed {
        panel = panel.child(
            styled(
                t("Couldn't open your browser. Copy the link and open it yourself."),
                12.0,
                400.0,
                th.danger,
            )
            .align(Align::Center)
            .wrap(),
        );
        if let Some(login) = login {
            panel = panel.child(
                el().key("signin-link")
                    .cursor(Cursor::Text)
                    .selectable(true)
                    .child(styled(login.browser_uri(), 12.0, 500.0, th.text_secondary)),
            );
        }
    }
    let panel = panel
        .child(
            styled(status, 12.0, 400.0, color)
                .key("signin-status")
                .align(Align::Center)
                .wrap(),
        )
        .modal(true, |s: &mut State| s.close_sign_in());
    Some(
        col()
            .key("signin-scrim")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(Color::BLACK.alpha(0.55))
            .items_center()
            .justify_center()
            .child(panel),
    )
}
