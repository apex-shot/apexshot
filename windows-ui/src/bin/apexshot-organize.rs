#![cfg_attr(windows, windows_subsystem = "windows")]

//! The capture shell runs this right after saving a screenshot. It reads one
//! JSON `OrganizeRequest` on stdin, names, renames, and indexes the capture,
//! and prints the capture's final path on stdout. Any failure prints the
//! original path, so the shell always gets a usable path. A `clean_text`
//! request instead rebuilds the layout of copied OCR text and prints JSON.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

use apexshot_organizer::organize::{
    ai_stem_for, may_rename, organize_capture_with_stem, parse_name_style, OrganizeOutcome,
    OrganizeRequest, OrganizeSettings,
};
use apexshot_organizer::text_layout::{rebuild, TextKind};
use apexshot_organizer::OcrPage;

fn main() {
    let started = std::time::Instant::now();
    let mut raw = String::new();
    if std::io::stdin().read_to_string(&mut raw).is_err() {
        std::process::exit(2);
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&raw) {
        if value.get("task").and_then(|task| task.as_str()) == Some("clean_text") {
            clean_text(value);
            return;
        }
    }
    let Ok(request) = serde_json::from_str::<OrganizeRequest>(&raw) else {
        std::process::exit(2);
    };

    let config = apexshot_settings::config::load_config();
    let use_ai = request.allow_ai && apexshot_settings::ai_names::ai_allowed(&config);
    let settings = OrganizeSettings {
        auto_name: config.organizer_auto_name,
        style: parse_name_style(&config.organizer_name_style),
        excluded_apps: config.organizer_excluded_apps.clone(),
    };

    let namer = if use_ai {
        let tier = apexshot_settings::ai_names::tier_from_setting(&config.organizer_ai_model);
        // The shell names in the background and moves its clipboard copy and
        // card to the new path when this process is done, so the model gets
        // one 2.5 s budget to add a topic to the rule-based name; nothing
        // renames the capture afterwards.
        let deadline = started + std::time::Duration::from_millis(2500);
        match apexshot_settings::ai_names::running_server(tier, deadline) {
            Some(base_url) => Some(apexshot_settings::ai_names::Namer { base_url, deadline }),
            None => {
                // Either nothing is running or the model is still loading.
                // This capture keeps its rule-based name; start_server starts
                // a server when there is none and leaves a loading one alone.
                apexshot_settings::ai_names::start_server(tier);
                None
            }
        }
    } else {
        None
    };

    let Some(index_path) = apexshot_settings::config::organizer_index_path() else {
        println!("{}", display_path(&request.path));
        return;
    };

    let captured_at = chrono::Local::now();
    let ai_stem = namer.as_ref().and_then(|n| {
        ai_stem_for(
            &request,
            &settings,
            captured_at,
            n as &dyn apexshot_organizer::ai::AiNamer,
        )
    });
    if request.rename_delay_ms > 0 {
        let deadline = started + std::time::Duration::from_millis(request.rename_delay_ms);
        let now = std::time::Instant::now();
        if deadline > now {
            std::thread::sleep(deadline - now);
        }
    }
    let settings = if may_rename(&request) {
        settings
    } else {
        OrganizeSettings {
            auto_name: false,
            ..settings
        }
    };
    let outcome =
        organize_capture_with_stem(&request, &settings, &index_path, captured_at, ai_stem);
    if outcome.ai_named && !apexshot_settings::studio_entitlement::studio_unlocked() {
        apexshot_settings::ai_names::consume_trial();
    }
    show_ai_names_card(&outcome, &config, &index_path);
    println!("{}", display_path(&outcome.path));
}

/// Rebuild copied OCR text: tables, code indentation, paragraphs, and lists.
fn clean_text(value: serde_json::Value) {
    let Some(page) = value
        .get("page")
        .cloned()
        .and_then(|page| serde_json::from_value::<OcrPage>(page).ok())
    else {
        println!("{{}}");
        return;
    };
    let config = apexshot_settings::config::load_config();
    if !config.ocr_keep_layout {
        println!("{{}}");
        return;
    }
    let layout = rebuild(&page);
    let kind = match layout.kind {
        TextKind::Prose => "prose",
        TextKind::List => "list",
        TextKind::Code => "code",
        TextKind::Table => "table",
    };
    println!(
        "{}",
        serde_json::json!({
            "text": layout.text,
            "html": layout.html,
            "kind": kind,
        })
    );
}

/// The capture's path as the shell writes it into its own logs and records.
fn display_path(path: &Path) -> String {
    let display = path.to_string_lossy();
    if cfg!(windows) {
        display.replace('/', "\\")
    } else {
        display.into_owned()
    }
}

/// Show the one AI names card this capture earned, without delaying the path.
/// Returns whether a card was started.
fn show_ai_names_card(
    outcome: &OrganizeOutcome,
    config: &apexshot_settings::config::AppConfig,
    index_path: &Path,
) -> bool {
    use apexshot_settings::ai_names::{claim_card, trial_remaining, CardKind};

    // A window that advertises something already owns the screen. Leaving the
    // card's one-off claim unspent keeps it available for the next capture.
    let slot_free = apexshot_settings::promo_slot::is_free();
    let kind = if slot_free
        && outcome.ai_named
        && !apexshot_settings::studio_entitlement::studio_unlocked()
        && trial_remaining() == 0
        && claim_card(CardKind::TrialEnded)
    {
        Some(CardKind::TrialEnded)
    } else if slot_free
        && !config.organizer_ai_enabled
        && apexshot_settings::ai_names::recommend().tier.is_some()
        && outcome.renamed
        && index_has_auto_named(index_path, 20)
        && claim_card(CardKind::TryAiNames)
    {
        Some(CardKind::TryAiNames)
    } else {
        None
    };
    if let Some(kind) = kind {
        spawn_card(kind);
        return true;
    }
    false
}

/// True when the index holds at least `at_least` auto-named captures.
fn index_has_auto_named(path: &Path, at_least: usize) -> bool {
    let Ok(index) = apexshot_organizer::index::Index::load(path) else {
        return false;
    };
    index
        .entries()
        .iter()
        .filter(|entry| entry.auto_named)
        .count()
        >= at_least
}

/// Start the Settings card process; a failure leaves the path untouched.
fn spawn_card(kind: apexshot_settings::ai_names::CardKind) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let settings = exe.with_file_name("apexshot-settings.exe");
    let mut command = Command::new(settings);
    command.args(["--ai-names-card", kind.arg()]);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let _ = command.spawn();
}
