#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use apexshot_settings::history;

fn main() {
    apexshot_settings::platform::prepare_process();
    apexshot_settings::i18n::init_from_config();
    let shown = if std::env::args_os().skip(1).any(|arg| arg == "--cloud") {
        history::show_history_window_on_cloud()
    } else {
        history::show_history_window()
    };
    if let Err(error) = shown {
        eprintln!("Failed to open history window: {error}");
        std::process::exit(1);
    }
}
