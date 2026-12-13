use gtk4::{
    gdk, glib, prelude::*, ApplicationWindow, Box as GtkBox, Button, DrawingArea,
    EventControllerFocus, EventControllerScroll, EventControllerScrollFlags, GestureClick,
    GestureDrag, Label, Popover,
};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use super::super::super::state::EditorState;
use super::super::super::types::ViewTransform;

pub(super) const MIN_ZOOM_LEVEL: f64 = 0.25;
pub(super) const MAX_ZOOM_LEVEL: f64 = 6.0;
pub(super) const ZOOM_STEP: f64 = 1.1;

pub(super) fn clamp_zoom_level(value: f64) -> f64 {
    value.clamp(MIN_ZOOM_LEVEL, MAX_ZOOM_LEVEL)
}

/// Wire zoom UI controls, ctrl+scroll zoom, and right-button pan.
/// Returns a shared `apply_zoom_change` callback for keyboard shortcuts.
pub(super) fn wire_zoom_controls(
    window: &ApplicationWindow,
    state: &Arc<Mutex<EditorState>>,
    transform: &Arc<Mutex<ViewTransform>>,
    drawing_area: &DrawingArea,
    preview_pan: &super::super::canvas::PreviewPan,
    zoom_button: &Button,
    zoom_header_label: &Label,
    zoom_popup: &GtkBox,
    zoom_minus_btn: &Button,
    zoom_plus_btn: &Button,
    zoom_in_btn: &Button,
    zoom_out_btn: &Button,
    fit_to_screen_btn: &Button,
    zoom_to_selection_btn: &Button,
    zoom_level: &Rc<Cell<f64>>,
    update_canvas_content_size: &Rc<dyn Fn()>,
) -> Rc<dyn Fn(f64)> {
    let apply_zoom_change: Rc<dyn Fn(f64)> = Rc::new({
        let zoom_level = zoom_level.clone();
        let update_canvas_content_size = update_canvas_content_size.clone();
        let drawing_area = drawing_area.clone();
        let pan = preview_pan.clone();
        move |next_zoom| {
            let next = clamp_zoom_level(next_zoom);
            pan.zoom(next / zoom_level.get());
            zoom_level.set(next);
            update_canvas_content_size();
            drawing_area.queue_draw();
        }
    });

    // Make popup focusable and close on focus loss (click outside)
    zoom_popup.set_can_focus(true);
    let zoom_popup_focus = zoom_popup.clone();
    let focus_controller = EventControllerFocus::new();
    focus_controller.connect_leave(move |_| {
        zoom_popup_focus.set_visible(false);
    });
    zoom_popup.add_controller(focus_controller);

    let zoom_popup_btn = zoom_popup.clone();
    zoom_button.connect_clicked(move |_| {
        let becoming_visible = !zoom_popup_btn.is_visible();
        zoom_popup_btn.set_visible(becoming_visible);
        if becoming_visible {
            zoom_popup_btn.grab_focus();
        }
    });

    // Close popup when clicking outside of it (on the window)
    let zoom_popup_window_click = zoom_popup.clone();
    let zoom_button_for_click = zoom_button.clone();
    let window_for_click = window.clone();
    let window_click = GestureClick::new();
    window_click.set_button(0); // Listen for all buttons
    window_click.connect_pressed(move |_, _, click_x, click_y| {
        if !zoom_popup_window_click.is_visible() {
            return;
        }

        // Get popup position relative to window
        let (popup_win_x, popup_win_y) = zoom_popup_window_click
            .translate_coordinates(&window_for_click, 0.0, 0.0)
            .unwrap_or((0.0, 0.0));
        let popup_alloc = zoom_popup_window_click.allocation();

        let in_popup = click_x >= popup_win_x
            && click_x <= popup_win_x + popup_alloc.width() as f64
            && click_y >= popup_win_y
            && click_y <= popup_win_y + popup_alloc.height() as f64;

        // Check if click is on the zoom button (toggle button)
        let (btn_x, btn_y) = zoom_button_for_click
            .translate_coordinates(&window_for_click, 0.0, 0.0)
            .unwrap_or((0.0, 0.0));
        let btn_alloc = zoom_button_for_click.allocation();
        let in_button = click_x >= btn_x
            && click_x <= btn_x + btn_alloc.width() as f64
            && click_y >= btn_y
            && click_y <= btn_y + btn_alloc.height() as f64;

        if !in_popup && !in_button {
            zoom_popup_window_click.set_visible(false);
        }
    });
    window.add_controller(window_click);

    let apply_zoom_change_btn = apply_zoom_change.clone();
    let zoom_level_in = zoom_level.clone();
    let zoom_popup_in = zoom_popup.clone();
    zoom_in_btn.connect_clicked(move |b| {
        apply_zoom_change_btn(zoom_level_in.get() * ZOOM_STEP);
        let _ = b;
        zoom_popup_in.set_visible(false);
    });

    let apply_zoom_change_btn = apply_zoom_change.clone();
    let zoom_level_out = zoom_level.clone();
    let zoom_popup_out = zoom_popup.clone();
    zoom_out_btn.connect_clicked(move |b| {
        apply_zoom_change_btn(zoom_level_out.get() / ZOOM_STEP);
        let _ = b;
        zoom_popup_out.set_visible(false);
    });

    let apply_zoom_change_btn = apply_zoom_change.clone();
    let zoom_popup_fit = zoom_popup.clone();
    fit_to_screen_btn.connect_clicked(move |b| {
        apply_zoom_change_btn(1.0);
        let _ = b;
        zoom_popup_fit.set_visible(false);
    });

    let apply_zoom_change_btn = apply_zoom_change.clone();
    let zoom_level_minus = zoom_level.clone();
    zoom_minus_btn.connect_clicked(move |_| {
        apply_zoom_change_btn(zoom_level_minus.get() / ZOOM_STEP);
    });

    let apply_zoom_change_btn = apply_zoom_change.clone();
    let zoom_level_plus = zoom_level.clone();
    zoom_plus_btn.connect_clicked(move |_| {
        apply_zoom_change_btn(zoom_level_plus.get() * ZOOM_STEP);
    });

    // Make the header label clickable to reset zoom to 100%
    let apply_zoom_change_label = apply_zoom_change.clone();
    let label_click = GestureClick::new();
    label_click.connect_pressed(move |_, _, _, _| {
        apply_zoom_change_label(1.0);
    });
    zoom_header_label.add_controller(label_click);

    let zoom_popup_sel = zoom_popup.clone();
    let state_zoom_sel = state.clone();
    let transform_zoom_sel = transform.clone();
    let pan_sel = preview_pan.clone();
    let apply_selection_zoom = apply_zoom_change.clone();
    let zoom_level_zoom_sel = zoom_level.clone();
    zoom_to_selection_btn.connect_clicked(move |b| {
        let selection_rect = {
            let st = state_zoom_sel.lock().unwrap();
            if let Some(action_idx) = st.selected_action_index {
                if let Some(action) = st.actions.get(action_idx) {
                    super::super::super::selection::action_bounds_with_padding(action, 0.0)
                } else {
                    None
                }
            } else {
                None
            }
        };

        if let Some(rect) = selection_rect {
            let t = *transform_zoom_sel.lock().unwrap();
            let (left, top, right, bottom) = t.canvas_bounds_in_image_coords();
            let w = (right - left).max(1.0);
            let h = (bottom - top).max(1.0);
            let zoom =
                (w / f64::from(rect.width.max(1))).min(h / f64::from(rect.height.max(1))) * 0.9;
            apply_selection_zoom(zoom.max(1.0));
            pan_sel.centre_on(
                (f64::from(rect.x) + 0.5 * f64::from(rect.width) - left) / w,
                (f64::from(rect.y) + 0.5 * f64::from(rect.height) - top) / h,
                zoom_level_zoom_sel.get(),
            );
        }

        if let Some(popover) = b.ancestor(Popover::static_type()) {
            popover.downcast::<Popover>().unwrap().popdown();
        }
        zoom_popup_sel.set_visible(false);
    });

    let scroll_controller = EventControllerScroll::new(
        EventControllerScrollFlags::VERTICAL
            | EventControllerScrollFlags::HORIZONTAL
            | EventControllerScrollFlags::DISCRETE,
    );
    let apply_zoom_change_scroll = apply_zoom_change.clone();
    let zoom_level_scroll = zoom_level.clone();
    let pan_scroll = preview_pan.clone();
    let area_scroll = drawing_area.downgrade();
    scroll_controller.connect_scroll(move |controller, dx, dy| {
        if !controller
            .current_event_state()
            .contains(gdk::ModifierType::CONTROL_MASK)
        {
            if zoom_level_scroll.get() > 1.0 {
                let (x, y) = pan_scroll.origin();
                pan_scroll.set((x - dx * 48.0, y - dy * 48.0));
                if let Some(area) = area_scroll.upgrade() {
                    area.queue_draw();
                }
                return glib::Propagation::Stop;
            }
            return glib::Propagation::Proceed;
        }

        // Prefer vertical; fall back to horizontal for devices that only emit dx.
        let delta = if dy != 0.0 { dy } else { dx };
        if delta < 0.0 {
            apply_zoom_change_scroll(zoom_level_scroll.get() * ZOOM_STEP);
        } else if delta > 0.0 {
            apply_zoom_change_scroll(zoom_level_scroll.get() / ZOOM_STEP);
        }
        glib::Propagation::Stop
    });
    drawing_area.add_controller(scroll_controller);

    let pan_origin = Rc::new(Cell::new((0.0, 0.0)));
    let pan_drag = GestureDrag::new();
    pan_drag.set_button(3);
    let pan_origin_begin = pan_origin.clone();
    let pan_begin = preview_pan.clone();
    pan_drag.connect_drag_begin(move |_, _, _| {
        pan_origin_begin.set(pan_begin.origin());
    });
    let pan = preview_pan.clone();
    let area = drawing_area.downgrade();
    pan_drag.connect_drag_update(move |_, dx, dy| {
        let (x, y) = pan_origin.get();
        pan.set((x + dx, y + dy));
        if let Some(area) = area.upgrade() {
            area.queue_draw();
        }
    });
    drawing_area.add_controller(pan_drag);

    apply_zoom_change
}
