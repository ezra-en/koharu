//! Reading `.khr` projects and caching their rendered pages as JPEGs.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

use anyhow::{Context as _, Result};
use image::{ExtendedColorType, RgbaImage, codecs::jpeg::JpegEncoder};
use koharu_renderer::Renderer;
use koharu_scene::{Content, Meta, Session};
use serde::{Deserialize, Serialize};
use sha1::{Digest as _, Sha1};
use sha2::Sha256;
use uuid::Uuid;

use crate::scan::PageFile;

const JPEG_QUALITY: u8 = 85;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CacheMeta {
    signature: String,
    pages: usize,
}

/// A chapter whose `.khr` changed since its cached render; a background
/// worker renders it without holding up any request for the rest of the
/// library.
#[derive(Clone, Debug)]
pub struct RenderJob {
    pub khr: PathBuf,
    pub chapter_id: String,
}

/// Resolves a chapter's translated pages from its `.khr` project: rendered
/// cache when fresh, existing cache / translated folder immediately and a
/// queued render when changed. A chapter that can't be opened, such as one
/// open in Koharu, falls back to its cache or folder without affecting any
/// other chapter.
pub fn resolve_translated(
    cache_root: &Path,
    khr: &Path,
    chapter_id: &str,
    folder_pages: &[PageFile],
    render: bool,
    jobs: &mut Vec<RenderJob>,
) -> Vec<PageFile> {
    let cache_dir = chapter_cache_dir(cache_root, chapter_id);
    match Session::open(khr, Meta::default()) {
        Ok(session) => {
            let page_count = session.project().pages().count();
            if !render {
                return placeholder_pages(page_count);
            }
            let signature = match project_signature(&session) {
                Ok(signature) => signature,
                Err(error) => {
                    eprintln!(
                        "warning: {}: couldn't read the project state: {error:#}",
                        khr.display()
                    );
                    return cached_or_folder(&cache_dir, folder_pages);
                }
            };
            if let Some(meta) = read_cache(&cache_dir)
                && meta.signature == signature
            {
                println!(
                    "  cache hit: {} ({} page(s))",
                    khr.file_name().unwrap_or_default().to_string_lossy(),
                    meta.pages
                );
                return cache_pages(&cache_dir, meta.pages);
            }
            // Serve the last render or folder now; the worker renders this
            // signature and the next scan after it finishes reports a hit.
            jobs.push(RenderJob {
                khr: khr.to_path_buf(),
                chapter_id: chapter_id.to_owned(),
            });
            cached_or_folder(&cache_dir, folder_pages)
        }
        Err(error) => {
            let cached = read_cache(&cache_dir);
            let source = if let Some(meta) = &cached {
                format!("cached render ({} page(s))", meta.pages)
            } else if !folder_pages.is_empty() {
                format!("translated folder ({} page(s))", folder_pages.len())
            } else {
                "no translated pages".to_owned()
            };
            eprintln!("warning: {}: {}; serving {}", khr.display(), error, source);
            match cached {
                Some(meta) => cache_pages(&cache_dir, meta.pages),
                None => folder_pages.to_vec(),
            }
        }
    }
}

/// Renders `job`'s chapter as it is now and replaces its cached pages,
/// skipping the render when it already matches the current signature.
pub fn render_chapter(cache_root: &Path, job: &RenderJob) -> Result<usize> {
    let session = Session::open(&job.khr, Meta::default())
        .with_context(|| format!("failed to open {}", job.khr.display()))?;
    let cache_dir = chapter_cache_dir(cache_root, &job.chapter_id);
    let signature = project_signature(&session)?;
    if let Some(meta) = read_cache(&cache_dir)
        && meta.signature == signature
    {
        return Ok(meta.pages);
    }
    let started = Instant::now();
    let pages = render_to_cache(&session, &signature, cache_root, &cache_dir)?;
    println!(
        "  rendered: {} ({} page(s), {:.0}ms)",
        job.khr.file_name().unwrap_or_default().to_string_lossy(),
        pages,
        started.elapsed().as_secs_f64() * 1000.0
    );
    Ok(pages)
}

fn cached_or_folder(cache_dir: &Path, folder_pages: &[PageFile]) -> Vec<PageFile> {
    match read_cache(cache_dir) {
        Some(meta) => cache_pages(cache_dir, meta.pages),
        None => folder_pages.to_vec(),
    }
}

