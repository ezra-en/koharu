//! Mirroring a layer about its own bounds: transforms and paths mirrored in
//! place, pixel pictures resampled, containers carrying everything inside
//! them with one map.

use kurbo::{Affine, BezPath, Rect as KurboRect, Shape as _};

use super::{Place, Run};
use crate::{
    Axis, Content, Error, Frame, Layer, LayerId, Path, Projection, Ref, Result, Text, raster,
};

impl Run<'_, '_> {
    pub(super) fn flip_layer(&mut self, op: usize, layer: &Ref, axis: Axis) -> Result<()> {
        let id = LayerId(self.resolve(layer)?);
        let picture = self.project.picture(id);
        let holder = picture.as_ref().map_or(id, |picture| picture.holder);
        let (page, path) = self
            .project
            .place(holder)
            .ok_or_else(|| Error::NotFound(format!("layer {id}")))?;
        let place = Place {
            id: holder,
            page,
            path,
        };
        if picture.is_some_and(|picture| picture.locked) {
            return Err(Error::Locked { op, layer: id });
        }
        self.unlocked(op, holder)?;
        let bounds = if picture.is_some() {
            self.picture_bounds(id)?
        } else {
            self.page_bounds(op, self.get(&place))?
        };
        let Some(bounds) = bounds else {
            return Ok(());
        };
        let affine = flip_about(bounds, axis);
        let map = Projection::from(affine);
        let old = self.get(&place).clone();
        let mut layer = old.clone();
        if picture.is_some() && holder != id {
            // A block's clean-up or mask addressed on its own flips alone.
            let Some(offset) = self.resample_picture(op, id, map)? else {
                return Ok(());
            };
            match &mut layer.content {
                Content::Block(block) if block.mask.id == id => block.mask.content.offset = offset,
                Content::Block(block) if block.cleanup.id == id => {
                    block.cleanup.content.offset = offset;
                }
                _ => unreachable!("a block part belongs to its block"),
            }
        } else {
            self.flip_content(op, &mut layer, affine, map)?;
        }
        if layer == old {
            return Ok(());
        }
        Self::settle(op, &mut layer)?;
        *self
            .project
            .pages
            .get_mut(&place.page)
            .expect("an op's page exists")
            .at_mut(&place.path) = layer;
        Ok(())
    }

    /// The page bounds of a picture's painted pixels.
    fn picture_bounds(&self, id: LayerId) -> Result<Option<KurboRect>> {
        let Some(picture) = self.project.picture(id) else {
            return Ok(None);
        };
        let tiles = self.picture_tiles(id, picture.format, picture.offset)?;
        Ok(raster::painted(&tiles.tiles, picture.format).map(|rect| {
            let x0 = f64::from(picture.offset.x) + f64::from(rect.x);
            let y0 = f64::from(picture.offset.y) + f64::from(rect.y);
            KurboRect::new(
                x0,
                y0,
                x0 + f64::from(rect.width),
                y0 + f64::from(rect.height),
            )
        }))
    }

    /// The tight drawn bounds of `layer` on the page, or `None` when it paints
    /// and holds nothing.
    fn page_bounds(&self, op: usize, layer: &Layer) -> Result<Option<KurboRect>> {
        let mut bounds = match &layer.content {
            Content::Image(image) => {
                let size = self.image_size(op, &image.file)?;
                Projection::from(image.transform).map_rect(KurboRect::new(
                    0.0,
                    0.0,
                    f64::from(size.width),
                    f64::from(size.height),
                ))
            }
            Content::Text(text) => text_bounds(text),
            Content::Block(block) => {
                let text = block.translation.as_ref().unwrap_or(&block.source);
                let bounds = text_bounds(text);
                let zero_area = bounds.is_none_or(|rect| rect.width() <= 0.0 || rect.height() <= 0.0);
                match (zero_area, self.picture_bounds(block.cleanup.id)?) {
                    (true, Some(cleanup)) => Some(cleanup),
                    _ => bounds,
                }
            }
            Content::Shape(shape) => Some(BezPath::from(&shape.path).bounding_box()),
            Content::Panel(panel) => Some(BezPath::from(&panel.outline).bounding_box()),
            Content::Balloon(balloon) => Some(BezPath::from(&balloon.outline).bounding_box()),
            Content::Raster(_) | Content::Mask(_) => self.picture_bounds(layer.id)?,
            Content::Group(_) => None,
        };
        if matches!(
            layer.content,
            Content::Panel(_) | Content::Balloon(_) | Content::Group(_)
        ) {
            for child in &layer.children {
                if let Some(child) = self.page_bounds(op, child)? {
                    bounds = Some(match bounds {
                        Some(all) => all.union(child),
                        None => child,
                    });
                }
            }
        }
        Ok(bounds)
    }

