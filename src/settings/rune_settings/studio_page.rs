//! Studio: the license, AI names on this PC, and what Studio includes. The
//! wording and the rules are the GTK page's.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rune::{col, el, row, text_input, Direction, El, TextEdit, TextStyle, Tx};

use super::controls::{button, field_fill, styled, toggle, RADIUS};
use super::icons::app_icon;
use super::usage_page::meter;
use super::view::{divider, section_title, INSET};
use super::State;
use crate::ai_names::{InstallProgress, ModelTier, TRIAL_NAMES};
use crate::capture::editor::rune_image_editor::theme::Theme;
use crate::i18n::t;
use crate::settings::studio::{
    ai_names_locked_hint, ai_names_trial_hint, mb_text, sample_pairs, short_message, size_text,
    status_pill, studio_page_action_label, t_args,
};
use crate::studio_entitlement::StudioStatus;

/// The only model offered.
const TIER: ModelTier = ModelTier::Standard;
const COPIED_SECONDS: f64 = 2.0;

/// The license and model work the page asks for.
#[derive(Clone, Copy)]
pub(super) struct Services {
    pub facts: fn() -> Facts,
    pub activate: fn(&str) -> Result<(), String>,
    pub license_key: fn() -> Option<String>,
    pub install: fn(&dyn Fn(InstallProgress), &AtomicBool) -> Result<(), String>,
    pub benchmark: fn() -> Option<Duration>,
    pub remove: fn() -> Result<(), String>,
    pub copy: fn(&str) -> bool,
}

impl Services {
    pub(super) fn system() -> Self {
        Self {
            facts: Facts::read,
            activate: |token| {
                crate::studio_entitlement::activate_token(token)
                    .map_err(|error| error.localized_message())
            },
            license_key: crate::studio_entitlement::stored_token,
            install: |progress, cancel| crate::ai_names::install(TIER, progress, cancel),
            benchmark: || crate::ai_names::benchmark(TIER),
            remove: || crate::ai_names::remove(TIER),
            copy: |text| crate::utils::clipboard::copy_text_to_clipboard(text).is_ok(),
        }
    }
}

/// What the license and this PC say, read when the page opens.
#[derive(Clone)]
pub(super) struct Facts {
    pub status: StudioStatus,
    pub device_id: Option<String>,
    pub has_key: bool,
    pub trial_left: u32,
    /// The processor and memory can run the model.
    pub supported: bool,
    pub installed: bool,
    pub model: &'static str,
    pub model_bytes: u64,
    /// The free name beside the AI name, the user's own when `own` is set.
    pub examples: Vec<(String, String)>,
    pub own: bool,
}

impl Facts {
    fn read() -> Self {
        let spec = crate::ai_names::model_spec(TIER);
        let mine = crate::ai_names::card::example_pairs(3);
        let own = !mine.is_empty();
        Self {
            status: crate::studio_entitlement::current_status(),
            device_id: crate::studio_entitlement::device_id(),
            has_key: crate::studio_entitlement::stored_token().is_some(),
            trial_left: crate::ai_names::trial_remaining(),
            supported: crate::ai_names::recommend().tier.is_some(),
            installed: crate::ai_names::is_installed(TIER),
            model: spec.detail,
            model_bytes: spec.bytes,
            examples: if own { mine } else { sample_pairs() },
            own,
        }
    }

    fn active(&self) -> bool {
        matches!(self.status, StudioStatus::Active { .. })
    }

    /// The free names are used up and nothing else unlocks them.
    fn locked(&self) -> bool {
        !self.active() && self.trial_left == 0
    }
}

struct Download {
    cancel: Arc<AtomicBool>,
    fraction: f64,
    detail: String,
}

/// The page's own state, kept while the window is open.
#[derive(Default)]
pub(super) struct Studio {
    pub facts: Option<Facts>,
    /// The license form is open under "Replace license".
    replacing: bool,
    token: TextEdit,
    /// What the last activation said, and whether it failed.
    feedback: Option<(String, bool)>,
    /// The copy button that says it worked, until the time.
    copied: Option<(&'static str, f64)>,
    download: Option<Download>,
    download_error: Option<String>,
    testing: bool,
    test_result: Option<String>,
}

#[cfg(test)]
impl Studio {
    pub(super) fn token_for_test(&mut self, token: &str) {
        self.token.replace_text(token.to_string());
    }
}

pub(super) enum Message {
    Progress(InstallProgress),
    Installed(Result<(), String>),
    Tested(Option<Duration>),
    Removed(Result<(), String>),
}

impl State {
    pub(super) fn read_studio(&mut self) {
        self.studio.facts = Some((self.services.studio.facts)());
        self.studio.replacing = false;
        self.studio.feedback = None;
    }

