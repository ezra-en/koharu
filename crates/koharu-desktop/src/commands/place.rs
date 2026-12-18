//! Placing an image file or the clipboard's image as a raster layer on the
//! shown page: decoded, fitted and centred in Rust, as one undo step.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context as _, Result, bail, ensure};
use image::{RgbaImage, imageops::FilterType};
use koharu_renderer::image_reader;
use koharu_scene::{
    Attributes, Content, Edit, LayerId, NewLayer, Offset, Op, Opacity, Raster, Rect, Ref, Size,
    Uuid,
};
use serde::Deserialize;
use specta::Type;
use tauri::{State, Window};
use tauri_runtime_cef::CefRuntime;

use super::{Result as CommandResult, import};
use crate::{app::App, profile};

/// The longest side an image to place may have: the renderer's limit.
const MAX_SIDE: u32 = 32_768;

/// The most pixels an image to place may have: the renderer's limit.
const MAX_PIXELS: u64 = 1 << 28;

/// How far each image after the first moves down and right, so stacked
/// images stay visible.
const CASCADE: i32 = 16;

/// Where a placed image comes from.
#[derive(Clone, Debug, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PlaceSource {
    /// Images picked in the file dialog.
    Files,
    /// Image files dropped on the canvas, or named by a caller.
    Paths(Vec<PathBuf>),
    /// The clipboard's image; nothing when it holds none.
    Clipboard,
}

/// Places each image as a new raster layer centred on the shown page, as one
/// undo step, and gives back their ids, bottom first.
#[tauri::command]
#[specta::specta]
pub async fn place_image(
    app: State<'_, Arc<App>>,
    window: Window<CefRuntime>,
    source: PlaceSource,
) -> CommandResult<Vec<LayerId>> {
    let paths: Option<Vec<PathBuf>> = match source {
        PlaceSource::Files => {
            let extensions: Vec<String> = import::IMAGE_EXTENSIONS
                .iter()
                .map(|extension| match cfg!(target_os = "linux") {
                    true => String::from_iter(
                        extension
                            .chars()
                            .map(|c| format!("[{c}{}]", c.to_uppercase())),
                    ),
                    false => extension.to_string(),
                })
                .collect();
            let dialog = rfd::AsyncFileDialog::new()
                .set_title("Place image")
                .set_parent(&window)
                .add_filter("Images", &extensions);
            match dialog.pick_files().await {
                Some(files) => Some(files.iter().map(|file| file.path().to_owned()).collect()),
                None => return Ok(Vec::new()),
            }
        }
        PlaceSource::Paths(paths) => Some(paths),
        PlaceSource::Clipboard => None,
    };
    let app = Arc::clone(&app);
    Ok(tokio::task::spawn_blocking(move || place(&app, paths.as_deref())).await??)
}

fn place(app: &App, paths: Option<&[PathBuf]>) -> Result<Vec<LayerId>> {
    let (page_id, page_size, raster_index) = {
        let project = app.project.lock();
        let project = project.as_ref().context("no project is open")?;
        let page_id = project.page.context("no page is shown")?;
        let state = project.session.lock().project();
        let page = state.page(page_id)?;
        (page_id, page.size, page.raster_layer_index())
    };

    let images = match paths {
        Some(paths) => paths
            .iter()
            .map(|path| {
                ensure!(import::raster(path), "{} is not an image", path.display());
                Ok((import::stem(path).unwrap_or_default(), decode_file(path)?))
            })
            .collect::<Result<Vec<_>>>()?,
        None => match clipboard_image(app)? {
            Some(image) => vec![(String::new(), image)],
            None => return Ok(Vec::new()),
        },
    };
    if images.is_empty() {
        return Ok(Vec::new());
    }

    let mut ops = Vec::with_capacity(images.len() * 2);
    let mut ids = Vec::with_capacity(images.len());
    for (index, (name, image)) in images.into_iter().enumerate() {
        let ((width, height), offset) = placement(page_size, image.dimensions());
        let offset = cascade(offset, index);
        let pixels = fitted(image, width, height);
        let id = LayerId(Uuid::now_v7());
        ops.push(Op::AddLayer {
            id: Some(Ref::from(id)),
            page: Ref::from(page_id),
            parent: None,
            index: raster_index + index,
            layer: Box::new(NewLayer {
                name,
                visible: true,
                locked: false,
                opacity: Opacity::OPAQUE,
                blend: None,
                attributes: Attributes::new(),
                content: Content::Raster(Raster { offset }),
            }),
        });
        ops.push(Op::WritePixels {
            layer: Ref::from(id),
            rect: Rect {
                x: 0,
                y: 0,
                width,
                height,
            },
            pixels,
        });
        ids.push(id);
    }
    app.edit(Edit {
        label: "place_image".to_owned(),
        ops,
    })?;
    Ok(ids)
}

fn decode_file(path: &Path) -> Result<RgbaImage> {
    let bytes = fs_err::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let bytes = profile::to_srgb(bytes)
        .with_context(|| format!("failed to read the colour profile of {}", path.display()))?;
    let (width, height) = image_reader(&bytes)
        .with_context(|| format!("failed to read {}", path.display()))?
        .into_dimensions()
        .with_context(|| format!("failed to read {}", path.display()))?;
    check_size(width, height)?;
    let image = image_reader(&bytes)
        .with_context(|| format!("failed to decode {}", path.display()))?
        .decode()
        .with_context(|| format!("failed to decode {}", path.display()))?;
    Ok(image.into_rgba8())
}

