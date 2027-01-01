//! The white marks on the stages, decoded once.

use std::cell::RefCell;
use std::collections::HashMap;

use rune::{el, El, Pixels};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Icon {
    ApexShot,
    Storage,
    SignIn,
    Device,
    Connected,
    Update,
    Failed,
    AiNames,
    Trash,
    Search,
    Upscale,
    Export,
}

impl Icon {
    fn png(self) -> &'static [u8] {
        match self {
            Self::ApexShot => include_bytes!("marks/apexshot.png"),
            Self::Storage => include_bytes!("marks/storage.png"),
            Self::SignIn => include_bytes!("marks/sign-in.png"),
            Self::Device => include_bytes!("marks/device.png"),
            Self::Connected => include_bytes!("marks/connected.png"),
            Self::Update => include_bytes!("marks/update.png"),
            Self::Failed => include_bytes!("marks/failed.png"),
            Self::AiNames => include_bytes!("marks/ai-names.png"),
            Self::Trash => include_bytes!("marks/trash.png"),
            Self::Search => include_bytes!("marks/search.png"),
            Self::Upscale => include_bytes!("marks/upscale.png"),
            Self::Export => include_bytes!("marks/export.png"),
        }
    }
}

thread_local! {
    static DECODED: RefCell<HashMap<Icon, Pixels>> = RefCell::new(HashMap::new());
}

/// `kind` drawn `size` points square.
pub(crate) fn icon(kind: Icon, size: f32) -> El {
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
