use super::Results;
use crate::{
    app_state::{AppState, tests::test_state},
    canvas_view::canvas_layout,
    node_registry::{COMPOSITE, IMAGE, SIMPLE_NOTE},
};
use pg_model::{
    AttrValue, AttributeTarget, Document, Fixed, KindId, NodeFlags, NodeId, Point2D,
    ResolvedCommand,
};
use std::sync::Arc;

fn add(s: &mut AppState, kind: u128, x: f64) -> NodeId {
    s.create_kind_at(KindId::from_u128(kind), Point2D::from_f64(x, 100.))
}

fn attr(s: &mut AppState, id: NodeId, key: &str, text: &str) {
    s.submit_payload(ResolvedCommand::SetAttribute {
        target: AttributeTarget::Node(id),
        key: key.into(),
        value: AttrValue::Str(text.into()),
    });
}

fn flag(s: &mut AppState, id: NodeId, flag: NodeFlags) {
    s.submit_payload(ResolvedCommand::SetNodeFlags {
        id,
        flags: flag.bits(),
        enabled: true,
    });
}

fn layout(s: &AppState) -> Arc<Document> {
    Arc::new(canvas_layout(s, |_, _| (420., 18.)))
}

#[test]
fn searches_live_text_names_types_and_editable_fields_once_per_node() {
    let mut s = test_state();
    let a = add(&mut s, COMPOSITE, 0.);
    attr(&mut s, a, "label", "obsolete");
    attr(&mut s, a, "name", "Résumé");
    s.set_node_text(a, "第一行\n本周计划：Rust 语言");
    let b = add(&mut s, IMAGE, 600.);
    attr(&mut s, b, "label", "旧标签");
    let note = add(&mut s, COMPOSITE, 1200.);
    crate::node_ui::set_cell_text(&mut s, note, "note.title", "本周计划".into()).unwrap();
    crate::node_ui::set_cell_text(&mut s, note, "note.body", "本周计划正文".into()).unwrap();
    attr(&mut s, note, "asset_hash", "internal-metadata");

    let doc = layout(&s);
    let mut results = Results::default();
    let mut search = |q: &str| {
        results.search(q, &doc, s.plugins());
        (0..results.len())
            .map(|i| results.get(i).unwrap().id)
            .collect::<Vec<_>>()
    };
    assert_eq!(search("本周计划"), [a, note]);
    assert_eq!(search("   RUST 语言  "), [a]);
    assert_eq!(search("résumé"), [a]);
    assert_eq!(search("旧标签"), [b]);
    assert_eq!(search("PICTURE"), [b]);
    assert_eq!(search("NOTE"), [a, note]);
    assert_eq!(search("MEMO"), [a, note]);
    assert_eq!(search("VIDEO"), []);
    for query in ["obsolete", "internal-metadata", "输入笔记内容", "   ", ""] {
        assert!(search(query).is_empty());
    }
    results.search("rust", &doc, s.plugins());
    assert_eq!(
        results.get(0).unwrap().preview("rust"),
        "本周计划：Rust 语言"
    );
}

#[test]
fn skips_invisible_nodes_but_includes_locked_and_offscreen_nodes_in_draw_order() {
    let mut s = test_state();
    let a = add(&mut s, IMAGE, -5000.);
    let b = add(&mut s, IMAGE, 0.);
    let c = add(&mut s, IMAGE, 5000.);
    flag(&mut s, a, NodeFlags::LOCKED);
    flag(&mut s, b, NodeFlags::HIDDEN);

    let doc = layout(&s);
    let mut results = Results::default();
    results.search("image", &doc, s.plugins());
    assert_eq!(results.len(), 2);
    assert_eq!(results.get(0).unwrap().id, a);
    assert_eq!(results.get(1).unwrap().id, c);
    results.step(false);
    assert_eq!(results.current, 1);
    results.step(true);
    assert_eq!(results.current, 0);
    results.step(true);
    results.search("图片", &doc, s.plugins());
    assert_eq!(results.current, 0);
    results.search("nothing", &doc, s.plugins());
    results.step(false);
    results.step(true);
    assert!(results.get(results.current).is_none());
}

#[test]
fn existing_search_and_stale_location_follow_branch_folding() {
    let mut s = test_state();
    let root = add(&mut s, IMAGE, 0.);
    let child = s.create_child_node(root, KindId::from_u128(IMAGE)).unwrap();
    s.set_node_text(root, "project root");
    s.set_node_text(child, "project details");
    let mut results = Results::default();
    results.search("project", &layout(&s), s.plugins());
    let index = results.position(child).unwrap();
    flag(&mut s, root, crate::mindmap::BRANCH_COLLAPSED);
    s.selection.select(root);
    let center = s.camera.center;
    results.get(index).unwrap().locate(&mut s);
    assert_eq!(s.camera.center, center);
    assert_eq!(s.selection.anchor(), Some(root));
    results.refresh(&layout(&s), s.plugins());
    assert_eq!(results.len(), 1);
    assert_eq!(results.get(0).unwrap().id, root);
    assert!(s.undo());
    results.refresh(&layout(&s), s.plugins());
    assert!(results.position(child).is_some());
}

