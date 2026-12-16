//! Resampling a picture through a page-space map: premultiplied-alpha
//! bilinear for RGBA8 and a single-channel lerp for masks.

use kurbo::{Affine, Point};
use rayon::prelude::*;

use crate::{Offset, PixelFormat, Projection, Rect, Tile, tiles, values::convex};

/// The longest side and most pixels a resampled picture may have: the
/// renderer's limits (koharu-renderer/src/pixels.rs `MAX_SIDE`, `MAX_PIXELS`).
pub(crate) const MAX_SIDE: u32 = 32_768;
pub(crate) const MAX_PIXELS: u64 = 1 << 28;

/// Tight bounds of the pixels that aren't zero in `tiles`, in the picture's own
/// plane coordinates (tile coords × 64), or `None` when nothing is painted.
pub(crate) fn painted(tiles: &[Tile], format: PixelFormat) -> Option<Rect> {
    const SIDE: usize = Tile::SIZE as usize;
    let mut bounds: Option<(i64, i64, i64, i64)> = None;
    for tile in tiles {
        let (left, top) = (
            i64::from(tile.x) * tiles::SIZE,
            i64::from(tile.y) * tiles::SIZE,
        );
        for y in 0..SIDE {
            let ends = match format {
                PixelFormat::Rgba8 => {
                    let row = tile.pixels[y * SIDE * 4..(y + 1) * SIDE * 4]
                        .as_chunks::<4>()
                        .0;
                    row.iter()
                        .position(|pixel| pixel[3] > 0)
                        .zip(row.iter().rposition(|pixel| pixel[3] > 0))
                }
                PixelFormat::Gray8 => {
                    let row = &tile.pixels[y * SIDE..(y + 1) * SIDE];
                    row.iter()
                        .position(|&alpha| alpha > 0)
                        .zip(row.iter().rposition(|&alpha| alpha > 0))
                }
            };
            let Some((first, last)) = ends else {
                continue;
            };
            let (x0, x1, y) = (
                left + first as i64,
                left + last as i64 + 1,
                top + y as i64,
            );
            bounds = Some(match bounds {
                None => (x0, y, x1, y + 1),
                Some((bx0, by0, bx1, by1)) => {
                    (bx0.min(x0), by0.min(y), bx1.max(x1), by1.max(y + 1))
                }
            });
        }
    }
    let (x0, y0, x1, y1) = bounds?;
    Some(Rect {
        x: x0 as i32,
        y: y0 as i32,
        width: (x1 - x0) as u32,
        height: (y1 - y0) as u32,
    })
}

/// `tiles` cropped to `rect` as one contiguous buffer, row-major, `bpp` per pixel.
pub(crate) fn crop(tiles: &[Tile], format: PixelFormat, rect: Rect) -> Vec<u8> {
    let bpp = tiles::bytes_per_pixel(format);
    let (width, height) = (rect.width as usize, rect.height as usize);
    let mut out = vec![0u8; width * height * bpp];
    let (left, top) = (i64::from(rect.x), i64::from(rect.y));
    let (right, bottom) = (left + i64::from(rect.width), top + i64::from(rect.height));
    for tile in tiles {
        let (tile_x, tile_y) = (
            i64::from(tile.x) * tiles::SIZE,
            i64::from(tile.y) * tiles::SIZE,
        );
        let (x0, x1) = (left.max(tile_x), right.min(tile_x + tiles::SIZE));
        let (y0, y1) = (top.max(tile_y), bottom.min(tile_y + tiles::SIZE));
        if x0 >= x1 || y0 >= y1 {
            continue;
        }
        let run = (x1 - x0) as usize * bpp;
        for y in y0..y1 {
            let from = (((y - tile_y) as usize) * Tile::SIZE as usize + (x0 - tile_x) as usize) * bpp;
            let to = (((y - top) as usize) * width + (x0 - left) as usize) * bpp;
            out[to..to + run].copy_from_slice(&tile.pixels[from..from + run]);
        }
    }
    out
}