    /// Run `job` off the window thread; it answers through the channel.
    fn studio_job(&self, job: impl FnOnce(&dyn Fn(Message)) + Send + 'static) {
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        (self.services.spawn)(Box::new(move || {
            job(&|message| {
                if sender.send(super::Message::Studio(message)).is_ok() {
                    if let Some(wake) = &waker {
                        wake();
                    }
                }
            });
        }));
    }

    pub(super) fn studio_answered(&mut self, message: Message, tx: &mut Tx) {
        match message {
            Message::Progress(progress) => {
                let Some(download) = &mut self.studio.download else {
                    return;
                };
                match progress {
                    InstallProgress::Downloading { done, total } => {
                        download.fraction = if total == 0 {
                            0.0
                        } else {
                            done as f64 / total as f64
                        };
                        download.detail = format!("{} / {}", mb_text(done), mb_text(total));
                    }
                    InstallProgress::Verifying => download.detail = t("Checking the download…"),
                    InstallProgress::Extracting => download.detail = t("Unpacking…"),
                    InstallProgress::Done => download.fraction = 1.0,
                }
            }
            Message::Installed(Ok(())) => {
                self.studio.download = None;
                self.edit(("ai-names", ""), tx, |config| {
                    config.organizer_ai_enabled = true
                });
                self.read_studio();
                self.test_speed();
            }
            Message::Installed(Err(error)) => {
                self.studio.download = None;
                self.studio.download_error = Some(if error == "cancelled" {
                    t("Download cancelled")
                } else {
                    error
                });
            }
            Message::Tested(sample) => {
                self.studio.testing = false;
                self.studio.test_result = Some(match sample {
                    Some(elapsed) => {
                        let seconds = elapsed.as_secs_f64();
                        let shown = format!("{seconds:.1}");
                        let mut message = t_args("Named a sample in {} s", &[shown.as_str()]);
                        if seconds > 2.5 {
                            message.push(' ');
                            message.push_str(&t(
                                "That is slower than ApexShot waits for, so most names will stay rule-based.",
                            ));
                        }
                        message
                    }
                    None => {
                        t("The model did not answer. Try again, or remove and download it again.")
                    }
                });
            }
            Message::Removed(result) => {
                if let Err(error) = result {
                    eprintln!("[studio] Could not remove the AI model: {error}");
                }
                self.studio.test_result = None;
                self.edit(("ai-names", ""), tx, |config| {
                    config.organizer_ai_enabled = false
                });
                self.read_studio();
            }
        }
    }

    fn activate_license(&mut self) {
        let result = (self.services.studio.activate)(&self.studio.token.text);
        match result {
            Ok(()) => {
                self.studio.token.replace_text(String::new());
                self.read_studio();
                // The badge already says Active; only explain the rest.
                self.studio.feedback = match self.studio.facts.as_ref().map(|facts| facts.status) {
                    None | Some(StudioStatus::Active { .. }) => None,
                    Some(StudioStatus::UpdateAccessEnded { .. }) => Some((
                        t("Entitlement saved. This build isn't covered by the included updates; install a covered build to use Studio output."),
                        false,
                    )),
                    Some(other) => Some((short_message(other), false)),
                };
            }
            Err(error) => self.studio.feedback = Some((error, true)),
        }
    }

