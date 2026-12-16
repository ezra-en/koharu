//! The text tool's draft: point text at a click, box text over a drag,
//! which typing then fills. The text block tool drags a box with it too.

use koharu_scene::{
    Attributes, Blend, Block, Bounds, Content, Direction, Edit, Frame, LanguageIdentifier, Layer,
    LayerId, LayerKind, Mask, NewLayer, Op, Opacity, Raster, Ref, RichText, Role, Text, TextStyle,
    Uuid,
};
use kurbo::{Affine, Point, Rect, Shape as _};

use super::transform::snapped;
use crate::{Effect, draw::overlay::Overlay, gesture::Context, view::Sample};

/// A drag shorter than this on both sides, in device-independent pixels, is a
/// click, which makes point text, as the editor's was.
const CLICK: f64 = 4.0;

/// A text frame being dragged out, in page points, its corners on the grid
/// while it snaps.
pub(crate) struct Draft {
    start: Point,
    current: Point,
}

impl Draft {
    pub fn new(cx: &Context, sample: Sample) -> Self {
        let start = snapped(cx, &sample);
        Self {
            start,
            current: start,
        }
    }

    pub fn rect(&self) -> Rect {
        Rect::from_points(self.start, self.current)
    }

    pub fn moved(&mut self, cx: &Context, samples: &[Sample]) {
        if let Some(last) = samples.last() {
            self.current = snapped(cx, last);
        }
    }

    /// Whether the drag was a click.
    pub fn clicked(&self, cx: &Context) -> bool {
        let (rect, click) = (self.rect(), cx.view.page_length(CLICK));
        rect.width() < click && rect.height() < click
    }

    /// The new text where the drag went: point text at a click, box text
    /// over a drag, empty, for typing to fill and add.
    pub fn text(&self, cx: &Context) -> Text {
        let rect = self.rect();
        let (origin, frame) = match self.clicked(cx) {
            true => (self.start, Frame::Point),
            false => (
                rect.origin(),
                Frame::Box {
                    bounds: Bounds {
                        x: 0.0,
                        y: 0.0,
                        width: rect.width(),
                        height: rect.height(),
                    },
                    fit: Default::default(),
                    anchor: Default::default(),
                },
            ),
        };
        Text {
            content: RichText::default(),
            style: TextStyle::default(),
            frame,
            direction: Default::default(),
            language: LanguageIdentifier::UNKNOWN,
            transform: Affine::translate(origin.to_vec2()).into(),
        }
    }

    pub fn preview(&self, overlay: &mut Overlay) {
        overlay.dashed(self.rect());
    }
}

/// The edit adding an empty text block over `rect` on the shown page, in the
/// balloon or panel under its middle, else at the top of the page, with a
/// mask that covers it; and the selection of the block.
pub(crate) fn block(cx: &Context, rect: koharu_scene::Rect) -> anyhow::Result<Vec<Effect>> {
    let page = cx.snapshot.page();
    let middle = Point::new(
        f64::from(rect.x) + f64::from(rect.width) / 2.0,
        f64::from(rect.y) + f64::from(rect.height) / 2.0,
    );
    let holder = [LayerKind::Balloon, LayerKind::Panel]
        .into_iter()
        .find_map(|kind| under(&page.layers, kind, middle, cx));
    let source = Text {
        frame: Frame::Box {
            bounds: Bounds {
                x: f64::from(rect.x),
                y: f64::from(rect.y),
                width: f64::from(rect.width),
                height: f64::from(rect.height),
            },
            fit: Default::default(),
            anchor: Default::default(),
        },
        direction: match rect.height > rect.width {
            true => Direction::Vertical,
            false => Direction::Horizontal,
        },
        ..Text::default()
    };
    let block = Content::Block(Box::new(Block {
        role: Role::Text,
        source,
        translation: None,
        mask: part(Mask::default()),
        cleanup: part(Raster::default()),
    }));
    let id = LayerId(Uuid::now_v7());
    let ops = vec![
        Op::AddLayer {
            id: Some(Ref::from(id)),
            page: Ref::from(page.id),
            parent: holder.map(|holder| Ref::from(holder.id)),
            index: holder.map_or(page.layers.len(), |holder| holder.children.len()),
            layer: Box::new(NewLayer {
                name: String::new(),
                visible: true,
                locked: false,
                opacity: Opacity::OPAQUE,
                blend: None,
                attributes: Attributes::new(),
                content: block,
            }),
        },
        Op::WritePixels {
            layer: Ref::try_from(format!("${}.mask", id.0)).map_err(anyhow::Error::msg)?,
            rect,
            pixels: vec![255; rect.width as usize * rect.height as usize],
        },
    ];
    Ok(vec![
        Effect::Edit(Edit {
            label: "add_block".to_owned(),
            ops,
        }),
        Effect::Selection(vec![id]),
    ])
}

/// The topmost unlocked layer of `kind` whose outline holds `at`.
fn under<'a>(layers: &'a [Layer], kind: LayerKind, at: Point, cx: &Context) -> Option<&'a Layer> {
    layers
        .iter()
        .rev()
        .filter(|layer| !layer.locked)
        .find_map(|layer| {
            under(&layer.children, kind, at, cx).or_else(|| {
                let holds = layer.kind() == kind
                    && cx
                        .snapshot
                        .outline(layer.id)
                        .is_some_and(|path| path.contains(at));
                holds.then_some(layer)
            })
        })
}

/// A block's part as a new block gets it: visible, opaque, and empty.
fn part<C: Default>(content: C) -> Layer<C> {
    Layer {
        id: LayerId(Uuid::now_v7()),
        name: String::new(),
        visible: true,
        locked: false,
        opacity: Opacity::OPAQUE,
        blend: Blend::Normal,
        attributes: Attributes::new(),
        content,
        children: Vec::new(),
    }
}
