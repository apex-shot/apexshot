//! The preview's redaction pass: draws the chosen mask style over the video
//! picture, in the same camera space the cursor overlay uses.
//!
//! The layer sits above the Picture and below the cursor overlay inside the
//! preview's squircle, so camera motion blur treats a mask like footage and the
//! selected-mask outline still draws crisp on top. Pixelation and blur both
//! render just the masked slice at source resolution, run the image editor's
//! own CPU pass over it, and draw it back in place: block-average censor with
//! nearest-neighbour sampling for the cells, the editor's box blur with linear
//! sampling for blur. Both match the exporter and the image editor.

use crate::capture::editor::render::{apply_censor_rect, apply_hybrid_blur};
use crate::capture::editor::types::Rect as CensorRect;
use crate::recording::editor::model::source_to_zoomed_point;
use crate::recording::editor::redaction::{RedactionLook, RedactionRect, RedactionStyle};
use gtk4::subclass::prelude::*;
use gtk4::{gdk, glib, graphene, gsk, prelude::*};
use std::cell::{OnceCell, RefCell};
use std::time::Instant;

/// One frame's worth of masks for the redaction pass, already resolved to the
/// source time under the playhead.
#[derive(Clone, PartialEq)]
pub(super) struct PreviewRedactionFrame {
    pub(super) rects: Vec<RedactionRect>,
    pub(super) look: RedactionLook,
    pub(super) view: (f64, f64, f64, f64),
    pub(super) src_w: f64,
    pub(super) src_h: f64,
    pub(super) revealed_at: Option<Instant>,
}

/// Grow a mask's source crop outward to whole mosaic blocks, centred on the
/// mask, so the block pass never ends in a strip of narrow edge blocks that
/// reads as a frame line. The result is clamped to the source frame.
fn grown_source_crop(
    rect: &RedactionRect,
    src_w: f64,
    src_h: f64,
    block: f64,
) -> (f64, f64, f64, f64) {
    let left = (rect.left * src_w).clamp(0.0, src_w);
    let top = (rect.top * src_h).clamp(0.0, src_h);
    let right = (rect.right * src_w).clamp(left, src_w);
    let bottom = (rect.bottom * src_h).clamp(top, src_h);
    let width = (right - left).max(1.0);
    let height = (bottom - top).max(1.0);
    let grow_x = ((width / block).ceil() * block - width) / 2.0;
    let grow_y = ((height / block).ceil() * block - height) / 2.0;
    let left = (left - grow_x).clamp(0.0, src_w);
    let top = (top - grow_y).clamp(0.0, src_h);
    let right = (right + grow_x).clamp(left, src_w);
    let bottom = (bottom + grow_y).clamp(top, src_h);
    (left, top, right, bottom)
}

/// Map a source crop through the visible camera view and snap its edges
/// outward to whole device pixels. Rounding inward would leave a sub-pixel
/// strip of the unredacted picture along an edge, which reads as a border.
fn source_crop_bounds(
    crop: (f64, f64, f64, f64),
    view: (f64, f64, f64, f64),
    widget_w: f64,
    widget_h: f64,
    device_scale: f64,
) -> graphene::Rect {
    let (left, top, right, bottom) = crop;
    let (x0, y0) = source_to_zoomed_point(left, top, view, widget_w, widget_h);
    let (x1, y1) = source_to_zoomed_point(right, bottom, view, widget_w, widget_h);
    let snap_start = |value: f64| (value * device_scale).floor() / device_scale;
    let snap_end = |value: f64| (value * device_scale).ceil() / device_scale;
    let x = snap_start(x0.min(x1));
    let y = snap_start(y0.min(y1));
    let width = (snap_end(x0.max(x1)) - x).max(1.0 / device_scale);
    let height = (snap_end(y0.max(y1)) - y).max(1.0 / device_scale);
    graphene::Rect::new(x as f32, y as f32, width as f32, height as f32)
}

