//! Composite-node application tests.

use crate::app_state::tests::test_state;
#[test]
fn composite_node_blocks_edit_independently_and_survive_undo() {
    let mut state = test_state();
    let root = state.create_kind_at(
        pg_model::KindId::from_u128(crate::node_registry::RECT),
        pg_model::Point2D::from_f64(0., 0.),
    );
    let child = state
        .create_child_node(root, pg_model::COMPOSITE_KIND)
        .expect("composite child");
    let node = state.document.nodes().get(child).unwrap();
    assert_eq!(node.kind, pg_model::COMPOSITE_KIND);
    let blocks = pg_model::CompositeBlocks::from_attributes(&node.attributes).unwrap();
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
    let node = state.document.nodes().get(child).unwrap();
    assert_eq!(
        crate::node_ui::cell_text(node, crate::node_ui::PARAGRAPH_KEY),
        "勾股定理"
    );
    assert_eq!(
        crate::node_ui::cell_text(node, crate::node_ui::FORMULA_KEY),
        "a^2+b^2=c^2"
    );

    assert!(state.undo());
    let node = state.document.nodes().get(child).unwrap();
    assert_eq!(
        crate::node_ui::cell_text(node, crate::node_ui::PARAGRAPH_KEY),
        "勾股定理"
    );
    assert_eq!(
        crate::node_ui::cell_text(node, crate::node_ui::FORMULA_KEY),
        ""
    );
    assert!(state.redo());
    let node = state.document.nodes().get(child).unwrap();
    let blocks = pg_model::CompositeBlocks::from_attributes(&node.attributes).unwrap();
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
fn clipboard_image_pastes_into_selected_composite_only() {
    use pg_model::{BlockKind, KindId, Point2D};

    let mut state = test_state();
    let composite = state.create_kind_at(pg_model::COMPOSITE_KIND, Point2D::from_f64(100., 100.));
    let plain = state.create_kind_at(
        KindId::from_u128(crate::node_registry::RECT),
        Point2D::from_f64(400., 100.),
    );
    let image = png_image();

    assert!(!state.paste_clipboard_image(&image));
    state.selection.select(plain);
    assert!(!state.paste_clipboard_image(&image));
    state.selection.select(composite);
    assert!(state.paste_clipboard_image(&image));

    let node = state.document.nodes().get(composite).unwrap();
    let blocks = pg_model::blocks_of(node).unwrap();
    assert_eq!(
        blocks.media().map(|block| block.kind).collect::<Vec<_>>(),
        [BlockKind::Image]
    );
}
