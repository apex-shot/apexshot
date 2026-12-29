use super::{sidebar_section, t, ui_px_i, ClipsPage, WebcamBindings};
use crate::recording::editor::webcam::{LayerSettings, Rect};
use gtk4::{gdk, glib, prelude::*, Box as GtkBox, DrawingArea, Entry, Label, Orientation};
use std::cell::Cell;
use std::rc::Rc;

fn alignment(bindings: &WebcamBindings, settings: LayerSettings) -> (f64, f64) {
    let index = bindings.state.lock().unwrap().webcam_selected_cue;
    let layouts = bindings.webcam.layouts();
    index
        .and_then(|i| layouts.cues.get(i)?.position)
        .map_or_else(|| settings.overlay_alignment(), |[x, y]| (x, y))
}

fn place(bindings: &WebcamBindings, x: f64, y: f64) {
    let index = bindings.state.lock().unwrap().webcam_selected_cue;
    if let Some(i) = index.filter(|&i| i < bindings.webcam.layouts().cues.len()) {
        bindings.update_layouts(&|layouts| layouts.cues[i].position = Some([x, y]));
    } else {
        bindings.update_settings(&|settings| settings.set_overlay_alignment(x, y));
        (bindings.on_change)();
    }
}

fn snap(value: f64) -> f64 {
    let anchor = (value * 2.0).round() / 2.0;
    if (anchor - value).abs() < 0.045 {
        anchor
    } else {
        value
    }
    .clamp(0.0, 1.0)
}

/// Preserve the camera's pixel proportions even though the placement pad
/// has a different aspect ratio from the footage. Use the same travel for
/// painting and pointer input so the grab point does not jump.
fn pad_size(bindings: &WebcamBindings, s: LayerSettings, w: f64, h: f64) -> (f64, f64) {
    let state = bindings.state.lock().unwrap();
    let aspect = f64::from(state.metadata.width.max(1)) / f64::from(state.metadata.height.max(1));
    let height = h.min(w / aspect);
    (s.w * height * aspect, s.h * height)
}

fn position_pad(bindings: &WebcamBindings) -> DrawingArea {
    let area = DrawingArea::new();
    area.set_content_height(ui_px_i(110));
    area.add_css_class("camera-position-pad");
    area.set_focusable(true);
    area.set_cursor_from_name(Some("move"));
    let hint = t("Drag to position the camera, or use the arrow keys");
    area.set_tooltip_text(Some(&hint));
    area.update_property(&[gtk4::accessible::Property::Label(&hint)]);
    let inset = f64::from(ui_px_i(6));
    area.add_tick_callback({
        let bindings = bindings.clone();
        let last = Cell::new(None);
        move |area, _| {
            let stamp = (
                bindings.webcam.frame_stamp(),
                bindings.poster.borrow().is_some(),
            );
            if last.replace(Some(stamp)) != Some(stamp) {
                area.queue_draw();
            }
            glib::ControlFlow::Continue
        }
    });
    area.connect_state_flags_changed(|area, _| area.queue_draw());
    area.set_draw_func({
        let bindings = bindings.clone();
        move |area, cr, width, height| {
            let s = bindings.webcam.settings().unwrap_or_default();
            let (ax, ay) = alignment(&bindings, s);
            let (width, height) = (f64::from(width), f64::from(height));
            if area.state_flags().intersects(
                gtk4::StateFlags::PRELIGHT
                    | gtk4::StateFlags::FOCUS_VISIBLE
                    | gtk4::StateFlags::ACTIVE,
            ) {
                cr.set_source_rgba(0.5, 0.5, 0.5, 0.55);
                cr.set_line_width(1.0);
                cr.set_dash(&[3.0, 4.0], 0.0);
                cr.move_to(width / 2.0, 0.0);
                cr.line_to(width / 2.0, height);
                cr.move_to(0.0, height / 2.0);
                cr.line_to(width, height / 2.0);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            }
            let w = (width - inset * 2.0).max(1.0);
            let h = (height - inset * 2.0).max(1.0);
            let (bw, bh) = pad_size(&bindings, s, w, h);
            let rect = Rect {
                x: inset + ax * (w - bw),
                y: inset + ay * (h - bh),
                width: bw,
                height: bh,
            };
            let poster = bindings.poster.borrow();
            let image = poster
                .as_ref()
                .filter(|(path, _)| bindings.webcam.track_path().as_ref() == Some(path))
                .map(|(_, image)| image);
            bindings.webcam.draw_placement(cr, rect, s, image);
        }
    });
    let drag = gtk4::GestureDrag::new();
    let origin = Rc::new(Cell::new((0.0, 0.0, 1.0, 1.0)));
    drag.connect_drag_begin({
        let bindings = bindings.clone();
        let origin = origin.clone();
        move |gesture, x, y| {
            let Some(area) = gesture.widget() else { return };
            area.grab_focus();
            (bindings.pause)();
            let s = bindings.webcam.settings().unwrap_or_default();
            let (ax, ay) = alignment(&bindings, s);
            let w = (f64::from(area.width()) - 2.0 * inset).max(1.0);
            let h = (f64::from(area.height()) - 2.0 * inset).max(1.0);
            let (bw, bh) = pad_size(&bindings, s, w, h);
            let (dx, dy) = (w - bw, h - bh);
            let (cx, cy) = (x - inset - bw / 2.0, y - inset - bh / 2.0);
            // Grabbing the camera preserves the pointer offset. Clicking elsewhere recentres it.
            if (cx - ax * dx).abs() <= bw / 2.0 && (cy - ay * dy).abs() <= bh / 2.0 {
                origin.set((ax, ay, dx, dy));
            } else {
                let (x, y) = (snap(cx / dx), snap(cy / dy));
                origin.set((x, y, dx, dy));
                place(&bindings, x, y);
            }
        }
    });
    drag.connect_drag_update({
        let bindings = bindings.clone();
        move |_, x, y| {
            let (ax, ay, dx, dy) = origin.get();
            place(&bindings, snap(ax + x / dx), snap(ay + y / dy));
        }
    });
    area.add_controller(drag);
    let keys = gtk4::EventControllerKey::new();
    keys.connect_key_pressed({
        let bindings = bindings.clone();
        move |_, key, _, _| {
            let (dx, dy) = match key {
                gdk::Key::Left => (-0.01, 0.0),
                gdk::Key::Right => (0.01, 0.0),
                gdk::Key::Up => (0.0, -0.01),
                gdk::Key::Down => (0.0, 0.01),
                _ => return glib::Propagation::Proceed,
            };
            let (x, y) = alignment(&bindings, bindings.webcam.settings().unwrap_or_default());
            (bindings.pause)();
            place(
                &bindings,
                (x + dx).clamp(0.0, 1.0),
                (y + dy).clamp(0.0, 1.0),
            );
            glib::Propagation::Stop
        }
    });
    area.add_controller(keys);
    area
}

