//! Resampling and flipping raster, mask, and block pictures.

mod common;
use common::*;
use koharu_scene::{Axis, Content, Error, LayerId, Op, Offset, Projection, Rect, Session};
use kurbo::{Affine, BezPath, Shape as _};
use serde_json::{Value, json};

fn paint(
    session: &mut Session,
    layer: LayerId,
    rect: Rect,
    pixels: Vec<u8>,
) -> koharu_scene::Result<()> {
    session
        .apply(edit(vec![Op::WritePixels {
            layer: layer.into(),
            rect,
            pixels,
        }]))
        .map(|_| ())
}

fn rect(x: i32, y: i32, width: u32, height: u32) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn transform(
    session: &mut Session,
    layer: LayerId,
    map: Projection,
) -> koharu_scene::Result<()> {
    session
        .apply(edit(vec![Op::TransformLayer {
            layer: layer.into(),
            transform: map,
        }]))
        .map(|_| ())
}

fn flip(session: &mut Session, layer: LayerId, axis: Axis) -> koharu_scene::Result<()> {
    session
        .apply(edit(vec![Op::FlipLayer {
            layer: layer.into(),
            axis,
        }]))
        .map(|_| ())
}

fn offset(session: &Session, layer: LayerId) -> Offset {
    session.tiles(layer, None).expect("tiles").offset
}

fn rgba(session: &Session, layer: LayerId, page: (i32, i32)) -> [u8; 4] {
    let origin = offset(session, layer);
    let data = session
        .pixels(
            layer,
            rect(page.0 - origin.x, page.1 - origin.y, 1, 1),
        )
        .expect("pixels");
    data.try_into().expect("four bytes")
}

fn gray(session: &Session, layer: LayerId, page: (i32, i32)) -> u8 {
    let origin = offset(session, layer);
    session
        .pixels(
            layer,
            rect(page.0 - origin.x, page.1 - origin.y, 1, 1),
        )
        .expect("pixels")[0]
}

fn projection(rows: Vec<[f64; 3]>) -> Projection {
    Projection::try_from(rows).expect("a projection")
}

fn value(session: &Session, id: LayerId) -> Value {
    serde_json::to_value(layer(session, id)).expect("JSON")
}

#[test]
fn a_whole_pixel_translation_keeps_exact_tiles() {
    let (_dir, mut session, page) = session();
    let raster = add(
        &mut session,
        page,
        None,
        json!({"kind": "raster", "offset": {"x": 10, "y": 20}}),
    );
    let pixels = vec![
        255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
    ];
    paint(&mut session, raster, rect(0, 0, 2, 2), pixels).expect("paint");
    let before = session.tiles(raster, None).expect("tiles");
    let before_hash = session.tiles_hash(raster).expect("a hash");

    let map = Projection::from(Affine::translate((5.0, -7.0)));
    transform(&mut session, raster, map).expect("a whole-pixel move");

    let Content::Raster(raster_layer) = layer(&session, raster).content else {
        panic!("not a raster");
    };
    assert_eq!(raster_layer.offset, Offset { x: 15, y: 13 });
    assert_eq!(session.tiles_hash(raster).expect("a hash"), before_hash);
    assert_eq!(
        session.tiles(raster, None).expect("tiles").tiles,
        before.tiles,
        "the fast path touches no tiles"
    );
    assert_eq!(rgba(&session, raster, (15, 13)), [255, 0, 0, 255]);
    assert_eq!(rgba(&session, raster, (16, 14)), [255, 255, 0, 255]);
    assert_eq!(rgba(&session, raster, (14, 13)), [0; 4]);
}

#[test]
fn a_quarter_turn_of_a_raster_is_exact() {
    let (_dir, mut session, page) = session();
    let raster = add(
        &mut session,
        page,
        None,
        json!({"kind": "raster", "offset": {"x": 10, "y": 20}}),
    );
    let red = [255u8, 0, 0, 255];
    let green = [0u8, 255, 0, 255];
    let blue = [0u8, 0, 255, 255];
    let white = [255u8, 255, 255, 255];
    let mut pixels = Vec::new();
    pixels.extend(red);
    pixels.extend(green);
    pixels.extend(blue);
    pixels.extend(white);
    paint(&mut session, raster, rect(0, 0, 2, 2), pixels).expect("paint");

    let center = (11.0, 21.0);
    let turn = Affine::translate(center)
        * Affine::rotate(std::f64::consts::FRAC_PI_2)
        * Affine::translate((-center.0, -center.1));
    transform(&mut session, raster, Projection::from(turn)).expect("a quarter turn");

    assert_eq!(offset(&session, raster), Offset { x: 10, y: 20 });
    assert_eq!(rgba(&session, raster, (10, 20)), blue);
    assert_eq!(rgba(&session, raster, (11, 20)), red);
    assert_eq!(rgba(&session, raster, (10, 21)), white);
    assert_eq!(rgba(&session, raster, (11, 21)), green);
    assert_eq!(rgba(&session, raster, (12, 20)), [0; 4]);
}

