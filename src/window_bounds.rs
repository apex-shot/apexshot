//! The window body inside a captured frame.
//!
//! A window stream can carry the window's drop shadow around it while the
//! portal reports the window's own geometry at the buffer's corner. Cropping to
//! that reported rect keeps the shadow along the top and left and cuts the
//! window at the bottom and right, in a screenshot and in a recording alike.
//!
//! Both capture paths find the body here instead. A row or column belongs to
//! the body when most of it is fully opaque, which skips the shadow ramp and the
//! rounded corners without mistaking a genuinely translucent window for
//! padding: that case has no body, and the caller keeps the portal's geometry.

/// The share of a row or column that must be fully opaque for it to count.
const SOLID_ALPHA: u8 = 240;

/// The opaque window body as `(x, y, width, height)`, in frame pixels.
///
/// The alpha channel is the fourth byte of every pixel, which is true for both
/// RGBA and BGRA frames. Returns `None` for a frame that is empty, malformed, or
/// has no rows and columns that are mostly opaque.
pub fn solid_body_bounds(
    pixels: &[u8],
    width: u32,
    height: u32,
    stride: u32,
    bytes_per_pixel: u32,
) -> Option<(u32, u32, u32, u32)> {
    if width == 0 || height == 0 || bytes_per_pixel < 4 {
        return None;
    }
    let bpp = bytes_per_pixel as usize;
    let stride = stride as usize;
    if stride < width as usize * bpp {
        return None;
    }
    let needed = (height as usize - 1)
        .checked_mul(stride)?
        .checked_add(width as usize * bpp)?;
    if pixels.len() < needed {
        return None;
    }

    let solid = |x: u32, y: u32| pixels[y as usize * stride + x as usize * bpp + 3] >= SOLID_ALPHA;
    let row_is_body = |y: u32| {
        let count = (0..width).filter(|x| solid(*x, y)).count() as u32;
        count * 2 >= width
    };
    let column_is_body = |x: u32| {
        let count = (0..height).filter(|y| solid(x, *y)).count() as u32;
        count * 2 >= height
    };

    let top = (0..height).find(|y| row_is_body(*y))?;
    let bottom = (0..height).rev().find(|y| row_is_body(*y))?;
    let left = (0..width).find(|x| column_is_body(*x))?;
    let right = (0..width).rev().find(|x| column_is_body(*x))?;
    if bottom < top || right < left {
        return None;
    }

    Some((left, top, right - left + 1, bottom - top + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame with the window body inside a soft shadow ramp, the shape GNOME
    /// returns for a window capture.
    fn shadowed_frame(body_width: u32, body_height: u32, margin: u32) -> Vec<u8> {
        let width = body_width + margin * 2;
        let height = body_height + margin * 2;
        let mut pixels = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let inside_x = x >= margin && x < margin + body_width;
                let inside_y = y >= margin && y < margin + body_height;
                let index = ((y * width + x) * 4) as usize;
                let colour = if inside_x && inside_y { 30 } else { 10 };
                pixels[index] = colour;
                pixels[index + 1] = colour;
                pixels[index + 2] = colour;
                pixels[index + 3] = if inside_x && inside_y { 255 } else { 20 };
            }
        }
        pixels
    }

    #[test]
    fn the_body_excludes_the_shadow_ramp() {
        let pixels = shadowed_frame(16, 12, 3);
        assert_eq!(
            solid_body_bounds(&pixels, 22, 18, 22 * 4, 4),
            Some((3, 3, 16, 12))
        );
    }

    #[test]
    fn rounded_corners_do_not_shrink_the_body() {
        let mut pixels = shadowed_frame(16, 12, 0);
        for y in 0..2u32 {
            for x in 0..2u32 {
                pixels[((y * 16 + x) * 4 + 3) as usize] = 0;
            }
        }
        assert_eq!(
            solid_body_bounds(&pixels, 16, 12, 16 * 4, 4),
            Some((0, 0, 16, 12))
        );
    }

    #[test]
    fn a_translucent_window_has_no_body_to_trust() {
        let mut pixels = shadowed_frame(8, 8, 0);
        for alpha in pixels.iter_mut().skip(3).step_by(4) {
            *alpha = 200;
        }
        assert_eq!(solid_body_bounds(&pixels, 8, 8, 8 * 4, 4), None);
    }

    #[test]
    fn a_frame_that_is_too_short_is_left_to_the_caller() {
        let pixels = shadowed_frame(4, 4, 0);
        assert_eq!(solid_body_bounds(&pixels, 4, 4, 4 * 4, 4).is_some(), true);
        assert_eq!(solid_body_bounds(&pixels[..8], 4, 4, 4 * 4, 4), None);
    }
}
