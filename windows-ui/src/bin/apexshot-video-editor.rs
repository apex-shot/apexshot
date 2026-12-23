#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    apexshot_settings::platform::prepare_process();

    // The release smoke test runs the installed editor with `--self-check
    // <report>`: GTK must start, the bundled ffmpeg and ffprobe must run, and
    // the bundled ONNX Runtime must load.
    let mut args = std::env::args_os().skip(1);
    let flag = args.next();
    #[cfg(windows)]
    if flag.as_deref() == Some(std::ffi::OsStr::new("--finish-cursor")) {
        let Some(path) = args.next() else {
            std::process::exit(1)
        };
        if let Err(err) =
            apexshot_settings::recording::editor::playable::publish(std::path::Path::new(&path))
        {
            eprintln!("Could not render recording cursor: {err:#}");
            std::process::exit(1);
        }
        return;
    }
    if flag.is_some_and(|flag| flag == "--self-check") {
        let report = args.next().map(std::path::PathBuf::from);
        let result: anyhow::Result<()> = gtk4::init()
            .map_err(|error| anyhow::anyhow!("GTK failed to start: {error}"))
            .and_then(|()| apexshot_settings::recording::editor::ffmpeg::ensure_tools_available())
            .and_then(|()| {
                apexshot_settings::recording::editor::redaction::gpu::runtime_check()
                    .map_err(anyhow::Error::msg)
            });
        let text = match &result {
            Ok(()) => "ok".to_string(),
            Err(error) => format!("failed: {error}"),
        };
        if let Some(report) = report {
            let _ = std::fs::write(report, &text);
        }
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }

    apexshot_settings::i18n::init_from_config();

    let initial =
        apexshot_settings::video_editor::initial_video_from_args(std::env::args_os().skip(1));
    if let Err(error) = apexshot_settings::video_editor::show_video_editor_window(initial) {
        eprintln!("Failed to open video editor: {error}");
        std::process::exit(1);
    }
}
