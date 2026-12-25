//! Composite-node application tests.

use crate::app_state::tests::test_state;
#[test]
fn composite_node_blocks_edit_independently_and_survive_undo() {
    let mut state = test_state();
    let root = state.create_kind_at(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        pg_model::Point2D::from_f64(0., 0.),
    );
    let child = state
        .create_child_node(root, graphite_notes::COMPOSITE_KIND)
        .expect("composite child");
    let node = state.engine.nodes().get(child).unwrap();
    assert_eq!(node.kind, graphite_notes::COMPOSITE_KIND);
    let blocks = graphite_notes::blocks_of(node).unwrap();
    assert_eq!(blocks.blocks.len(), 2);
    let paragraph = blocks.blocks[0].id;
    let formula = blocks.blocks[1].id;

    crate::node_ui::set_cell_text(
        &mut state,
        child,
        crate::node_ui::PARAGRAPH_KEY,
        "勾股定理".into(),
    )
    .unwrap();
    crate::node_ui::set_cell_text(
        &mut state,
        child,
        crate::node_ui::FORMULA_KEY,
        "a^2+b^2=c^2".into(),
    )
    .unwrap();
    let node = state.engine.nodes().get(child).unwrap();
    assert_eq!(
        crate::node_ui::cell_text(node, crate::node_ui::PARAGRAPH_KEY),
        "勾股定理"
    );
    assert_eq!(
        crate::node_ui::cell_text(node, crate::node_ui::FORMULA_KEY),
        "a^2+b^2=c^2"
    );

    assert!(state.undo());
    let node = state.engine.nodes().get(child).unwrap();
    assert_eq!(
        crate::node_ui::cell_text(node, crate::node_ui::PARAGRAPH_KEY),
        "勾股定理"
    );
    assert_eq!(
        crate::node_ui::cell_text(node, crate::node_ui::FORMULA_KEY),
        ""
    );
    assert!(state.redo());
    let node = state.engine.nodes().get(child).unwrap();
    let blocks = graphite_notes::blocks_of(node).unwrap();
    assert_eq!(blocks.block(paragraph).unwrap().text, "勾股定理");
    assert_eq!(blocks.block(formula).unwrap().text, "a^2+b^2=c^2");
}

fn png_image() -> gpui_kit::Image {
    let mut data = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(2, 1)
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, data.into_inner())
}

#[test]
fn media_blocks_survive_project_reload() {
    use graphite_notes::BlockKind;
    use pg_model::Point2D;

    let mut state = test_state();
    state.create_project("媒体块测试").unwrap();
    let root = state.create_kind_at(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        Point2D::ORIGIN,
    );
    let node = state
        .create_child_node(root, graphite_notes::COMPOSITE_KIND)
        .unwrap();
    for (mime, bytes, kind) in [
        ("image/png", b"image".as_slice(), BlockKind::Image),
        ("video/mp4", b"video".as_slice(), BlockKind::Video),
        ("audio/mpeg", b"audio".as_slice(), BlockKind::Audio),
    ] {
        let asset = state.engine.put_asset(mime, bytes);
        let mut blocks =
            graphite_notes::blocks_of(state.engine.nodes().get(node).unwrap()).unwrap();
        match kind {
            BlockKind::Image => {
                blocks.append_image(asset);
            }
            BlockKind::Video => {
                blocks.append_video(asset);
            }
            BlockKind::Audio => {
                blocks.append_audio(asset);
            }
            _ => unreachable!(),
        }
        state.submit_payload(blocks.write_command(&state.engine, node).unwrap());
    }

    state.save();
    state.open_project(state.project_id.unwrap()).unwrap();
    let blocks = graphite_notes::blocks_of(state.engine.nodes().get(node).unwrap()).unwrap();
    let media: Vec<_> = blocks.media().map(|block| block.kind).collect();
    assert_eq!(
        media,
        [BlockKind::Image, BlockKind::Video, BlockKind::Audio]
    );
    for block in blocks.media() {
        let asset = block.asset.as_ref().unwrap();
        assert!(state.engine.assets().get_by_hash(&asset.hash).is_some());
    }
}

#[test]
fn clipboard_image_pastes_into_selected_composite_or_image_node() {
    use graphite_notes::BlockKind;
    use pg_model::{KindId, Point2D};

    let mut state = test_state();
    let composite = state.create_kind_at(
        graphite_notes::COMPOSITE_KIND,
        Point2D::from_f64(100., 100.),
    );
    let plain = state.create_kind_at(
        KindId::from_u128(crate::node_registry::MEDIA_AUDIO),
        Point2D::from_f64(400., 100.),
    );
    let image = png_image();

    assert!(!state.paste_clipboard_image(&image));
    state.selection.select(plain);
    assert!(!state.paste_clipboard_image(&image));
    let picture = state.create_kind_at(
        KindId::from_u128(crate::node_registry::IMAGE),
        Point2D::from_f64(700., 100.),
    );
    state.selection.select(picture);
    assert!(state.paste_clipboard_image(&image));
    let picture_node = state.engine.nodes().get(picture).unwrap();
    let hash = picture_node
        .attributes
        .get("asset_hash")
        .and_then(|value| value.as_str())
        .unwrap();
    assert_eq!(state.engine.assets().get_by_hash(hash), Some(image.bytes()));
    assert!(state.undo());
    assert!(
        state
            .engine
            .nodes()
            .get(picture)
            .unwrap()
            .attributes
            .get("asset_hash")
            .is_none()
    );
    assert!(state.redo());
    state.selection.select(composite);
    assert!(state.paste_clipboard_image(&image));

    let node = state.engine.nodes().get(composite).unwrap();
    let blocks = graphite_notes::blocks_of(node).unwrap();
    assert_eq!(
        blocks.media().map(|block| block.kind).collect::<Vec<_>>(),
        [BlockKind::Image]
    );
}

