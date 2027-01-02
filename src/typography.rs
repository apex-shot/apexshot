//! Central UI typography for every ApexShot-drawn surface.
//!
//! Cairo overlay text (capture overlay, recording panel, settings menu,
//! countdown, editor timeline) selects this family so the app renders with
//! one deliberate voice instead of whatever fontconfig maps the generic
//! "Sans" alias to (Noto Sans on most modern installs).
//!
//! Inter ships as a deb dependency (`fonts-inter`), is vendored into the
//! Flatpak, and fontconfig falls back to the system sans everywhere else.
//!
//! Title text can also use the library in `assets/fonts/library`, which every
//! package ships and this module adds to the text stacks at run time.

use std::path::{Path, PathBuf};

/// The ApexShot UI font family used by all Cairo-drawn text.
pub const UI_FONT_FAMILY: &str = "Inter";

/// One family of the bundled title-font library.
pub struct BundledFamily {
    /// The typographic family name both text stacks know it by.
    pub name: &'static str,
    /// The font picker section it is listed under.
    pub category: &'static str,
    /// Its files in the library directory: upright first, then any italic.
    pub files: &'static [&'static str],
}

const fn family(
    name: &'static str,
    category: &'static str,
    files: &'static [&'static str],
) -> BundledFamily {
    BundledFamily {
        name,
        category,
        files,
    }
}

/// The open-licensed families shipped from `assets/fonts/library`. Each has its
/// licence beside it, named after the upright file with `.OFL.txt`.
pub const BUNDLED_FAMILIES: [BundledFamily; 14] = [
    family("Manrope", "Sans Serif", &["Manrope.ttf"]),
    family(
        "Montserrat",
        "Sans Serif",
        &["Montserrat.ttf", "Montserrat-Italic.ttf"],
    ),
    family("Nunito", "Sans Serif", &["Nunito.ttf", "Nunito-Italic.ttf"]),
    family("Space Grotesk", "Sans Serif", &["SpaceGrotesk.ttf"]),
    family("Lora", "Serif", &["Lora.ttf", "Lora-Italic.ttf"]),
    family(
        "Playfair Display",
        "Serif",
        &["PlayfairDisplay.ttf", "PlayfairDisplay-Italic.ttf"],
    ),
    family("Anton", "Display", &["Anton.ttf"]),
    family("Bebas Neue", "Display", &["BebasNeue.ttf"]),
    family("Oswald", "Display", &["Oswald.ttf"]),
    family("Caveat", "Handwriting", &["Caveat.ttf"]),
    family("Dancing Script", "Handwriting", &["DancingScript.ttf"]),
    family("Pacifico", "Handwriting", &["Pacifico.ttf"]),
    family("Fira Code", "Monospace", &["FiraCode.ttf"]),
    family(
        "JetBrains Mono",
        "Monospace",
        &["JetBrainsMono.ttf", "JetBrainsMono-Italic.ttf"],
    ),
];

/// The picker section of a bundled family, or `None` for a system one.
pub fn bundled_font_category(name: &str) -> Option<&'static str> {
    BUNDLED_FAMILIES
        .iter()
        .find(|family| family.name == name)
        .map(|family| family.category)
}

/// Where the library lives: `share/apexshot/fonts` of the install this binary
/// belongs to, then the source checkout, then the system prefixes.
///
/// The installed copy comes first because a released binary must not depend on
/// the directory it was compiled in.
pub fn bundled_font_directory() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(bin) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        candidates.push(bin.join("../share/apexshot/fonts"));
        candidates.push(bin.join("share/apexshot/fonts"));
    }
    // This crate's root, or the Windows crate one level below it.
    let source = Path::new(env!("CARGO_MANIFEST_DIR"));
    candidates.push(source.join("assets/fonts/library"));
    candidates.push(source.join("../assets/fonts/library"));
    candidates.push(PathBuf::from("/usr/share/apexshot/fonts"));
    candidates.push(PathBuf::from("/usr/local/share/apexshot/fonts"));
    // The Windows package keeps other faces in the same folder, so look for
    // one of the library's own.
    let probe = BUNDLED_FAMILIES[0].files[0];
    candidates
        .into_iter()
        .find(|directory| directory.join(probe).is_file())
}

fn bundled_font_files() -> Vec<PathBuf> {
    let Some(directory) = bundled_font_directory() else {
        eprintln!("[fonts] the bundled title fonts are missing");
        return Vec::new();
    };
    BUNDLED_FAMILIES
        .iter()
        .flat_map(|family| family.files)
        .map(|file| directory.join(file))
        .collect()
}