    fn download_model(&mut self) {
        if self.studio.download.is_some() {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.studio.download = Some(Download {
            cancel: cancel.clone(),
            fraction: 0.0,
            detail: String::new(),
        });
        self.studio.download_error = None;
        let install = self.services.studio.install;
        self.studio_job(move |send| {
            let outcome = install(&|progress| send(Message::Progress(progress)), &cancel);
            send(Message::Installed(outcome));
        });
    }

    fn test_speed(&mut self) {
        self.studio.testing = true;
        self.studio.test_result = None;
        let benchmark = self.services.studio.benchmark;
        self.studio_job(move |send| send(Message::Tested(benchmark())));
    }

    fn remove_model(&mut self) {
        let remove = self.services.studio.remove;
        self.studio_job(move |send| send(Message::Removed(remove())));
    }

    fn copy_value(&mut self, which: &'static str, value: Option<String>, tx: &mut Tx) {
        if value.is_some_and(|value| (self.services.studio.copy)(&value)) {
            let until = tx.clock() + COPIED_SECONDS;
            self.studio.copied = Some((which, until));
            tx.wake_at(until);
        }
    }

    /// Put a copy button's own label back once it has said "Copied".
    pub(super) fn expire_copied(&mut self, now: f64, tx: &mut Tx) -> bool {
        match self.studio.copied {
            Some((_, until)) if now >= until => {
                self.studio.copied = None;
                true
            }
            Some((_, until)) => {
                tx.wake_at(until);
                false
            }
            None => false,
        }
    }
}

pub(super) fn view(s: &State, th: &Theme) -> El {
    let Some(facts) = &s.studio.facts else {
        return col().w_full();
    };
    let mut page = col().key("studio").w_full().child(identity(facts, th));
    if facts.status == StudioStatus::ConfigurationUnavailable {
        return page;
    }
    page = page
        .child(divider(th))
        .child(ai_names(s, facts, th))
        .child(divider(th))
        .child(included(th))
        .child(divider(th))
        .child(license(s, facts, th));
    page
}

/// A small tinted tag.
fn tag(words: String, color: rune::Color) -> El {
    el().px(8.0)
        .py(2.0)
        .radius(999.0)
        .fill(color.alpha(0.16))
        .child(styled(words, 11.0, 600.0, color))
}

/// The product, its state in one sentence, and the step that goes with it.
fn identity(facts: &Facts, th: &Theme) -> El {
    let (state, class) = status_pill(facts.status);
    let color = match class {
        "studio-status-pill-active" => th.accent,
        "studio-status-pill-warning" => rune::Color::srgb(0xD99A1E),
        "studio-status-pill-attention" => th.danger,
        _ => th.text_secondary,
    };
    row()
        .w_full()
        .px(INSET)
        .gap(16.0)
        .items_center()
        .child(app_icon(56.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(4.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(styled(t("ApexShot Studio"), 20.0, 700.0, th.text))
                        .child(tag(state, color).key("studio-state")),
                )
                .child(
                    styled(short_message(facts.status), 12.0, 400.0, th.text_muted)
                        .key("studio-message")
                        .wrap(),
                ),
        )
        .child(
            button(
                "studio-page-link",
                &studio_page_action_label(facts.status),
                false,
                true,
                th,
            )
            .on_press(|s: &mut State, _: &mut Tx| {
                (s.services.open_url)(&crate::studio_entitlement::studio_page_url())
            }),
        )
}

/// A title and explanation with a control at the trailing edge.
fn line(title: El, hint: Option<String>, control: Vec<El>, th: &Theme) -> El {
    let mut words = col().grow(1.0).min_w(0.0).gap(2.0).child(title);
    if let Some(hint) = hint {
        words = words.child(styled(hint, 12.0, 400.0, th.text_muted).wrap());
    }
    row()
        .w_full()
        .px(INSET)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .child(words)
        .children(control)
}

fn title(words: impl Into<String>, th: &Theme) -> El {
    styled(words, 12.5, 500.0, th.text)
}

fn ai_names(s: &State, facts: &Facts, th: &Theme) -> El {
    let locked = facts.locked();
    let hint = if !facts.supported {
        t("This PC is better off with the free names.")
    } else if locked {
        ai_names_locked_hint(facts.status)
    } else {
        t("Runs on this PC. Nothing is uploaded.")
    };
    let on = s.config.organizer_ai_enabled && !locked && facts.supported;
    let usable = facts.installed && !locked && facts.supported;
    let name = t("Name screenshots with AI");
    let mut switch = toggle("ai-names", &name, on, usable, th);
    if usable {
        switch = switch.on_press(move |s: &mut State, tx: &mut Tx| {
            s.edit(("ai-names", ""), tx, move |config| {
                config.organizer_ai_enabled = !on
            })
        });
    }
    let heading = row()
        .gap(8.0)
        .items_center()
        .child(title(name, th))
        .child(tag(t("Beta"), rune::Color::srgb(0xD99A1E)));

    let mut examples = col().w_full().px(INSET).py(8.0).gap(6.0).child(styled(
        if facts.own {
            t("Recent names")
        } else {
            t("Examples")
        },
        11.0,
        600.0,
        th.text_muted,
    ));
    for (free, ai) in &facts.examples {
        examples = examples.child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .child(
                    styled(free.clone(), 12.0, 400.0, th.text_muted)
                        .w(190.0)
                        .truncate(),
                )
                .child(styled("→", 12.0, 400.0, th.text_muted))
                .child(
                    styled(ai.clone(), 12.0, 500.0, th.text)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                ),
        );
    }

    let mut block = col()
        .w_full()
        .gap(2.0)
        .child(section_title(t("AI names"), None, th))
        .child(line(heading, Some(hint), vec![switch], th))
        .child(examples);
    if !facts.supported {
        block = block.child(line(
            title(t("Model"), th),
            Some(t(
                "AI names need at least 8 GB of memory, 4 processor cores, and AVX2.",
            )),
            Vec::new(),
            th,
        ));
    }
    if facts.supported || facts.installed {
        block = block.child(model(s, facts, th));
    }
    if !facts.active() {
        let left = facts.trial_left.to_string();
        let total = TRIAL_NAMES.to_string();
        block = block.child(line(
            title(t("Free trial"), th),
            Some(ai_names_trial_hint(facts.status, &left, &total)),
            Vec::new(),
            th,
        ));
    }
    block
}

/// The model: ready to test or remove, downloading, or a one-time download.
fn model(s: &State, facts: &Facts, th: &Theme) -> El {
    let size = size_text(facts.model_bytes);
    if let Some(download) = &s.studio.download {
        let cancel = button("model-cancel", &t("Cancel"), false, true, th).on_press(
            |s: &mut State, _: &mut Tx| {
                if let Some(download) = &s.studio.download {
                    download.cancel.store(true, Ordering::Relaxed);
                }
            },
        );
        return col()
            .key("model-progress")
            .w_full()
            .gap(4.0)
            .child(line(
                title(facts.model, th),
                Some(download.detail.clone()),
                vec![cancel],
                th,
            ))
            .child(col().w_full().px(INSET).child(meter(download.fraction, th)));
    }
    if !facts.installed {
        let mut hint = t_args("{} · downloads once, then works offline", &[size.as_str()]);
        if let Some(error) = &s.studio.download_error {
            hint = error.clone();
        }
        let download = button("model-download", &t("Download"), false, true, th)
            .on_press(|s: &mut State, _: &mut Tx| s.download_model());
        return line(title(facts.model, th), Some(hint), vec![download], th);
    }
    let testing = s.studio.testing;
    let label = if testing {
        t("Testing…")
    } else {
        t("Test speed")
    };
    let mut test = button("model-test", &label, false, !testing, th);
    if !testing {
        test = test.on_press(|s: &mut State, _: &mut Tx| s.test_speed());
    }
    let remove = button("model-remove", &t("Remove"), false, true, th)
        .on_press(|s: &mut State, _: &mut Tx| s.remove_model());
    let mut hint = t_args("Ready · {}", &[size.as_str()]);
    if let Some(result) = &s.studio.test_result {
        hint = format!("{hint}\n{result}");
    }
    line(title(facts.model, th), Some(hint), vec![test, remove], th)
}

fn included(th: &Theme) -> El {
    let features = [
        (
            t("AI names"),
            t("Clearer screenshot names from a small model on this PC."),
        ),
        (
            t("Motion export"),
            t("Animated titles, timing, and Motion video export in the editors."),
        ),
        (
            t("Upscale"),
            t("Sharpen small captures with offline neural upscaling."),
        ),
        (
            t("Studio styles"),
            t("Frame styles, scene shadows, and presentation transforms."),
        ),
        (
            t("Advanced zoom camera"),
            t("Instant zooms and fine camera control in the video editor."),
        ),
        (t("Redact"), t("Redact faces and private text")),
    ];
    let mut block = col()
        .w_full()
        .gap(2.0)
        .child(section_title(t("What's included"), None, th));
    for (name, words) in features {
        block = block.child(line(title(name, th), Some(words), Vec::new(), th));
    }
    block
}

/// A copy button that reports success on itself.
fn copy_button(
    s: &State,
    key: &'static str,
    resting: String,
    enabled: bool,
    value: fn(&State) -> Option<String>,
    th: &Theme,
) -> El {
    let copied = s.studio.copied.is_some_and(|(which, _)| which == key);
    let label = if copied { t("Copied") } else { resting };
    let mut copy = button(key, &label, false, enabled, th);
    if enabled {
        copy = copy.on_press(move |s: &mut State, tx: &mut Tx| {
            let value = value(s);
            s.copy_value(key, value, tx);
        });
    }
    copy
}

fn license(s: &State, facts: &Facts, th: &Theme) -> El {
    let device = facts
        .device_id
        .clone()
        .unwrap_or_else(|| t("Unavailable on this system"));
    let copy_device = copy_button(
        s,
        "copy-device-id",
        t("Copy"),
        facts.device_id.is_some(),
        |s| {
            s.studio
                .facts
                .as_ref()
                .and_then(|facts| facts.device_id.clone())
        },
        th,
    );
    let mut block = col()
        .w_full()
        .gap(2.0)
        .child(section_title(t("License"), None, th))
        .child(line(
            title(t("Device ID"), th),
            Some(device),
            vec![copy_device],
            th,
        ));
    match facts.status {
        StudioStatus::Active { .. } | StudioStatus::UpdateAccessEnded { .. } => {
            if facts.has_key {
                let copy_key = copy_button(
                    s,
                    "copy-license",
                    t("Copy license"),
                    true,
                    |s| (s.services.studio.license_key)(),
                    th,
                );
                block = block.child(line(title(t("License key"), th), None, vec![copy_key], th));
            }
            let replace = button("replace-license", &t("Replace…"), false, true, th)
                .on_press(|s: &mut State, _: &mut Tx| s.studio.replacing = !s.studio.replacing);
            block = block.child(line(
                title(t("Replace license"), th),
                None,
                vec![replace],
                th,
            ));
            if s.studio.replacing {
                block = block.child(activation(s, th));
            } else if let Some((words, failed)) = &s.studio.feedback {
                block = block.child(feedback(words, *failed, th));
            }
        }
        StudioStatus::NotActivated
        | StudioStatus::InvalidEntitlement
        | StudioStatus::DeviceMismatch
        | StudioStatus::RenewalRequired => {
            block = block
                .child(line(
                    title(t("Activate a license"), th),
                    None,
                    Vec::new(),
                    th,
                ))
                .child(activation(s, th));
        }
        StudioStatus::ConfigurationUnavailable => {}
    }
    block
}

fn feedback(words: &str, failed: bool, th: &Theme) -> El {
    let color = if failed { th.danger } else { th.text_secondary };
    row()
        .key("license-feedback")
        .w_full()
        .px(INSET)
        .child(styled(words.to_string(), 12.0, 500.0, color).wrap())
}

/// The key field and its button, with what the last attempt said.
fn activation(s: &State, th: &Theme) -> El {
    let entry = row()
        .grow(1.0)
        .min_w(0.0)
        .h(30.0)
        .px(10.0)
        .items_center()
        .radius(RADIUS)
        .fill(field_fill(th))
        .child(
            text_input(&s.studio.token, TextStyle::new(12.5, 400.0))
                .key("license-input")
                .grow(1.0)
                .min_w(0.0)
                .px(0.0)
                .color(th.text)
                .placeholder(t("Paste your license key"), th.text_muted)
                .dir(Direction::Ltr)
                .on_edit(|s: &mut State| &mut s.studio.token)
                .on_submit(|s: &mut State, _: &mut Tx| s.activate_license()),
        );
    let activate = button("activate-license", &t("Activate"), false, true, th)
        .on_press(|s: &mut State, _: &mut Tx| s.activate_license());
    let mut form = col().w_full().gap(8.0).child(
        row()
            .w_full()
            .px(INSET)
            .gap(8.0)
            .child(entry)
            .child(activate),
    );
    if let Some((words, failed)) = &s.studio.feedback {
        form = form.child(feedback(words, *failed, th));
    }
    form
}