#[test]
fn a_scaled_raster_blends_by_bilinear_weights() {
    let (_dir, mut session, page) = session();
    let raster = add(&mut session, page, None, json!({"kind": "raster"}));
    paint(
        &mut session,
        raster,
        rect(0, 0, 2, 2),
        [255u8, 0, 0, 255].repeat(4),
    )
    .expect("paint");
    transform(&mut session, raster, Projection::from(Affine::scale(2.0))).expect("scale");

    assert_eq!(offset(&session, raster), Offset { x: 0, y: 0 });
    let expected = [
        [143u8, 191, 191, 143],
        [191, 255, 255, 191],
        [191, 255, 255, 191],
        [143, 191, 191, 143],
    ];
    for (y, row) in expected.iter().enumerate() {
        for (x, &alpha) in row.iter().enumerate() {
            let pixel = rgba(&session, raster, (x as i32, y as i32));
            assert_eq!(pixel, [255, 0, 0, alpha], "at ({x}, {y})");
        }
    }
    assert_eq!(rgba(&session, raster, (4, 0)), [0; 4]);
}

#[test]
fn a_half_pixel_move_blends_premultiplied_alpha() {
    let (_dir, mut session, page) = session();
    let raster = add(
        &mut session,
        page,
        None,
        json!({"kind": "raster", "offset": {"x": 10, "y": 10}}),
    );
    paint(&mut session, raster, rect(0, 0, 1, 1), vec![255, 0, 0, 255]).expect("paint");
    let map = Projection::from(Affine::translate((0.5, 0.0)));
    transform(&mut session, raster, map).expect("a half-pixel move");

    assert_eq!(offset(&session, raster), Offset { x: 10, y: 10 });
    for x in [10, 11] {
        let pixel = rgba(&session, raster, (x, 10));
        assert!((127..=128).contains(&pixel[3]), "{pixel:?}");
        assert_eq!(&pixel[..3], &[255, 0, 0], "no dark fringe: {pixel:?}");
    }
    assert_eq!(rgba(&session, raster, (12, 10)), [0; 4]);
}

#[test]
fn a_raster_takes_perspective_onto_four_corners() {
    let (_dir, mut session, page) = session();
    let raster = add(&mut session, page, None, json!({"kind": "raster"}));
    let quadrants = [
        [255u8, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 0, 255],
    ];
    let mut pixels = Vec::new();
    for y in 0..8 {
        for x in 0..8 {
            let quadrant = (y / 4) * 2 + (x / 4);
            pixels.extend(quadrants[quadrant]);
        }
    }
    paint(&mut session, raster, rect(0, 0, 8, 8), pixels).expect("paint");

    let source = kurbo::Rect::new(0.0, 0.0, 8.0, 8.0);
    let quad = [
        (0.0, 0.0),
        (32.0, 0.0),
        (24.0, 16.0),
        (8.0, 16.0),
    ]
    .map(kurbo::Point::from);
    let map = Projection::rect_onto(source, quad).expect("a perspective");
    transform(&mut session, raster, map).expect("a perspective");

    assert_eq!(offset(&session, raster), Offset { x: 0, y: 0 });
    let red = rgba(&session, raster, (3, 2));
    assert!(red[0] > 200 && red[1] < 50 && red[2] < 50 && red[3] > 100, "{red:?}");
    let green = rgba(&session, raster, (28, 2));
    assert!(green[1] > 200 && green[0] < 50 && green[2] < 50 && green[3] > 100, "{green:?}");
    let blue = rgba(&session, raster, (12, 14));
    assert!(blue[2] > 200 && blue[0] < 50 && blue[1] < 50 && blue[3] > 100, "{blue:?}");
    let yellow = rgba(&session, raster, (20, 14));
    assert!(yellow[0] > 200 && yellow[1] > 200 && yellow[2] < 50 && yellow[3] > 100, "{yellow:?}");
    assert_eq!(rgba(&session, raster, (2, 14)), [0; 4], "outside the quad");
    assert_eq!(rgba(&session, raster, (30, 14)), [0; 4], "outside the quad");
}

