//! Blend a drawn pointer straight into a decoded planar YUV frame, so saving a
//! recording only touches the pixels under the pointer.

/// Chroma layout of a raw frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Chroma {
    /// 4:4:4, one chroma sample per pixel.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    Full,
    /// 4:2:0, one chroma sample per 2x2 pixels.
    Half,
}

impl Chroma {
    pub(super) fn pix_fmt(self) -> &'static str {
        match self {
            Self::Full => "yuv444p",
            Self::Half => "yuv420p",
        }
    }

    fn step(self) -> usize {
        match self {
            Self::Full => 1,
            Self::Half => 2,
        }
    }
}

/// Size and layout of the frames in one raw stream.
#[derive(Debug, Clone, Copy)]
pub(super) struct FrameLayout {
    pub(super) width: usize,
    pub(super) height: usize,
    pub(super) chroma: Chroma,
}

impl FrameLayout {
    fn chroma_size(self) -> (usize, usize) {
        let step = self.chroma.step();
        (self.width.div_ceil(step), self.height.div_ceil(step))
    }

    /// Bytes in one frame: the luma plane followed by both chroma planes.
    pub(super) fn len(self) -> usize {
        let (chroma_width, chroma_height) = self.chroma_size();
        self.width * self.height + 2 * chroma_width * chroma_height
    }
}

/// A square of premultiplied BGRA pixels (Cairo's `ARgb32` on little-endian)
/// and where its top-left corner lands in the frame.
pub(super) struct Patch<'a> {
    pub(super) pixels: &'a [u8],
    pub(super) stride: usize,
    pub(super) side: usize,
    pub(super) x: i64,
    pub(super) y: i64,
}

impl Patch<'_> {
    /// The premultiplied limited-range BT.709 value and alpha of the patch
    /// pixel over frame position `(x, y)`. All zero outside the patch.
    fn yuva(&self, x: i64, y: i64) -> [f32; 4] {
        let (column, row) = (x - self.x, y - self.y);
        let side = self.side as i64;
        if !(0..side).contains(&column) || !(0..side).contains(&row) {
            return [0.0; 4];
        }
        let at = row as usize * self.stride + column as usize * 4;
        let [blue, green, red, alpha] =
            [0, 1, 2, 3].map(|channel| f32::from(self.pixels[at + channel]));
        let opacity = alpha / 255.0;
        let luma = 0.2126 * red + 0.7152 * green + 0.0722 * blue;
        [
            16.0 * opacity + luma * (219.0 / 255.0),
            128.0 * opacity + (blue - luma) / 1.8556 * (224.0 / 255.0),
            128.0 * opacity + (red - luma) / 1.5748 * (224.0 / 255.0),
            opacity,
        ]
    }
}

fn over(source: f32, alpha: f32, destination: u8) -> u8 {
    (source + f32::from(destination) * (1.0 - alpha))
        .round()
        .clamp(0.0, 255.0) as u8
}

/// Composite `patch` over `frame`. Pixels that fall outside either are skipped.
pub(super) fn blend(frame: &mut [u8], layout: FrameLayout, patch: &Patch<'_>) {
    debug_assert_eq!(frame.len(), layout.len());
    let side = patch.side as i64;
    let clip = |start: i64, limit: usize| {
        let end = start.saturating_add(side).clamp(0, limit as i64);
        (start.clamp(0, limit as i64), end)
    };
    let (left, right) = clip(patch.x, layout.width);
    let (top, bottom) = clip(patch.y, layout.height);
    if left >= right || top >= bottom {
        return;
    }

    let (luma, chroma) = frame.split_at_mut(layout.width * layout.height);
    for y in top..bottom {
        for x in left..right {
            let [value, _, _, alpha] = patch.yuva(x, y);
            if alpha > 0.0 {
                let at = y as usize * layout.width + x as usize;
                luma[at] = over(value, alpha, luma[at]);
            }
        }
    }

    // A subsampled chroma sample takes the average of the pixels it covers.
    let step = layout.chroma.step() as i64;
    let (chroma_width, chroma_height) = layout.chroma_size();
    let (u_plane, v_plane) = chroma.split_at_mut(chroma_width * chroma_height);
    let covered = (step * step) as f32;
    for row in top / step..(bottom + step - 1) / step {
        for column in left / step..(right + step - 1) / step {
            let mut sum = [0.0f32; 4];
            for dy in 0..step {
                for dx in 0..step {
                    let pixel = patch.yuva(column * step + dx, row * step + dy);
                    for (total, value) in sum.iter_mut().zip(pixel) {
                        *total += value;
                    }
                }
            }
            let [_, u, v, alpha] = sum.map(|total| total / covered);
            if alpha > 0.0 {
                let at = row as usize * chroma_width + column as usize;
                u_plane[at] = over(u, alpha, u_plane[at]);
                v_plane[at] = over(v, alpha, v_plane[at]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [u8; 4] = [255; 4];
    const RED: [u8; 4] = [0, 0, 255, 255];

    fn black(layout: FrameLayout) -> Vec<u8> {
        let mut frame = vec![128; layout.len()];
        frame[..layout.width * layout.height].fill(16);
        frame
    }

    fn layout(chroma: Chroma) -> FrameLayout {
        FrameLayout {
            width: 4,
            height: 4,
            chroma,
        }
    }

    fn blend_pixel(frame: &mut [u8], layout: FrameLayout, bgra: [u8; 4], x: i64, y: i64) {
        blend(
            frame,
            layout,
            &Patch {
                pixels: &bgra,
                stride: 4,
                side: 1,
                x,
                y,
            },
        );
    }

    #[test]
    fn opaque_pixels_take_their_limited_range_colour() {
        let layout = layout(Chroma::Full);
        let mut frame = black(layout);
        blend_pixel(&mut frame, layout, WHITE, 0, 0);
        blend_pixel(&mut frame, layout, RED, 1, 0);
        assert_eq!([frame[0], frame[16], frame[32]], [235, 128, 128]);
        assert_eq!([frame[1], frame[17], frame[33]], [63, 102, 240]);
    }

    #[test]
    fn transparent_and_off_frame_pixels_change_nothing() {
        let layout = layout(Chroma::Full);
        let mut frame = black(layout);
        blend_pixel(&mut frame, layout, [0; 4], 1, 1);
        for (x, y) in [(-1, 0), (0, -1), (4, 0), (0, 4), (i64::MAX, i64::MIN)] {
            blend_pixel(&mut frame, layout, WHITE, x, y);
        }
        assert_eq!(frame, black(layout));
    }

    #[test]
    fn a_shared_chroma_sample_is_weighted_by_coverage() {
        let layout = layout(Chroma::Half);
        assert_eq!(layout.len(), 24);
        let mut frame = black(layout);
        blend_pixel(&mut frame, layout, RED, 3, 3);
        // One of the four pixels under the last chroma sample is red.
        assert_eq!(frame[15], 63);
        assert_eq!([frame[19], frame[23]], [122, 156]);
        assert_eq!(&frame[16..19], &[128; 3]);
        assert_eq!(&frame[20..23], &[128; 3]);
    }

    #[test]
    fn odd_sizes_use_the_rounded_up_chroma_planes() {
        let layout = FrameLayout {
            width: 3,
            height: 3,
            chroma: Chroma::Half,
        };
        assert_eq!(layout.len(), 17);
        let mut frame = black(layout);
        blend_pixel(&mut frame, layout, WHITE, 2, 2);
        assert_eq!(frame[8], 235);
    }
}
