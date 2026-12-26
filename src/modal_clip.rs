use gtk4::{glib, prelude::*, subclass::prelude::*};

/// Mask the whole card, including its CSS background and any child that
/// extends to an edge. The mask uses the same path as annotation rendering.
pub(crate) fn clip(card: &impl IsA<gtk4::Widget>, radius: f64) -> gtk4::Box {
    let wrapper: ModalClip = glib::Object::builder()
        .property("orientation", gtk4::Orientation::Vertical)
        .build();
    wrapper.imp().radius.set(radius);
    wrapper.set_halign(card.halign());
    wrapper.set_valign(card.valign());
    // CSS still supplies the fill and padding. The mask owns the silhouette,
    // so a CSS radius or outline must not cut into it or leave a bright lip.
    let css = gtk4::CssProvider::new();
    css.load_from_data("* { border-radius: 0; border-color: transparent; box-shadow: none; }");
    #[allow(deprecated)]
    card.style_context()
        .add_provider(&css, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
    wrapper.append(card);
    wrapper.upcast()
}

mod imp {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    pub struct ModalClip {
        pub radius: Cell<f64>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ModalClip {
        const NAME: &'static str = "ApexShotModalClip";
        type Type = super::ModalClip;
        type ParentType = gtk4::Box;
    }

    impl ObjectImpl for ModalClip {}

    impl WidgetImpl for ModalClip {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let widget = self.obj();
            let (width, height) = (widget.width(), widget.height());
            if width <= 0 || height <= 0 {
                return;
            }

            snapshot.push_mask(gtk4::gsk::MaskMode::Alpha);
            {
                let context = snapshot.append_cairo(&gtk4::graphene::Rect::new(
                    0.0,
                    0.0,
                    width as f32,
                    height as f32,
                ));
                context.set_source_rgb(1.0, 1.0, 1.0);
                crate::capture::editor::render::rounded_rect_path(
                    &context,
                    0.0,
                    0.0,
                    f64::from(width),
                    f64::from(height),
                    self.radius.get(),
                );
                let _ = context.fill();
            }
            snapshot.pop();
            self.parent_snapshot(snapshot);
            snapshot.pop();
        }
    }

    impl BoxImpl for ModalClip {}
}

glib::wrapper! {
    pub struct ModalClip(ObjectSubclass<imp::ModalClip>)
        @extends gtk4::Widget, gtk4::Box,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget, gtk4::Orientable;
}
