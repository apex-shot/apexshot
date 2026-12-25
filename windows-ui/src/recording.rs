//! Recording constants shared with the settings pages.
//!
//! The Windows recorder itself lives in the C++ shell; the settings window only
//! needs the option counts.

pub const VIDEO_MAX_RES_OPTION_COUNT: usize = 7;
pub const VIDEO_FPS_OPTION_COUNT: usize = 4;

/// x264 CRF for a Settings quality tier, on the same 23 / 20 / 16 scale the
/// recorder uses, so an export is never sharper than its recording tier.
pub fn crf_for_quality(tier: u8) -> u32 {
    match tier {
        0 => 23, // Balanced
        2 => 16, // Ultra
        _ => 20, // High (default)
    }
}

#[path = "../../src/recording/editor/mod.rs"]
pub mod editor;

/// Folder recordings land in: Settings' video export location, else the
/// capture shell's own default, `ApexShotRec` inside the Videos folder
/// (`defaultRecordingDirectory` in the shell's settings store). History lists
/// this folder, so the two defaults have to stay the same.
pub fn recording_output_dir(config: &crate::config::AppConfig) -> std::path::PathBuf {
    let configured = config.video_export_location.trim();
    if !configured.is_empty() {
        return std::path::PathBuf::from(configured);
    }
    dirs::video_dir()
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(std::path::PathBuf::from)
                .map(|home| home.join("Videos"))
        })
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("ApexShotRec")
}

#[cfg(test)]
mod output_dir_tests {
    #[test]
    fn recordings_default_to_the_capture_shells_folder() {
        let config = crate::config::AppConfig::default();
        assert!(config.video_export_location.trim().is_empty());
        let dir = super::recording_output_dir(&config);
        assert_eq!(
            dir.file_name().and_then(|name| name.to_str()),
            Some("ApexShotRec")
        );
    }

    #[test]
    fn a_configured_folder_is_used_as_is() {
        let config = crate::config::AppConfig {
            video_export_location: r"D:\Clips".to_string(),
            ..crate::config::AppConfig::default()
        };
        assert_eq!(
            super::recording_output_dir(&config),
            std::path::PathBuf::from(r"D:\Clips")
        );
    }
}
