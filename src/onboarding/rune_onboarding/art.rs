//! Raster art for the Rune window. The marks come from the same cairo code the
//! GTK window draws with, and the icons from the bundle compiled into the app.

use std::cell::RefCell;
use std::collections::HashMap;

use gtk4::{cairo, gdk_pixbuf, gio, glib, prelude::*};
use rune::{canvas, el, Color, El, LineCap, Pixels, Shape, SurfaceFit};

use crate::capture::editor::render::cairo_argb_to_rgba_image;
use crate::capture::editor::window::icon_names;
use crate::onboarding::{showcase, OnboardingStep};

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Mark {
        step: usize,
        ink: u32,
        width: i32,
    },
    Icon {
        name: &'static str,
        ink: u32,
        edge: i32,
    },
}

fn cached(key: Key, make: impl FnOnce() -> Option<Pixels>) -> Option<Pixels> {
    thread_local! {
        static CACHE: RefCell<HashMap<Key, Pixels>> = RefCell::default();
    }
    if let Some(pixels) = CACHE.with(|cache| cache.borrow().get(&key).cloned()) {
        return Some(pixels);
    }
    let pixels = make()?;
    CACHE.with(|cache| cache.borrow_mut().insert(key, pixels.clone()));
    Some(pixels)
}

fn picture(pixels: Option<Pixels>, width: f32, height: f32) -> El {
    let frame = el().size(width, height).a11y_hidden().inert();
    match pixels {
        Some(pixels) => frame.pixels_fit(&pixels, SurfaceFit::Fit),
        None => frame,
    }
}

fn paint(width: i32, height: i32, draw: impl FnOnce(&cairo::Context)) -> Option<Pixels> {
    let mut surface = cairo::ImageSurface::create(cairo::Format::ARgb32, width, height).ok()?;
    {
        let context = cairo::Context::new(&surface).ok()?;
        draw(&context);
    }
    let stride = surface.stride() as usize;
    let data = surface.data().ok()?;
    let image = cairo_argb_to_rgba_image(width as u32, height as u32, stride, &data);
    Some(Pixels::from_rgba(
        width as u32,
        height as u32,
        image.into_raw(),
    ))
}

/// Points taken by a step's mark: the brand on Welcome, a picture elsewhere.
pub(super) fn mark_size(step: OnboardingStep) -> (f32, f32) {
    if step == OnboardingStep::Welcome {
        (40.0, 40.0)
    } else {
        (96.0, 52.0)
    }
}

/// The mark above a step's heading, painted for a screen of `scale` pixels per
/// point. `ink` is the sRGB colour of the illustrations' lines.
pub(super) fn mark(step: OnboardingStep, dark: bool, ink: u32, scale: f32) -> El {
    let (width, height) = mark_size(step);
    let (pixel_width, pixel_height) = (
        (width * scale).round() as i32,
        (height * scale).round() as i32,
    );
    let key = Key::Mark {
        step: step.position(),
        ink,
        width: pixel_width,
    };
    let pixels = cached(key, || {
        paint(pixel_width, pixel_height, |cr| {
            if step == OnboardingStep::Welcome {
                showcase::paint_brand(cr, f64::from(pixel_width));
                return;
            }
            let channel = |shift: u32| f64::from((ink >> shift) & 0xff) / 255.0;
            cr.scale(
                f64::from(pixel_width) / 96.0,
                f64::from(pixel_height) / 52.0,
            );
            showcase::paint_step(cr, step, (channel(16), channel(8), channel(0)), dark);
        })
    });
    picture(pixels, width, height)
}