/// The offset `map` is if it is exactly a whole-pixel translation in `i32` range.
pub(crate) fn whole_translation(map: Projection) -> Option<Offset> {
    let affine = map.affine()?;
    let [a, b, c, d, x, y] = affine.as_coeffs();
    if [a, b, c, d] != [1.0, 0.0, 0.0, 1.0] {
        return None;
    }
    let whole = |value: f64| {
        (value.fract() == 0.0 && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&value))
            .then_some(value as i32)
    };
    Some(Offset {
        x: whole(x)?,
        y: whole(y)?,
    })
}

pub(crate) struct Resampled {
    /// New picture origin on the page (floor of the destination bbox).
    pub offset: Offset,
    pub width: u32,
    pub height: u32,
    /// `width`×`height` at plane coords `(0, 0)..(width, height)`.
    pub pixels: Vec<u8>,
}

/// Resamples the picture occupying `src` (plane coords) at `offset` on the page
/// through the page-space `map`. Fails with a human-readable reason when `map`
/// has no inverse, sends the picture past its horizon, folds it over, or
/// resizes it past the limits.
pub(crate) fn resample(
    pixels: &[u8],
    src: Rect,
    format: PixelFormat,
    offset: Offset,
    map: Projection,
) -> std::result::Result<Resampled, String> {
    let bpp = tiles::bytes_per_pixel(format);
    debug_assert_eq!(
        pixels.len(),
        src.width as usize * src.height as usize * bpp
    );
    let placed = map
        * Projection::from(Affine::translate((
            f64::from(offset.x),
            f64::from(offset.y),
        )));
    let inv = placed
        .inverse()
        .ok_or_else(|| "the transform has no inverse".to_owned())?;
    let (sx0, sy0) = (f64::from(src.x), f64::from(src.y));
    let (sx1, sy1) = (
        sx0 + f64::from(src.width),
        sy0 + f64::from(src.height),
    );
    let mut quad = [Point::ZERO; 4];
    for (local, out) in [
        (sx0, sy0),
        (sx1, sy0),
        (sx1, sy1),
        (sx0, sy1),
    ]
    .into_iter()
    .zip(&mut quad)
    {
        let mapped = placed
            .map(Point::new(local.0, local.1))
            .ok_or_else(|| "the transform puts the picture past its horizon".to_owned())?;
        if !mapped.x.is_finite() || !mapped.y.is_finite() {
            return Err("the transform puts the picture past its horizon".to_owned());
        }
        *out = mapped;
    }
    if !convex(quad) {
        return Err("the transform folds the layer over".to_owned());
    }
    let snap = |value: f64| {
        let rounded = value.round();
        if (value - rounded).abs() < 1e-9 {
            rounded
        } else {
            value
        }
    };
    let xs = quad.map(|point| snap(point.x));
    let ys = quad.map(|point| snap(point.y));
    let min = |values: [f64; 4]| values.into_iter().fold(f64::INFINITY, f64::min);
    let max = |values: [f64; 4]| values.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let (x0f, x1f) = (min(xs).floor(), max(xs).ceil());
    let (y0f, y1f) = (min(ys).floor(), max(ys).ceil());
    if x1f <= x0f || y1f <= y0f {
        return Err("the transform shrinks the layer to nothing".to_owned());
    }
    let (width_f, height_f) = (x1f - x0f, y1f - y0f);
    if width_f > f64::from(MAX_SIDE) || height_f > f64::from(MAX_SIDE) {
        return Err(format!(
            "the transform resizes the picture past {MAX_SIDE} pixels on a side"
        ));
    }
    let (width, height) = (width_f as u64, height_f as u64);
    let tile_side = u64::from(Tile::SIZE);
    let tw = width.div_ceil(tile_side) * tile_side;
    let th = height.div_ceil(tile_side) * tile_side;
    if tw > u64::from(MAX_SIDE) || th > u64::from(MAX_SIDE) {
        return Err(format!(
            "the transform resizes the picture past {MAX_SIDE} pixels on a side"
        ));
    }
    if tw * th > MAX_PIXELS {
        return Err(format!(
            "the transform resizes the picture past {MAX_PIXELS} pixels"
        ));
    }
    if !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&x0f)
        || !(f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&y0f)
    {
        return Err("the transform moves the picture out of range".to_owned());
    }
    let (width, height) = (width as u32, height as u32);
    let mut dst = vec![0u8; width as usize * height as usize * bpp];
    let row_len = width as usize * bpp;
    let (src_w, src_h) = (i64::from(src.width), i64::from(src.height));
    dst.par_chunks_mut(row_len)
        .enumerate()
        .for_each(|(dy, row)| {
            for dx in 0..width as usize {
                let p = Point::new(x0f + dx as f64 + 0.5, y0f + dy as f64 + 0.5);
                let Some(mapped) = inv.map(p) else {
                    continue;
                };
                // Source pixel centres sit at `i + 0.5`.
                let sx = snap(mapped.x - 0.5);
                let sy = snap(mapped.y - 0.5);
                if !sx.is_finite() || !sy.is_finite() {
                    continue;
                }
                let (ix, iy) = (sx.floor(), sy.floor());
                let (lx, ly) = (ix - f64::from(src.x), iy - f64::from(src.y));
                if lx < -1.0
                    || lx >= src_w as f64
                    || ly < -1.0
                    || ly >= src_h as f64
                {
                    continue;
                }
                let (lx, ly) = (lx as i64, ly as i64);
                let (tx, ty) = ((sx - ix) as f32, (sy - iy) as f32);
                let weights = [
                    (1.0 - tx) * (1.0 - ty),
                    tx * (1.0 - ty),
                    (1.0 - tx) * ty,
                    tx * ty,
                ];
                let corners = [
                    (lx, ly),
                    (lx + 1, ly),
                    (lx, ly + 1),
                    (lx + 1, ly + 1),
                ];
                let at = dx * bpp;
                match format {
                    PixelFormat::Rgba8 => {
                        let mut acc = [0.0f32; 4];
                        for ((cx, cy), weight) in corners.into_iter().zip(weights) {
                            if cx < 0 || cy < 0 || cx >= src_w || cy >= src_h {
                                continue;
                            }
                            let from = (cy as usize * src_w as usize + cx as usize) * 4;
                            let pixel = &pixels[from..from + 4];
                            let alpha = f32::from(pixel[3]);
                            let channels = [
                                f32::from(pixel[0]) * alpha / 255.0,
                                f32::from(pixel[1]) * alpha / 255.0,
                                f32::from(pixel[2]) * alpha / 255.0,
                                alpha,
                            ];
                            for (channel, value) in acc.iter_mut().zip(channels) {
                                *channel += value * weight;
                            }
                        }
                        let alpha = acc[3];
                        let rounded = alpha.round().clamp(0.0, 255.0);
                        if rounded > 0.0 {
                            let straight = |channel: f32| {
                                (channel * 255.0 / alpha).round().clamp(0.0, 255.0) as u8
                            };
                            row[at..at + 4].copy_from_slice(&[
                                straight(acc[0]),
                                straight(acc[1]),
                                straight(acc[2]),
                                rounded as u8,
                            ]);
                        }
                    }
                    PixelFormat::Gray8 => {
                        let mut acc = 0.0f32;
                        for ((cx, cy), weight) in corners.into_iter().zip(weights) {
                            if cx < 0 || cy < 0 || cx >= src_w || cy >= src_h {
                                continue;
                            }
                            let from = cy as usize * src_w as usize + cx as usize;
                            acc += f32::from(pixels[from]) * weight;
                        }
                        row[at] = acc.round().clamp(0.0, 255.0) as u8;
                    }
                }
            }
        });
    Ok(Resampled {
        offset: Offset {
            x: x0f as i32,
            y: y0f as i32,
        },
        width,
        height,
        pixels: dst,
    })
}