    /// Mirrors `layer` and everything inside it through the page-space `map`,
    /// resampling every picture along the way.
    fn flip_content(
        &mut self,
        op: usize,
        layer: &mut Layer,
        affine: Affine,
        map: Projection,
    ) -> Result<()> {
        let id = layer.id;
        match &mut layer.content {
            Content::Text(text) => {
                text.transform = (map * text.transform)
                    .checked()
                    .map_err(|error| Error::invalid(op, error))?;
            }
            Content::Image(image) => {
                image.transform = (affine * Affine::from(image.transform)).into();
            }
            Content::Shape(shape) => shape.path = mapped(&shape.path, affine),
            Content::Panel(panel) => panel.outline = mapped(&panel.outline, affine),
            Content::Balloon(balloon) => balloon.outline = mapped(&balloon.outline, affine),
            Content::Raster(raster) => {
                if let Some(offset) = self.resample_picture(op, id, map)? {
                    raster.offset = offset;
                }
            }
            Content::Mask(mask) => {
                if let Some(offset) = self.resample_picture(op, id, map)? {
                    mask.offset = offset;
                }
            }
            Content::Block(block) => {
                let text = block.translation.as_mut().unwrap_or(&mut block.source);
                text.transform = (map * text.transform)
                    .checked()
                    .map_err(|error| Error::invalid(op, error))?;
                let cleanup = block.cleanup.id;
                if let Some(offset) = self.resample_picture(op, cleanup, map)? {
                    block.cleanup.content.offset = offset;
                }
                let mask = block.mask.id;
                if let Some(offset) = self.resample_picture(op, mask, map)? {
                    block.mask.content.offset = offset;
                }
            }
            Content::Group(_) => {}
        }
        for child in &mut layer.children {
            self.flip_content(op, child, affine, map)?;
        }
        Ok(())
    }
}

/// The map that mirrors about `bounds.centre()` along `axis`.
fn flip_about(bounds: KurboRect, axis: Axis) -> Affine {
    let center = bounds.center();
    let (sx, sy) = match axis {
        Axis::Horizontal => (-1.0, 1.0),
        Axis::Vertical => (1.0, -1.0),
    };
    // Mirror about `center`: translation on the flipped axis is `2c = x0 + x1`.
    Affine::translate(center.to_vec2())
        * Affine::scale_non_uniform(sx, sy)
        * Affine::translate(-center.to_vec2())
}

/// `text`'s frame's bounds on the page; point text is its anchor.
fn text_bounds(text: &Text) -> Option<KurboRect> {
    let local = match &text.frame {
        Frame::Point => KurboRect::ZERO,
        Frame::Box { bounds, .. } => KurboRect::from(*bounds),
        Frame::Path { path, .. } => BezPath::from(path).bounding_box(),
    };
    text.transform
        .map_rect(local)
        .or_else(|| {
            text.transform
                .map(kurbo::Point::ZERO)
                .map(|point| KurboRect::from_points(point, point))
        })
}

fn mapped(path: &Path, affine: Affine) -> Path {
    let mut outline = BezPath::from(path);
    outline.apply_affine(affine);
    Path::try_from(outline.to_svg()).expect("kurbo writes path data it reads")
}