/// Add the library to Pango, which lists the font picker and draws title
/// previews and exports. Pango keeps one font map per thread, so every thread
/// that lays out title text calls this.
pub fn register_bundled_fonts() {
    thread_local! {
        static REGISTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if REGISTERED.replace(true) {
        return;
    }
    add_to_pango(&bundled_font_files());
}

#[cfg(target_os = "windows")]
fn add_to_pango(files: &[PathBuf]) {
    use pango::prelude::FontMapExt;

    let fonts = pangocairo::FontMap::default();
    for file in files {
        if let Err(error) = fonts.add_font_file(file) {
            eprintln!("[fonts] Pango could not load {}: {error}", file.display());
        }
    }
}

/// Pango here reads fontconfig, whose application fonts every map made from
/// then on sees. `pango_font_map_add_font_file` needs a newer Pango than the
/// oldest distribution the packages target.
#[cfg(not(target_os = "windows"))]
fn add_to_pango(files: &[PathBuf]) {
    use gtk4::glib::translate::ToGlibPtr;
    use gtk4::prelude::ObjectExt;
    use std::ffi::c_void;

    // fontconfig's current configuration is shared by the whole process.
    static ADDED: std::sync::Once = std::sync::Once::new();
    ADDED.call_once(|| add_to_fontconfig(files));

    // A map this thread made earlier still holds the old catalogue.
    let map = pangocairo::FontMap::default();
    if map.type_().name() != "PangoCairoFcFontMap" {
        return;
    }
    let Some(symbol) = library_symbol(c"libpangoft2-1.0.so.0", c"pango_fc_font_map_config_changed")
    else {
        return;
    };
    let pointer: *mut pango::ffi::PangoFontMap = map.to_glib_none().0;
    // SAFETY: the symbol has this signature, and the map was just checked to be
    // a fontconfig one.
    unsafe {
        let changed = std::mem::transmute::<*mut c_void, unsafe extern "C" fn(*mut c_void)>(symbol);
        changed(pointer.cast());
    }
}

#[cfg(not(target_os = "windows"))]
fn add_to_fontconfig(files: &[PathBuf]) {
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::os::unix::ffi::OsStrExt;

    type AddFile = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;

    let Some(symbol) = library_symbol(c"libfontconfig.so.1", c"FcConfigAppFontAddFile") else {
        eprintln!("[fonts] fontconfig is unavailable; title fonts fall back to system ones");
        return;
    };
    // SAFETY: the symbol has this signature.
    let add = unsafe { std::mem::transmute::<*mut c_void, AddFile>(symbol) };
    for file in files {
        let Ok(path) = CString::new(file.as_os_str().as_bytes()) else {
            continue;
        };
        // SAFETY: a null configuration means the current one, and `path` is
        // NUL-terminated for the length of the call.
        if unsafe { add(std::ptr::null_mut(), path.as_ptr()) } == 0 {
            eprintln!("[fonts] fontconfig could not load {}", file.display());
        }
    }
}

/// The address of `symbol` in `library`, which stays loaded.
#[cfg(not(target_os = "windows"))]
fn library_symbol(
    library: &std::ffi::CStr,
    symbol: &std::ffi::CStr,
) -> Option<*mut std::ffi::c_void> {
    // SAFETY: both names are NUL-terminated, and the library is never closed.
    unsafe {
        let handle = libc::dlopen(library.as_ptr(), libc::RTLD_NOW);
        if handle.is_null() {
            return None;
        }
        let address = libc::dlsym(handle, symbol.as_ptr());
        (!address.is_null()).then_some(address)
    }
}

/// Add the library to Rune, which draws the picker's samples in each family and
/// keeps its own process-wide font collection.
#[cfg(feature = "rune-image-editor")]
pub fn register_rune_fonts() {
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    REGISTERED.call_once(|| {
        for file in bundled_font_files() {
            match std::fs::read(&file) {
                Ok(bytes) => {
                    rune::text::add_font(bytes);
                }
                Err(error) => eprintln!("[fonts] could not read {}: {error}", file.display()),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_file_has_its_licence_beside_it() {
        let directory = bundled_font_directory().expect("the checkout holds the library");
        for family in &BUNDLED_FAMILIES {
            for file in family.files {
                assert!(directory.join(file).is_file(), "{file} is missing");
            }
            let licence = family.files[0].replace(".ttf", ".OFL.txt");
            assert!(directory.join(&licence).is_file(), "{licence} is missing");
        }
    }

    /// A family fontconfig cannot find is replaced by another one, so the face
    /// Pango loads must carry the name that was asked for.
    #[test]
    fn every_bundled_family_resolves_to_its_own_face() {
        use pango::prelude::{FontExt, FontMapExt};

        register_bundled_fonts();
        let map = pangocairo::FontMap::default();
        let context = map.create_context();
        for family in &BUNDLED_FAMILIES {
            let mut wanted = pango::FontDescription::new();
            wanted.set_family(family.name);
            wanted.set_absolute_size(24.0 * f64::from(pango::SCALE));
            let font = map
                .load_font(&context, &wanted)
                .unwrap_or_else(|| panic!("{} loads", family.name));
            // The loaded font describes the face that was matched.
            assert_eq!(
                font.describe().family().as_deref(),
                Some(family.name),
                "{} fell back to another face",
                family.name
            );
        }
    }

    #[cfg(feature = "rune-image-editor")]
    #[test]
    fn rune_knows_every_bundled_family_by_name() {
        let directory = bundled_font_directory().expect("the checkout holds the library");
        for family in &BUNDLED_FAMILIES {
            for file in family.files {
                let bytes = std::fs::read(directory.join(file)).unwrap();
                assert_eq!(
                    rune::text::add_font(bytes),
                    [family.name],
                    "{file} registers under another name"
                );
            }
        }
    }
}