#[test]
fn a_warp_that_folds_or_blows_up_changes_nothing() {
    let (_dir, mut session, page) = session();
    let raster = add(&mut session, page, None, json!({"kind": "raster"}));
    paint(&mut session, raster, rect(0, 0, 4, 4), vec![255u8; 4 * 4 * 4]).expect("paint");
    let before = session.project();
    let before_hash = session.tiles_hash(raster).expect("a hash");
    let revision = session.revision();

    // A huge, nearly-parallel map makes the corner cross products overflow.
    let big = 1e154;
    let after = [
        (
            projection(vec![
                [1.0, 0.0, 0.0],
                [1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0],
            ]),
            "no inverse",
        ),
        (
            projection(vec![
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [-1.0, 0.0, 1.0],
            ]),
            "horizon",
        ),
        (
            projection(vec![
                [big, big, 0.0],
                [big, 1.5 * big, 0.0],
                [0.0, 0.0, 1.0],
            ]),
            "folds",
        ),
        (Projection::from(Affine::scale(10_000.0)), "resizes"),
        (Projection::from(Affine::scale(5_000.0)), "pixels"),
    ];
    for (map, reason) in after {
        let error = transform(&mut session, raster, map).expect_err(reason);
        let Error::Invalid { reason: why, .. } = &error else {
            panic!("not invalid: {error}");
        };
        assert!(why.contains(reason), "{reason}: {why}");
        assert_eq!(session.project(), before);
        assert_eq!(session.tiles_hash(raster).expect("a hash"), before_hash);
        assert_eq!(session.revision(), revision);
    }
}

#[test]
fn a_flipped_raster_keeps_its_bounds_and_mirrors_pixels() {
    let (_dir, mut session, page) = session();
    let raster = add(
        &mut session,
        page,
        None,
        json!({"kind": "raster", "offset": {"x": 10, "y": 10}}),
    );
    let old: Vec<[u8; 4]> = vec![
        [255, 0, 0, 255],
        [0, 0, 0, 0],
        [0, 255, 0, 128],
        [0, 0, 255, 255],
        [255, 255, 0, 255],
        [255, 0, 255, 64],
        [255, 0, 0, 128],
        [0, 255, 0, 255],
        [0, 0, 0, 0],
        [0, 255, 255, 255],
        [128, 128, 128, 255],
        [255, 128, 0, 255],
        [0, 0, 0, 0],
        [255, 255, 255, 255],
        [0, 0, 255, 128],
    ];
    paint(
        &mut session,
        raster,
        rect(0, 0, 3, 5),
        old.iter().flatten().copied().collect(),
    )
    .expect("paint");
    let before_hash = session.tiles_hash(raster).expect("a hash");

    flip(&mut session, raster, Axis::Horizontal).expect("a flip");
    assert_eq!(offset(&session, raster), Offset { x: 10, y: 10 });
    for y in 0..5 {
        for x in 0..3 {
            let expected = old[y * 3 + (2 - x)];
            assert_eq!(
                rgba(&session, raster, (10 + x as i32, 10 + y as i32)),
                expected,
                "at ({x}, {y})"
            );
        }
    }
    assert_eq!(rgba(&session, raster, (13, 10)), [0; 4]);
    let flipped_hash = session.tiles_hash(raster).expect("a hash");
    assert_ne!(flipped_hash, before_hash);

    session.undo().expect("undo").expect("a step");
    assert_eq!(offset(&session, raster), Offset { x: 10, y: 10 });
    assert_eq!(session.tiles_hash(raster).expect("a hash"), before_hash);
    session.redo().expect("redo").expect("a step");
    assert_eq!(session.tiles_hash(raster).expect("a hash"), flipped_hash);
    assert_eq!(
        rgba(&session, raster, (10, 10)),
        old[2],
        "redo mirrors the pixels again"
    );
}