/// Finds `name` in the icon bundle compiled into the app.
fn bundled_svg(name: &str) -> Option<glib::Bytes> {
    thread_local! {
        static FILES: HashMap<String, String> = {
            let mut files = HashMap::new();
            let data = glib::Bytes::from_static(icon_names::GRESOURCE_BYTES);
            if let Ok(resource) = gio::Resource::from_data(&data) {
                gio::resources_register(&resource);
            }
            let mut folders = vec![icon_names::RESOURCE_PREFIX.to_string()];
            while let Some(folder) = folders.pop() {
                let Ok(children) =
                    gio::resources_enumerate_children(&folder, gio::ResourceLookupFlags::NONE)
                else {
                    continue;
                };
                for child in children {
                    let path = format!("{}/{child}", folder.trim_end_matches('/'));
                    if child.ends_with('/') {
                        folders.push(path);
                    } else {
                        files.insert(child.trim_end_matches(".svg").to_string(), path);
                    }
                }
            }
            files
        };
    }
    let path = FILES.with(|files| files.get(name).cloned())?;
    gio::resources_lookup_data(&path, gio::ResourceLookupFlags::NONE).ok()
}

/// A bundled icon at `edge` pixels. As in GTK, a symbolic icon takes `ink` and
/// any other keeps its own colours.
pub(super) fn rasterize(name: &str, ink: u32, edge: i32) -> Option<Pixels> {
    let svg = bundled_svg(name)?;
    let loader = gdk_pixbuf::PixbufLoader::new();
    // Fit the longer side into the square; a wide mark keeps its shape.
    loader.connect_size_prepared(move |loader, width, height| {
        let longer = width.max(height).max(1);
        loader.set_size(
            (width * edge / longer).max(1),
            (height * edge / longer).max(1),
        );
    });
    loader.write(&svg).ok()?;
    loader.close().ok()?;
    let pixbuf = loader.pixbuf()?;
    let (width, height) = (pixbuf.width() as usize, pixbuf.height() as usize);
    let (stride, channels) = (pixbuf.rowstride() as usize, pixbuf.n_channels() as usize);
    let symbolic = name.ends_with("-symbolic");
    let [_, red, green, blue] = ink.to_be_bytes();
    let bytes = pixbuf.read_pixel_bytes();
    let mut rgba = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let pixel = &bytes[y * stride + x * channels..][..channels];
            let alpha = if channels == 4 { pixel[3] } else { 255 };
            if symbolic {
                rgba.extend_from_slice(&[red, green, blue, alpha]);
            } else {
                rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], alpha]);
            }
        }
    }
    Some(Pixels::from_rgba(width as u32, height as u32, rgba))
}

pub(super) fn icon(name: &'static str, size: f32, ink: u32, scale: f32) -> El {
    let edge = (size * scale).round() as i32;
    let pixels = cached(Key::Icon { name, ink, edge }, || rasterize(name, ink, edge));
    picture(pixels, size, size)
}

fn glyph(shape: Shape, size: f32) -> El {
    canvas(shape.view_box(16.0, 16.0))
        .size(size, size)
        .a11y_hidden()
        .inert()
}

pub(super) fn minimize_glyph(ink: Color) -> El {
    glyph(Shape::new().fill_svg("M4 10h8v2H4z", ink), 16.0)
}

pub(super) fn close_glyph(ink: Color) -> El {
    glyph(
        Shape::new().stroke_svg(
            "M4.75 4.75l6.5 6.5M11.25 4.75l-6.5 6.5",
            1.9,
            LineCap::Round,
            ink,
        ),
        16.0,
    )
}

/// The ring of a busy indicator. The arc is turned by the caller.
pub(super) fn spinner_track(ink: Color) -> El {
    glyph(
        Shape::new().stroke_svg(
            "M8 2a6 6 0 1 1 0 12a6 6 0 1 1 0-12",
            2.0,
            LineCap::Round,
            ink,
        ),
        16.0,
    )
}

pub(super) fn spinner_arc(ink: Color) -> El {
    glyph(
        Shape::new().stroke_svg("M8 2a6 6 0 0 1 6 6", 2.0, LineCap::Round, ink),
        16.0,
    )
}
