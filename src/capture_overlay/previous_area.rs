// The last area a screenshot was taken of, for "Capture Previous Area".
//
// It lives in the state directory rather than the settings file: it is not a
// preference, and every area capture rewrites it.

/// Where the last area was, in the terms of the selector that picked it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PreviousArea {
    /// `[x, y, width, height]` in desktop coordinates, from the Qt selector.
    Desktop([i32; 4]),
    /// From the layer-shell selector.
    Display {
        connector: String,
        /// Where that display sat on the desktop, as `[x, y, width, height]`.
        display: [i32; 4],
        /// The area in that display's captured pixels.
        area: [i32; 4],
    },
}

impl PreviousArea {
    fn on_display(choice: &crate::overlay::MonitorChoice, area: SelectionArea) -> Self {
        Self::Display {
            connector: choice.connector.clone(),
            display: [choice.x, choice.y, choice.width, choice.height],
            area: [area.x, area.y, area.width, area.height],
        }
    }
}

fn previous_area_path() -> Option<PathBuf> {
    let state = dirs::state_dir().or_else(dirs::data_local_dir)?;
    Some(state.join("apexshot").join("previous-area.json"))
}

fn write_previous_area(path: &Path, area: &PreviousArea) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, serde_json::to_vec(area)?)
}

fn read_previous_area(path: &Path) -> Option<PreviousArea> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn remember_previous_area(area: &PreviousArea) {
    let Some(path) = previous_area_path() else {
        return;
    };
    if let Err(error) = write_previous_area(&path, area) {
        eprintln!("[capture_overlay] Could not remember the captured area: {error}");
    }
}

/// The selected rectangle in a helper result, when it reports one.
fn previous_area_from_helper_output(stdout: &str) -> Option<PreviousArea> {
    let field = |key| extract_int(stdout, key);
    let area = [
        field("area_x")?,
        field("area_y")?,
        field("area_width")?,
        field("area_height")?,
    ];
    (area[2] > 0 && area[3] > 0).then_some(PreviousArea::Desktop(area))
}

fn remember_area_from_helper_output(stdout: &str) {
    if let Some(area) = previous_area_from_helper_output(stdout) {
        remember_previous_area(&area);
    }
}