#[test]
fn a_mask_and_a_cleanup_resample_under_their_own_ids() {
    let (_dir, mut session, page) = session();
    let block = add(&mut session, page, None, block(0.0));
    let (mask, cleanup) = parts(&session, block);
    paint(
        &mut session,
        cleanup,
        rect(1, 1, 2, 2),
        vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255],
    )
    .expect("cleanup");
    paint(&mut session, mask, rect(4, 1, 2, 2), vec![10, 20, 30, 40]).expect("mask");

    flip(&mut session, block, Axis::Horizontal).expect("flip block");
    assert_block_flip(&session, block, mask, cleanup);

    let mask_tiles = session.tiles(mask, None).expect("tiles");
    let block_after = layer(&session, block);
    let Content::Block(block_value) = &block_after.content else {
        panic!("not a block");
    };
    let transform_before = block_value.source.transform;
    flip(&mut session, cleanup, Axis::Horizontal).expect("flip cleanup alone");
    assert_eq!(session.tiles(mask, None).expect("tiles"), mask_tiles);
    let Content::Block(block_value) = &layer(&session, block).content else {
        panic!("not a block");
    };
    assert_eq!(block_value.source.transform, transform_before);
    assert_eq!(rgba(&session, cleanup, (7, 1)), [255, 0, 0, 255]);
    assert_eq!(rgba(&session, cleanup, (8, 1)), [0, 255, 0, 255]);
    assert_eq!(rgba(&session, cleanup, (7, 2)), [0, 0, 255, 255]);
    assert_eq!(rgba(&session, cleanup, (8, 2)), [255, 255, 255, 255]);
}

fn assert_block_flip(session: &Session, block: LayerId, mask: LayerId, cleanup: LayerId) {
    assert_eq!(
        value(session, block)["source"]["transform"],
        json!([[-1.0, 0.0, 10.0], [0.0, 1.0, 0.0]])
    );
    assert_eq!(offset(session, cleanup), Offset { x: 7, y: 1 });
    assert_eq!(rgba(session, cleanup, (7, 1)), [0, 255, 0, 255]);
    assert_eq!(rgba(session, cleanup, (8, 1)), [255, 0, 0, 255]);
    assert_eq!(rgba(session, cleanup, (7, 2)), [255, 255, 255, 255]);
    assert_eq!(rgba(session, cleanup, (8, 2)), [0, 0, 255, 255]);
    assert_eq!(gray(session, mask, (4, 1)), 20);
    assert_eq!(gray(session, mask, (5, 1)), 10);
    assert_eq!(gray(session, mask, (4, 2)), 40);
    assert_eq!(gray(session, mask, (5, 2)), 30);
}

#[test]
fn a_raster_with_a_mask_moves_its_mask_when_resampled() {
    let (_dir, mut session, page) = session();
    let raster = add(
        &mut session,
        page,
        None,
        json!({"kind": "raster", "offset": {"x": 10, "y": 10}}),
    );
    let mask = add(
        &mut session,
        page,
        Some(raster),
        json!({"kind": "mask", "offset": {"x": 10, "y": 10}}),
    );
    paint(
        &mut session,
        raster,
        rect(1, 1, 2, 2),
        vec![255u8; 4 * 2 * 2],
    )
    .expect("raster");
    paint(&mut session, mask, rect(2, 2, 1, 1), vec![255]).expect("mask");

    let center = (12.0, 12.0);
    let turn = Affine::translate(center)
        * Affine::rotate(std::f64::consts::FRAC_PI_2)
        * Affine::translate((-center.0, -center.1));
    transform(&mut session, raster, Projection::from(turn)).expect("turn");

    assert_eq!(offset(&session, raster), Offset { x: 11, y: 11 });
    assert_eq!(offset(&session, mask), Offset { x: 11, y: 12 });
    assert_eq!(gray(&session, mask, (11, 12)), 255);
    assert_eq!(gray(&session, mask, (12, 12)), 0);
}

fn path_bounds(value: &serde_json::Value) -> kurbo::Rect {
    BezPath::from_svg(value.as_str().expect("a path"))
        .expect("a path")
        .bounding_box()
}