#[derive(Clone, Copy)]
enum Field {
    Width,
    Height,
    Radius,
    Zoom,
}

impl Field {
    fn value(self, s: LayerSettings) -> f64 {
        match self {
            Self::Width => s.w,
            Self::Height => s.h,
            Self::Radius => s.radius,
            Self::Zoom => s.zoomed_scale,
        }
    }

    fn set(self, s: &mut LayerSettings, value: f64) {
        let (x, y) = s.overlay_alignment();
        match self {
            Self::Width => s.w = value,
            Self::Height => s.h = value,
            Self::Radius => s.radius = value,
            Self::Zoom => s.zoomed_scale = value,
        }
        s.set_overlay_alignment(x, y);
    }
}

fn percent(bindings: &WebcamBindings, field: Field, title: &str, row: &GtkBox) -> Entry {
    let cell = GtkBox::new(Orientation::Horizontal, ui_px_i(3));
    cell.add_css_class("camera-percent");
    let label = Label::new(Some(&t(title)));
    label.set_hexpand(true);
    label.set_xalign(0.0);
    let entry = Entry::new();
    entry.set_has_frame(false);
    entry.set_width_chars(3);
    entry.set_max_width_chars(4);
    entry.set_input_purpose(gtk4::InputPurpose::Number);
    entry.update_property(&[gtk4::accessible::Property::Label(&t(title))]);
    gtk4::prelude::EditableExt::set_alignment(&entry, 1.0);
    cell.append(&label);
    cell.append(&entry);
    cell.append(&Label::new(Some("%")));
    row.append(&cell);
    let commit = {
        let bindings = bindings.clone();
        move |entry: &Entry| {
            let current = field.value(bindings.webcam.settings().unwrap_or_default());
            if let Ok(value) = entry.text().trim().trim_end_matches('%').parse::<f64>() {
                if value.is_finite() && value != (current * 100.0).round() {
                    (bindings.pause)();
                    bindings.update_settings(&|s| field.set(s, value / 100.0));
                    (bindings.on_change)();
                }
            }
            let actual = field.value(bindings.webcam.settings().unwrap_or_default());
            entry.set_text(&format!("{:.0}", actual * 100.0));
        }
    };
    entry.connect_activate(commit.clone());
    let focus = gtk4::EventControllerFocus::new();
    focus.connect_leave(move |focus| {
        if let Some(entry) = focus.widget().and_downcast::<Entry>() {
            commit(&entry);
        }
    });
    entry.add_controller(focus);
    entry
}

pub(super) fn build(bindings: &WebcamBindings) -> ClipsPage {
    let section = sidebar_section(&t("Placement"));
    let pad = position_pad(bindings);
    section.body.append(&pad);
    let mut fields = Vec::new();
    for pair in [
        [(Field::Width, "Width"), (Field::Height, "Height")],
        [(Field::Radius, "Radius"), (Field::Zoom, "Zoomed")],
    ] {
        let row = GtkBox::new(Orientation::Horizontal, ui_px_i(6));
        row.set_homogeneous(true);
        for (field, name) in pair {
            let entry = percent(bindings, field, name, &row);
            if matches!(field, Field::Zoom) {
                entry.set_tooltip_text(Some(&t("Size while zoomed")));
            }
            fields.push((field, entry));
        }
        section.body.append(&row);
    }
    let webcam = bindings.webcam.clone();
    let refresh = Rc::new(move || {
        let settings = webcam.settings().unwrap_or_default();
        for (field, entry) in &fields {
            let value = format!("{:.0}", field.value(settings) * 100.0);
            if !entry.state_flags().contains(gtk4::StateFlags::FOCUS_WITHIN)
                && entry.text() != value
            {
                entry.set_text(&value);
            }
        }
        pad.queue_draw();
    });
    ClipsPage {
        widget: section.root,
        refresh,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resizing_keeps_the_camera_at_the_selected_edge() {
        let mut s = LayerSettings::default();
        s.set_overlay_alignment(1.0, 0.0);
        Field::Width.set(&mut s, 0.45);
        assert!((s.x + s.w - 1.0).abs() < 1e-8);
        assert_eq!(s.y, 0.0);
        assert_eq!(snap(0.52), 0.5);
        assert_eq!(snap(1.3), 1.0);
        assert_eq!(snap(0.35), 0.35);
    }
}