fn placeholder_pages(count: usize) -> Vec<PageFile> {
    (0..count)
        .map(|_| PageFile {
            path: PathBuf::new(),
            ext: "jpg".to_owned(),
            mtime_ms: None,
        })
        .collect()
}

fn cache_pages(cache_dir: &Path, count: usize) -> Vec<PageFile> {
    (0..count)
        .map(|index| PageFile {
            path: page_path(cache_dir, index),
            ext: "jpg".to_owned(),
            mtime_ms: None,
        })
        .collect()
}

fn page_path(cache_dir: &Path, index: usize) -> PathBuf {
    cache_dir.join(format!("{index:05}.jpg"))
}

/// A safe directory name for a chapter ID: `:` and anything outside
/// `[A-Za-z0-9._-]` become `_`, and very long IDs are shortened with a hash.
fn safe_component(id: &str) -> String {
    let mut safe: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() || safe == "." || safe == ".." {
        return "chapter".to_owned();
    }
    if safe.len() > 120 {
        let digest = hex_lower(&Sha1::digest(id.as_bytes()));
        safe.truncate(100);
        safe.push('_');
        safe.push_str(&digest[..16]);
    }
    safe
}

fn chapter_cache_dir(cache_root: &Path, chapter_id: &str) -> PathBuf {
    cache_root.join(safe_component(chapter_id))
}

fn read_cache(cache_dir: &Path) -> Option<CacheMeta> {
    let raw = std::fs::read(cache_dir.join("meta.json")).ok()?;
    let meta: CacheMeta = serde_json::from_slice(&raw).ok()?;
    (0..meta.pages)
        .all(|index| page_path(cache_dir, index).is_file())
        .then_some(meta)
}

fn render_to_cache(
    session: &Session,
    signature: &str,
    cache_root: &Path,
    target: &Path,
) -> Result<usize> {
    std::fs::create_dir_all(cache_root)
        .with_context(|| format!("failed to create {}", cache_root.display()))?;
    let staging = cache_root.join(format!(
        "{}.tmp-{}",
        target.file_name().unwrap_or_default().to_string_lossy(),
        Uuid::new_v4()
    ));
    std::fs::create_dir_all(&staging)
        .with_context(|| format!("failed to create {}", staging.display()))?;
    let rendered = (|| -> Result<usize> {
        let project = session.project();
        let pages: Vec<_> = project.pages().map(|page| page.id).collect();
        let renderer = Renderer::get().passing();
        for (index, page) in pages.iter().enumerate() {
            let frame = renderer
                .render(session, *page)
                .with_context(|| format!("failed to render page {}", index + 1))?;
            let raster = frame
                .rasterize()
                .with_context(|| format!("failed to rasterize page {}", index + 1))?;
            let jpeg = encode_jpeg(raster.image, JPEG_QUALITY)?;
            std::fs::write(page_path(&staging, index), jpeg)
                .with_context(|| format!("failed to write page {}", index + 1))?;
        }
        let meta = CacheMeta {
            signature: signature.to_owned(),
            pages: pages.len(),
        };
        std::fs::write(staging.join("meta.json"), serde_json::to_vec(&meta)?)?;
        Ok(pages.len())
    })();
    let pages = match rendered {
        Ok(pages) => pages,
        Err(error) => {
            let _ = std::fs::remove_dir_all(&staging);
            return Err(error);
        }
    };

    let backup = cache_root.join(format!(
        "{}.old-{}",
        target.file_name().unwrap_or_default().to_string_lossy(),
        Uuid::new_v4()
    ));
    let had_old = target.exists();
    if had_old {
        std::fs::rename(target, &backup)
            .with_context(|| format!("failed to move old cache {}", target.display()))?;
    }
    if let Err(error) = std::fs::rename(&staging, target) {
        if had_old {
            let _ = std::fs::rename(&backup, target);
        }
        let _ = std::fs::remove_dir_all(&staging);
        return Err(error).with_context(|| format!("failed to replace cache {}", target.display()));
    }
    if had_old {
        let _ = std::fs::remove_dir_all(&backup);
    }
    Ok(pages)
}