#[test]
fn code_block_insertion_is_one_undo_step_and_exposed_to_search() {
    use graphite_notes::BlockKind;
    use pg_model::Point2D;

    let mut state = test_state();
    let root = state.create_kind_at(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        Point2D::ORIGIN,
    );
    let node = state
        .create_child_node(root, graphite_notes::COMPOSITE_KIND)
        .unwrap();
    let block = crate::node_ui::insert_code_block(&mut state, node).unwrap();
    let blocks = graphite_notes::blocks_of(state.engine.nodes().get(node).unwrap()).unwrap();
    assert_eq!(
        state.engine.nodes().get(node).unwrap().content.version,
        graphite_notes::NOTE_VERSION
    );
    assert_eq!(
        blocks
            .blocks
            .iter()
            .filter(|b| b.kind == BlockKind::Code)
            .count(),
        1
    );
    assert_eq!(blocks.blocks.len(), 3);
    let source = "fn main() { println!(\"hi\"); }";
    crate::node_ui::set_block_text(&mut state, node, block, source.into()).unwrap();
    let blocks = graphite_notes::blocks_of(state.engine.nodes().get(node).unwrap()).unwrap();
    assert_eq!(blocks.block(block).unwrap().text, source);
    assert!(blocks.searchable_text().contains(source));

    assert!(state.undo());
    let blocks = graphite_notes::blocks_of(state.engine.nodes().get(node).unwrap()).unwrap();
    assert_eq!(blocks.blocks.len(), 3);
    assert_eq!(blocks.block(block).unwrap().text, "");
    assert!(state.undo());
    let blocks = graphite_notes::blocks_of(state.engine.nodes().get(node).unwrap()).unwrap();
    assert_eq!(blocks.blocks.len(), 2);
    assert_eq!(
        state.engine.nodes().get(node).unwrap().content.version,
        graphite_notes::NOTE_VERSION
    );
    assert!(blocks.block(block).is_none());
}

#[test]
fn empty_code_text_is_a_no_op_not_a_ghost_undo_step() {
    use graphite_notes::BlockKind;
    use pg_model::Point2D;

    let mut state = test_state();
    let root = state.create_kind_at(
        pg_model::KindId::from_u128(crate::node_registry::IMAGE),
        Point2D::ORIGIN,
    );
    let node = state
        .create_child_node(root, graphite_notes::COMPOSITE_KIND)
        .unwrap();
    let block = crate::node_ui::insert_code_block(&mut state, node).unwrap();
    let after_insert = state.engine.lamport();
    crate::node_ui::set_block_text(&mut state, node, block, String::new()).unwrap();
    assert_eq!(state.engine.lamport(), after_insert);
    let blocks = graphite_notes::blocks_of(state.engine.nodes().get(node).unwrap()).unwrap();
    assert_eq!(blocks.block(block).unwrap().text, "");

    crate::node_ui::set_block_text(&mut state, node, block, "fn main() {}".into()).unwrap();
    let after_edit = state.engine.lamport();
    assert!(after_edit > after_insert);
    assert!(state.undo());
    let blocks = graphite_notes::blocks_of(state.engine.nodes().get(node).unwrap()).unwrap();
    assert_eq!(blocks.block(block).unwrap().text, "");
    assert_eq!(
        blocks
            .blocks
            .iter()
            .filter(|b| b.kind == BlockKind::Code)
            .count(),
        1
    );
}

#[test]
fn unsupported_media_targets_preserve_contents_and_asset_store() {
    use pg_model::{KindId, Point2D, ResolvedCommand as Cmd};
    let mut state = test_state();
    let image = png_image();
    let unknown = state.create_kind_at(KindId::from_u128(99001), Point2D::ORIGIN);
    let invalid = state.create_kind_at(graphite_notes::COMPOSITE_KIND, Point2D::from_f64(600., 0.));
    for (id, content) in [
        (
            unknown,
            graphite_notes::CompositeBlocks::with_defaults()
                .content()
                .unwrap(),
        ),
        (invalid, pg_model::NodeContent::new(999, vec![255, 0, 99])),
    ] {
        state.submit_payload(Cmd::SetNodeContent {
            id,
            content,
            expected_version: state.engine.version_of(id),
        });
    }
    for id in [unknown, invalid] {
        state.selection.select(id);
        let before = state.engine.to_bytes().unwrap();
        let assets = state.engine.assets().hashes();
        assert!(!state.paste_clipboard_image(&image));
        assert!(crate::node_ui::insert_code_block(&mut state, id).is_none());
        crate::node_ui::set_cell_text(&mut state, id, crate::node_ui::PARAGRAPH_KEY, "写入".into())
            .unwrap();
        assert!(crate::node_ui::read_only(
            &state.engine,
            id,
            state.plugins()
        ));
        assert_eq!(state.engine.assets().hashes(), assets);
        assert_eq!(state.engine.to_bytes().unwrap(), before);
    }
}
