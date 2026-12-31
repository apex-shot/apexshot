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
    Monitor,
    MonitorChosen,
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
            Self::Monitor => include_bytes!("icons/monitor.png"),
            Self::MonitorChosen => include_bytes!("icons/monitor-chosen.png"),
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