/// Rasterize one source-pixel crop of the picture node into an RGBA image.
///
/// The picture node is laid out in source pixels, so moving the crop's
/// top-left to the origin and clipping to its pixel size reads one unit per
/// source pixel. Both mask styles run the image editor's CPU pass over the
/// returned image and draw it back in the crop's place.
fn sample_source_pixels(
    node: &gsk::RenderNode,
    renderer: &gsk::Renderer,
    crop: (f64, f64, f64, f64),
) -> Option<image::RgbaImage> {
    let pixel_width = (crop.2 - crop.0).round().max(1.0) as u32;
    let pixel_height = (crop.3 - crop.1).round().max(1.0) as u32;
    let transform = gsk::Transform::new().translate(&graphene::Point::new(
        -(crop.0 as f32),
        -(crop.1 as f32),
    ));
    let cropped: gsk::RenderNode = gsk::TransformNode::new(node, &transform).upcast();
    let viewport = graphene::Rect::new(0.0, 0.0, pixel_width as f32, pixel_height as f32);
    let source_texture = renderer.render_texture(&cropped, Some(&viewport));
    let texture_width = source_texture.width().max(1) as u32;
    let texture_height = source_texture.height().max(1) as u32;
    let mut download = gdk::TextureDownloader::new(&source_texture);
    download.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
    let (bytes, stride) = download.download_bytes();
    let bytes: &[u8] = bytes.as_ref();
    if bytes.is_empty() {
        return None;
    }
    let row_bytes = texture_width as usize * 4;
    let pixels: Vec<u8> = if stride == row_bytes {
        bytes.to_vec()
    } else {
        bytes
            .chunks(stride.max(1))
            .take(texture_height as usize)
            .flat_map(|row| row[..row_bytes.min(row.len())].iter().copied())
            .collect()
    };
    image::RgbaImage::from_raw(texture_width, texture_height, pixels)
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct RedactionLayer {
        pub(super) frame: RefCell<Option<PreviewRedactionFrame>>,
        pub(super) picture: OnceCell<gtk4::Picture>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for RedactionLayer {
        const NAME: &'static str = "ApexShotRedactionLayer";
        type Type = super::RedactionLayer;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for RedactionLayer {}

    impl WidgetImpl for RedactionLayer {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            self.snapshot_redactions(snapshot);
        }
    }

    impl RedactionLayer {
        fn snapshot_redactions(&self, snapshot: &gtk4::Snapshot) {
            let frame = self.frame.borrow();
            let Some(frame) = frame.as_ref() else {
                return;
            };
            let widget = self.obj();
            let width = widget.width() as f64;
            let height = widget.height() as f64;
            if width < 1.0 || height < 1.0 || frame.rects.is_empty() {
                return;
            }

            let black = gdk::RGBA::new(0.0, 0.0, 0.0, 1.0);
            // Snapshot the media paintable itself: its current image is not
            // guaranteed to be a plain texture on every video backend.
            let picture_node: Option<gsk::RenderNode> = self
                .picture
                .get()
                .and_then(|picture| picture.paintable())
                .and_then(|paintable| {
                    let content = gtk4::Snapshot::new();
                    paintable.snapshot(&content, frame.src_w, frame.src_h);
                    content.to_node()
                });
            let animations = gtk4::Settings::default()
                .map_or(true, |settings| settings.is_gtk_enable_animations());
            let reveal_scale = match frame.revealed_at {
                Some(start) if animations => {
                    let elapsed = Instant::now()
                        .saturating_duration_since(start)
                        .as_secs_f64();
                    if elapsed < 0.450 {
                        3.0 - 2.0
                            * crate::recording::editor::click_effect::ease_out_cubic(
                                elapsed / 0.450,
                            )
                    } else {
                        1.0
                    }
                }
                _ => 1.0,
            };

            let device_scale = f64::from(widget.scale_factor().max(1));
            let block = (frame.look.block_fraction() * frame.src_w)
                .round()
                .max(1.0);

            for rect in &frame.rects {
                // The cover the fallback paints when the style pass cannot
                // draw: the mask itself, snapped like every other bound.
                let plain = (
                    rect.left * frame.src_w,
                    rect.top * frame.src_h,
                    rect.right * frame.src_w,
                    rect.bottom * frame.src_h,
                );
                let bounds = source_crop_bounds(plain, frame.view, width, height, device_scale);
                match frame.look.style {
                    RedactionStyle::Solid => {
                        snapshot.append_color(&black, &bounds);
                    }
                    RedactionStyle::Blur => {
                        let (Some(node), Some(renderer)) = (
                            picture_node.as_ref(),
                            widget.native().and_then(|native| native.renderer()),
                        ) else {
                            // Nothing to blur: keep the guarantee that the
                            // face under this rect never shows through.
                            snapshot.append_color(&black, &bounds);
                            continue;
                        };
                        // Grow the crop to whole blocks like the mosaic does,
                        // so the blur's own edge cannot show the sharp frame
                        // as a thin line along the mask.
                        let crop = grown_source_crop(rect, frame.src_w, frame.src_h, block);
                        let Some(mut image) = sample_source_pixels(node, &renderer, crop) else {
                            snapshot.append_color(&black, &bounds);
                            continue;
                        };
                        let image_width = image.width();
                        let image_height = image.height();
                        // The same `apply_hybrid_blur` the image editor runs,
                        // on the same amount: strength maps straight onto its
                        // 1..=25 range, at source-pixel resolution.
                        apply_hybrid_blur(
                            &mut image,
                            CensorRect {
                                x: 0,
                                y: 0,
                                width: image_width as i32,
                                height: image_height as i32,
                            },
                            frame.look.blur_amount(),
                        );
                        let texture = gdk::MemoryTexture::new(
                            image_width as i32,
                            image_height as i32,
                            gdk::MemoryFormat::R8g8b8a8Premultiplied,
                            &glib::Bytes::from_owned(image.into_raw()),
                            image_width as usize * 4,
                        );
                        let texture_bounds = source_crop_bounds(
                            crop,
                            frame.view,
                            width,
                            height,
                            device_scale,
                        );
                        snapshot.append_scaled_texture(
                            &texture,
                            gsk::ScalingFilter::Linear,
                            &texture_bounds,
                        );
                    }
                    RedactionStyle::Pixelate => {
                        let (Some(node), Some(renderer)) = (
                            picture_node.as_ref(),
                            widget.native().and_then(|native| native.renderer()),
                        ) else {
                            snapshot.append_color(&black, &bounds);
                            continue;
                        };
                        // Read a whole number of blocks from the source and
                        // draw the texture on the bounds that same crop maps
                        // to, so no partial block or black sliver can appear.
                        let pixel_block = (block * reveal_scale).round().max(1.0);
                        let crop = grown_source_crop(rect, frame.src_w, frame.src_h, pixel_block);
                        let Some(mut image) = sample_source_pixels(node, &renderer, crop) else {
                            snapshot.append_color(&black, &bounds);
                            continue;
                        };
                        let image_width = image.width();
                        let image_height = image.height();
                        apply_censor_rect(
                            &mut image,
                            CensorRect {
                                x: 0,
                                y: 0,
                                width: image_width as i32,
                                height: image_height as i32,
                            },
                            pixel_block,
                        );
                        let texture = gdk::MemoryTexture::new(
                            image_width as i32,
                            image_height as i32,
                            gdk::MemoryFormat::R8g8b8a8Premultiplied,
                            &glib::Bytes::from_owned(image.into_raw()),
                            image_width as usize * 4,
                        );
                        let texture_bounds = source_crop_bounds(
                            crop,
                            frame.view,
                            width,
                            height,
                            device_scale,
                        );
                        snapshot.append_scaled_texture(
                            &texture,
                            gsk::ScalingFilter::Nearest,
                            &texture_bounds,
                        );
                    }
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct RedactionLayer(ObjectSubclass<imp::RedactionLayer>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl RedactionLayer {
    pub(super) fn new() -> Self {
        glib::Object::builder().build()
    }

    /// The picture whose current frame the mask styles sample.
    pub(super) fn attach_picture(&self, picture: &gtk4::Picture) {
        let _ = self.imp().picture.set(picture.clone());
    }

    pub(super) fn set_frame(&self, frame: Option<PreviewRedactionFrame>) {
        let imp = self.imp();
        if *imp.frame.borrow() == frame {
            return;
        }
        imp.frame.replace(frame);
        self.queue_draw();
    }
}