fn clipboard_image(app: &App) -> Result<Option<RgbaImage>> {
    let image = match app.clipboard(|clipboard| clipboard.get_image()) {
        Ok(image) => image,
        Err(arboard::Error::ContentNotAvailable) => return Ok(None),
        Err(error) => return Err(error).context("failed to read the clipboard"),
    };
    let width = u32::try_from(image.width)
        .context("clipboard image is too large to place (width past u32)")?;
    let height = u32::try_from(image.height)
        .context("clipboard image is too large to place (height past u32)")?;
    check_size(width, height)?;
    RgbaImage::from_raw(width, height, image.bytes.into_owned())
        .context("clipboard image has an unexpected number of bytes")
        .map(Some)
}

fn check_size(width: u32, height: u32) -> Result<()> {
    if width == 0 || height == 0 {
        bail!("image is empty");
    }
    if width > MAX_SIDE || height > MAX_SIDE || u64::from(width) * u64::from(height) > MAX_PIXELS {
        bail!("image is too large to place ({width}×{height})");
    }
    Ok(())
}

/// Where a `width`×`height` image lands on a `page`: centred, 1:1 when it
/// fits, and shrunk uniformly to fit when larger. Returns the pixel size to
/// write and the page offset.
fn placement(page: Size, (width, height): (u32, u32)) -> ((u32, u32), Offset) {
    let sx = f64::from(page.width) / f64::from(width);
    let sy = f64::from(page.height) / f64::from(height);
    let scale = sx.min(sy).min(1.0);
    let (w, h) = if scale < 1.0 {
        (
            ((f64::from(width) * scale).round() as u32).max(1),
            ((f64::from(height) * scale).round() as u32).max(1),
        )
    } else {
        (width, height)
    };
    let offset = Offset {
        x: ((i64::from(page.width) - i64::from(w)).div_euclid(2)) as i32,
        y: ((i64::from(page.height) - i64::from(h)).div_euclid(2)) as i32,
    };
    ((w, h), offset)
}

fn cascade(offset: Offset, index: usize) -> Offset {
    let shift = i32::try_from(index)
        .unwrap_or(i32::MAX)
        .saturating_mul(CASCADE);
    Offset {
        x: offset.x.saturating_add(shift),
        y: offset.y.saturating_add(shift),
    }
}

/// `image`'s pixels at `width`×`height`: unchanged at the same size, else
/// downscaled with premultiplied alpha so transparent edges don't darken.
fn fitted(image: RgbaImage, width: u32, height: u32) -> Vec<u8> {
    if image.dimensions() == (width, height) {
        return image.into_raw();
    }
    let (source_width, source_height) = image.dimensions();
    let mut premultiplied = RgbaImage::new(source_width, source_height);
    for (source, target) in image.pixels().zip(premultiplied.pixels_mut()) {
        let alpha = u16::from(source[3]);
        let mul = |channel: u8| ((u16::from(channel) * alpha + 127) / 255) as u8;
        *target = image::Rgba([mul(source[0]), mul(source[1]), mul(source[2]), source[3]]);
    }
    let mut resized = image::imageops::resize(&premultiplied, width, height, FilterType::Lanczos3);
    for pixel in resized.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        if alpha == 0 {
            *pixel = image::Rgba([0, 0, 0, 0]);
        } else {
            let div = |channel: u8| ((u16::from(channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            *pixel = image::Rgba([div(pixel[0]), div(pixel[1]), div(pixel[2]), pixel[3]]);
        }
    }
    resized.into_raw()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_centres_and_fits_without_enlarging() {
        let ((width, height), offset) = placement(
            Size {
                width: 1000,
                height: 1500,
            },
            (500, 500),
        );
        assert_eq!((width, height), (500, 500));
        assert_eq!(offset, Offset { x: 250, y: 500 });

        let ((width, height), offset) = placement(
            Size {
                width: 101,
                height: 100,
            },
            (10, 10),
        );
        assert_eq!((width, height), (10, 10));
        assert_eq!(offset, Offset { x: 45, y: 45 });

        let ((width, height), offset) = placement(
            Size {
                width: 100,
                height: 100,
            },
            (400, 200),
        );
        assert_eq!((width, height), (100, 50));
        assert_eq!(offset, Offset { x: 0, y: 25 });
    }

    #[test]
    fn cascade_moves_later_images_by_16_pixels() {
        let base = Offset { x: 45, y: 45 };
        assert_eq!(cascade(base, 0), base);
        assert_eq!(cascade(base, 1), Offset { x: 61, y: 61 });
        assert_eq!(cascade(base, 2), Offset { x: 77, y: 77 });
    }

    #[test]
    fn rejects_images_past_renderer_limits() {
        assert!(check_size(32_768, 8_192).is_ok());
        assert!(check_size(1, 1).is_ok());
        assert!(check_size(0, 1).is_err());
        assert!(check_size(32_769, 1).is_err());
        assert!(check_size(1, 32_769).is_err());
        assert!(check_size(16_385, 16_384).is_err());
        let error = check_size(40_000, 40_000).unwrap_err().to_string();
        assert!(error.contains("too large to place"));
    }

    #[test]
    fn shrinking_preserves_premultiplied_colour() {
        let mut image = RgbaImage::new(4, 4);
        for y in 0..4 {
            for x in 0..2 {
                image.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
            }
        }
        let pixels = fitted(image, 2, 2);
        assert_eq!(pixels.len(), 2 * 2 * 4);
        for pixel in pixels.chunks_exact(4) {
            if pixel[3] > 0 {
                assert!(pixel[0] > 240, "colour fringed: {pixel:?}");
            }
        }
    }
}