/// A fingerprint of the project's visible state: its pages and layers' JSON
/// plus each picture's tile hash (which changes whenever its pixels do),
/// without reading the pixel blobs themselves.
fn project_signature(session: &Session) -> Result<String> {
    let project = session.project();
    let mut hasher = Sha256::new();
    hasher.update(b"koharu-bridge-project-v1\n");
    hasher.update(serde_json::to_vec(&project.id())?);
    hasher.update(b"\n");
    hasher.update(serde_json::to_vec(project.meta())?);
    hasher.update(b"\n");
    for page in project.pages() {
        hasher.update(serde_json::to_vec(page)?);
        hasher.update(b"\n");
        for layer in project.layers_of(page.id)? {
            hash_picture(session, layer.id, &mut hasher);
            if let Content::Block(block) = &layer.content {
                hash_picture(session, block.mask.id, &mut hasher);
                hash_picture(session, block.cleanup.id, &mut hasher);
            }
        }
    }
    Ok(hex_lower(&hasher.finalize()))
}

fn hash_picture(session: &Session, id: koharu_scene::LayerId, hasher: &mut Sha256) {
    if let Ok(hash) = session.tiles_hash(id) {
        hasher.update(id.to_string().as_bytes());
        hasher.update(b"=");
        hasher.update(hash.to_string().as_bytes());
        hasher.update(b"\n");
    }
}

fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// A rendered page as an opaque JPEG: flattened over white, as Photoshop's
/// JPEG export does.
fn encode_jpeg(image: RgbaImage, quality: u8) -> Result<Vec<u8>> {
    let (width, height) = image.dimensions();
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    for pixel in image.pixels() {
        let alpha = u32::from(pixel[3]);
        let inverse = 255 - alpha;
        let over_white =
            |channel: u8| ((u32::from(channel) * alpha + 255 * inverse + 127) / 255) as u8;
        rgb.extend_from_slice(&[
            over_white(pixel[0]),
            over_white(pixel[1]),
            over_white(pixel[2]),
        ]);
    }
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality).encode(
        &rgb,
        width,
        height,
        ExtendedColorType::Rgb8,
    )?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use koharu_scene::{Edit, Op};

    #[test]
    fn signature_is_stable_for_the_same_project_and_changes_with_pixels() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("signature.khr");
        let mut session = Session::create(&path, Meta::default()).unwrap();
        session
            .apply(Edit {
                label: "test".into(),
                ops: vec![Op::AddPage {
                    id: Some(koharu_scene::Ref::try_from("$page".to_owned()).unwrap()),
                    index: 0,
                    size: Some(koharu_scene::Size {
                        width: 4,
                        height: 4,
                    }),
                    background: None,
                    region: None,
                    name: None,
                }],
            })
            .unwrap();
        let first = project_signature(&session).unwrap();
        assert_eq!(first, project_signature(&session).unwrap());
        drop(session);

        let session = Session::open(&path, Meta::default()).unwrap();
        assert_eq!(first, project_signature(&session).unwrap());
        let project = session.project();
        let page = project.pages().next().unwrap();
        let page_id = page.id;
        drop(session);

        let mut session = Session::open(&path, Meta::default()).unwrap();
        session
            .apply(Edit {
                label: "paint".into(),
                ops: vec![
                    Op::AddLayer {
                        id: Some(koharu_scene::Ref::try_from("$raster".to_owned()).unwrap()),
                        page: page_id.into(),
                        parent: None,
                        index: 0,
                        layer: Box::new(koharu_scene::NewLayer {
                            name: "raster".into(),
                            visible: true,
                            locked: false,
                            opacity: koharu_scene::Opacity::OPAQUE,
                            blend: None,
                            attributes: koharu_scene::Attributes::new(),
                            content: Content::Raster(koharu_scene::Raster::default()),
                        }),
                    },
                    Op::WritePixels {
                        layer: koharu_scene::Ref::try_from("$raster".to_owned()).unwrap(),
                        rect: koharu_scene::Rect {
                            x: 0,
                            y: 0,
                            width: 1,
                            height: 1,
                        },
                        pixels: vec![255, 0, 0, 255],
                    },
                ],
            })
            .unwrap();
        let second = project_signature(&session).unwrap();
        assert_ne!(first, second, "pixel changes alter the signature");
    }

    #[test]
    fn jpeg_flattens_transparency_over_white() {
        let image = RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 0, 0]));
        let jpeg = encode_jpeg(image, JPEG_QUALITY).unwrap();
        assert_eq!(&jpeg[..2], &[0xff, 0xd8], "JPEG magic");
    }
}