#[test]
fn flip_mirrors_each_kind_about_its_bounds() {
    let (_dir, mut session, page) = session();
    let mut png = Vec::new();
    image::RgbaImage::from_pixel(10, 10, image::Rgba([0, 255, 0, 255]))
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .expect("a PNG");
    let hash = koharu_scene::Hash::of(&png).to_string();
    apply(&mut session, vec![json!({"op": "add_file", "bytes": png})]).expect("a file");
    let image = add(
        &mut session,
        page,
        None,
        json!({"kind": "image", "file": hash, "transform": [[1.0, 0.0, 20.0], [0.0, 1.0, 10.0]]}),
    );
    let text = add(
        &mut session,
        page,
        None,
        json!({"kind": "text", "content": "Hi",
            "frame": {"box": {"bounds": {"x": 2.0, "y": 3.0, "width": 10.0, "height": 8.0}}},
            "transform": [[1.0, 0.0, 30.0], [0.0, 1.0, 10.0]]}),
    );
    let shape = add(
        &mut session,
        page,
        None,
        json!({"kind": "shape", "path": "M2 4 L12 4 L12 8 L2 8 Z"}),
    );
    let panel = add(
        &mut session,
        page,
        None,
        json!({"kind": "panel", "outline": "M0 0 L30 0 L30 30 L0 30 Z"}),
    );
    let child = add(
        &mut session,
        page,
        Some(panel),
        json!({"kind": "shape", "path": "M2 4 h4 v4 h-4 Z"}),
    );
    let balloon = add(
        &mut session,
        page,
        None,
        json!({"kind": "balloon", "outline": "M40 40 L50 40 L50 50 L40 50 Z"}),
    );
    let group = add(&mut session, page, None, json!({"kind": "group"}));
    let left = add(
        &mut session,
        page,
        Some(group),
        json!({"kind": "shape", "path": "M5 10 h3 v3 h-3 Z"}),
    );
    let right = add(
        &mut session,
        page,
        Some(group),
        json!({"kind": "shape", "path": "M20 14 h4 v4 h-4 Z"}),
    );

    flip(&mut session, image, Axis::Horizontal).expect("flip image");
    flip(&mut session, text, Axis::Vertical).expect("flip text");
    flip(&mut session, shape, Axis::Horizontal).expect("flip shape");
    flip(&mut session, panel, Axis::Horizontal).expect("flip panel");
    flip(&mut session, balloon, Axis::Vertical).expect("flip balloon");
    flip(&mut session, group, Axis::Horizontal).expect("flip group");

    assert_eq!(
        value(&session, image)["transform"],
        json!([[-1.0, 0.0, 30.0], [0.0, 1.0, 10.0]])
    );
    assert_eq!(
        value(&session, text)["transform"],
        json!([[1.0, 0.0, 30.0], [0.0, -1.0, 24.0]])
    );
    let shape_before = kurbo::Rect::new(2.0, 4.0, 12.0, 8.0);
    let shape_now = path_bounds(&value(&session, shape)["path"]);
    assert!((shape_now.x0 - shape_before.x0).abs() < 1e-6);
    assert!((shape_now.x1 - shape_before.x1).abs() < 1e-6);
    assert!((shape_now.y0 - shape_before.y0).abs() < 1e-6);
    assert!((shape_now.y1 - shape_before.y1).abs() < 1e-6);
    let panel_before = path_bounds(&value(&session, panel)["outline"]);
    let panel_now = path_bounds(&value(&session, panel)["outline"]);
    for (a, b) in [
        (panel_before.x0, panel_now.x0),
        (panel_before.x1, panel_now.x1),
        (panel_before.y0, panel_now.y0),
        (panel_before.y1, panel_now.y1),
    ] {
        assert!((a - b).abs() < 1e-6);
    }
    let child_now = path_bounds(&value(&session, child)["path"]);
    assert!((child_now.x0 - 24.0).abs() < 1e-6, "{child_now:?}");
    let balloon_now = path_bounds(&value(&session, balloon)["outline"]);
    assert!((balloon_now.y0 - 40.0).abs() < 1e-6, "{balloon_now:?}");
    assert!((balloon_now.y1 - 50.0).abs() < 1e-6, "{balloon_now:?}");
    let left_now = path_bounds(&value(&session, left)["path"]);
    let right_now = path_bounds(&value(&session, right)["path"]);
    assert!((left_now.x0 - 21.0).abs() < 1e-6, "{left_now:?}");
    assert!((right_now.x0 - 5.0).abs() < 1e-6, "{right_now:?}");
}
