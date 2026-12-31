//! The 3D icons, decoded once.

use std::cell::RefCell;
use std::collections::HashMap;

use rune::{el, El, Pixels};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Icon {
    Studio,
    Storage,
    SignIn,
    Device,
    Connected,
    Update,
    Failed,
    AiNames,
    GlyphStudio,
    GlyphStorage,
    GlyphSignIn,
    GlyphDevice,
    GlyphConnected,
    GlyphUpdate,
    GlyphFailed,
    GlyphAiNames,
    KeyStudio,
    KeyStorage,
    KeySignIn,
    KeyDevice,
    KeyConnected,
    KeyUpdate,
    KeyFailed,
    KeyAiNames,
}

impl Icon {
    fn png(self) -> &'static [u8] {
        match self {
            Self::Studio => include_bytes!("icons/studio.png"),
            Self::Storage => include_bytes!("icons/storage.png"),
            Self::SignIn => include_bytes!("icons/sign-in.png"),
            Self::Device => include_bytes!("icons/device.png"),
            Self::Connected => include_bytes!("icons/connected.png"),
            Self::Update => include_bytes!("icons/update.png"),
            Self::Failed => include_bytes!("icons/failed.png"),
            Self::AiNames => include_bytes!("icons/ai-names.png"),
            Self::GlyphStudio => include_bytes!("icons/glyph-studio.png"),
            Self::GlyphStorage => include_bytes!("icons/glyph-storage.png"),
            Self::GlyphSignIn => include_bytes!("icons/glyph-sign-in.png"),
            Self::GlyphDevice => include_bytes!("icons/glyph-device.png"),
            Self::GlyphConnected => include_bytes!("icons/glyph-connected.png"),
            Self::GlyphUpdate => include_bytes!("icons/glyph-update.png"),
            Self::GlyphFailed => include_bytes!("icons/glyph-failed.png"),
            Self::GlyphAiNames => include_bytes!("icons/glyph-ai-names.png"),
            Self::KeyStudio => include_bytes!("icons/key-studio.png"),
            Self::KeyStorage => include_bytes!("icons/key-storage.png"),
            Self::KeySignIn => include_bytes!("icons/key-sign-in.png"),
            Self::KeyDevice => include_bytes!("icons/key-device.png"),
            Self::KeyConnected => include_bytes!("icons/key-connected.png"),
            Self::KeyUpdate => include_bytes!("icons/key-update.png"),
            Self::KeyFailed => include_bytes!("icons/key-failed.png"),
            Self::KeyAiNames => include_bytes!("icons/key-ai-names.png"),
        }
    }
}

thread_local! {
    static DECODED: RefCell<HashMap<Icon, Pixels>> = RefCell::new(HashMap::new());
}

/// `kind` drawn `size` points square.
pub(super) fn icon(kind: Icon, size: f32) -> El {
    let pixels = DECODED.with_borrow_mut(|decoded| {
        decoded
            .entry(kind)
            .or_insert_with(|| {
                let image = image::load_from_memory(kind.png())
                    .expect("a bundled icon")
                    .into_rgba8();
                Pixels::from_rgba(image.width(), image.height(), image.into_raw())
            })
            .clone()
    });
    el().size(size, size).pixels(&pixels).inert()
}