#[test]
fn locating_grouped_auto_text_uses_rendered_world_bounds_and_only_changes_view_state() {
    let mut s = test_state();
    let a = add(&mut s, COMPOSITE, 8000.);
    let b = add(&mut s, IMAGE, 9000.);
    s.set_node_text(a, "命中");
    s.selection.set([a, b]);
    s.run_action(pg_interaction::action_names::GROUP);
    assert!(pg_model::is_group_id(
        &s.engine,
        s.selection.anchor().unwrap()
    ));
    s.wiring.selected = Some(pg_model::EdgeId::new());
    s.camera.set_scale(Fixed::from_f64(2.));
    s.dirty = false;
    let before = s.engine.document().clone();
    let scale = s.camera.scale;
    let doc = layout(&s);
    let expected = doc.spatial().bounds_of(a).unwrap().rect.center();
    let mut results = Results::default();
    results.search("命中", &doc, s.plugins());
    results.get(0).unwrap().locate(&mut s);
    assert_eq!(s.camera.center, expected);
    assert_eq!(s.camera.scale, scale);
    assert_eq!(s.selection.to_vec(), [a]);
    assert_eq!(s.wiring.selected, None);
    assert_eq!(s.engine.document(), &before);
    assert!(!s.dirty);
}

#[test]
fn cached_results_follow_visibility_undo_and_canvas_changes() {
    let mut s = test_state();
    let a = add(&mut s, IMAGE, 0.);
    let b = add(&mut s, IMAGE, 300.);
    let mut results = Results::default();
    results.search("image", &layout(&s), s.plugins());
    results.step(true);
    flag(&mut s, a, NodeFlags::HIDDEN);
    results.refresh(&layout(&s), s.plugins());
    assert_eq!(results.len(), 1);
    assert_eq!(results.get(results.current).unwrap().id, b);
    assert!(s.undo());
    results.refresh(&layout(&s), s.plugins());
    assert_eq!(results.len(), 2);
    assert_eq!(results.get(results.current).unwrap().id, b);
    s.new_tab();
    results.refresh(&layout(&s), s.plugins());
    assert_eq!(results.len(), 0);
}

#[test]
fn searches_composite_block_text_and_formula_source() {
    let mut s = test_state();
    let node = s.create_kind_at(graphite_notes::COMPOSITE_KIND, Point2D::from_f64(0., 100.));
    crate::node_ui::set_cell_text(
        &mut s,
        node,
        crate::node_ui::PARAGRAPH_KEY,
        "面积公式".into(),
    )
    .unwrap();
    crate::node_ui::set_cell_text(
        &mut s,
        node,
        crate::node_ui::FORMULA_KEY,
        "\\frac{1}{2}bh".into(),
    )
    .unwrap();

    let doc = layout(&s);
    let mut results = Results::default();
    results.search("面积公式", &doc, s.plugins());
    assert_eq!(results.len(), 1);
    assert_eq!(results.get(0).unwrap().id, node);
    results.search("frac", &doc, s.plugins());
    assert_eq!(results.len(), 1);
    assert_eq!(results.get(0).unwrap().id, node);
}

#[test]
fn searches_lightweight_note_title() {
    let mut s = test_state();
    let id = add(&mut s, SIMPLE_NOTE, 0.);
    crate::node_ui::set_cell_text(&mut s, id, "note.title", "轻量主题内容".into()).unwrap();

    let doc = layout(&s);
    let mut results = Results::default();
    results.search("轻量主题内容", &doc, s.plugins());
    assert_eq!(results.len(), 1);
    assert_eq!(results.get(0).unwrap().id, id);
    assert_eq!(
        results.get(0).unwrap().preview("轻量主题内容"),
        "轻量主题内容"
    );
    results.search("输入笔记内容", &doc, s.plugins());
    assert_eq!(results.len(), 0);
}

#[test]
fn plugin_display_name_and_aliases_make_plugin_nodes_searchable() {
    use crate::{
        app_state::plugin_tests::{MODEL_KIND, state_with_plugins},
        canvas_view::canvas_layout,
        panels::display_names,
    };
    use std::sync::Arc;

    let mut s = state_with_plugins();
    let kind = KindId::from_u128(MODEL_KIND);
    let id = s.create_kind_at(kind, Point2D::from_f64(100., 100.));
    let doc = Arc::new(canvas_layout(&s, |_, _| (0., 18.)));
    let plugins = Arc::clone(s.plugins());

    assert_eq!(
        display_names(&doc, &plugins).get(&id).map(String::as_str),
        Some("模型节点 1")
    );

    let mut results = Results::default();
    for query in ["模型节点", "model", "llm", "模型", "MODEL"] {
        results.search(query, &doc, &plugins);
        assert_eq!(results.len(), 1, "query {query}");
        assert_eq!(results.get(0).unwrap().id, id, "query {query}");
        assert_eq!(results.get(0).unwrap().name, "模型节点 1");
        assert_eq!(results.get(0).unwrap().kind, "模型节点");
    }
}
