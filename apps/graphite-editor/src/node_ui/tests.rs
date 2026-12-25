use super::*;
use crate::{app_state::tests::test_state, canvas_view::canvas_layout};
use pg_model::{Fixed, Vector2D};

fn setup() -> (AppState, NodeId) {
    let mut s = test_state();
    s.create_project("笔记测试").unwrap();
    let id = s.create_kind_at(
        graphite_notes::COMPOSITE_KIND,
        Point2D::from_f64(400., 300.),
    );
    (s, id)
}
fn layout(s: &AppState) -> Document {
    canvas_layout(s, |_, _| {
        panic!("custom panels must not use the plain text size")
    })
}
fn world(s: &AppState, id: NodeId, r: Rect) -> Point2D {
    s.engine.nodes().get(id).unwrap().transform.position + Point2D::ORIGIN.vector_to(r.center())
}
fn note() -> &'static Panel {
    panel(graphite_notes::COMPOSITE_KIND).unwrap()
}
fn row(key: &str) -> Rect {
    row_in(note(), key)
}
fn row_in(spec: &'static Panel, key: &str) -> Rect {
    spec.rows()
        .find_map(|(row, r)| (row.key() == Some(key)).then_some(r))
        .unwrap_or_else(|| panic!("expected row {key}"))
}
fn hit_view(doc: &Document, at: Point2D, menu: Menu, view: &View) -> Option<Hit> {
    hit_in(doc, at, menu, view, None)
}
fn submit(s: &mut AppState, id: NodeId, r: Rect, menu: Menu) {
    let Some(Hit::Submit(target, commands)) =
        hit_view(&layout(s), world(s, id, r), menu, &View::default())
    else {
        panic!("expected a control")
    };
    assert_eq!(target, id);
    apply(s, target, commands);
    assert!(!s.tool.is_dragging());
}

#[test]
fn panel_size_matches_render_hit_and_wire_geometry() {
    let (mut s, id) = setup();
    let doc = layout(&s);
    let bounds = doc.spatial().bounds_of(id).unwrap().rect;
    assert_eq!(bounds.size, note().size(false));
    let tree = pg_model::build_render_tree_for_camera(
        &doc,
        s.plugins(),
        &s.camera,
        Size2D::from_f64(800., 600.),
    );
    assert_eq!(tree.visible().next().unwrap().world_bounds, bounds);
    assert!(matches!(hit(&doc, world(&s, id, row("note.title")), None),
            Some(Hit::Edit(target, "note.title")) if target == id));
    submit(&mut s, id, note().fold(bounds.size.width.to_f64()), None);
    let folded = layout(&s);
    assert_eq!(
        s.engine.spatial().bounds_of(id),
        folded.spatial().bounds_of(id)
    );
    assert_eq!(
        folded.spatial().bounds_of(id).unwrap().rect.size,
        note().size(true)
    );
    assert!(pg_interaction::tool::hit_test(&folded, world(&s, id, row("note.title"))).is_none());
    assert!(s.undo());
    assert_eq!(layout(&s).spatial().bounds_of(id).unwrap().rect, bounds);
}

#[test]
fn simple_note_panel_edits_content_and_undoes_as_one_unit() {
    let mut s = test_state();
    s.create_project("轻量笔记测试").unwrap();
    let id = s.create_kind_at(
        graphite_notes::SIMPLE_NOTE_KIND,
        Point2D::from_f64(400., 300.),
    );
    let spec = panel(graphite_notes::SIMPLE_NOTE_KIND).unwrap();
    assert_eq!(spec.size(false), Size2D::from_f64(220., 90.));
    let doc = layout(&s);
    assert_eq!(
        doc.spatial().bounds_of(id).unwrap().rect.size,
        spec.size(false)
    );
    let title = row_in(spec, "note.title");
    assert!(
        matches!(hit(&doc, world(&s, id, title), None), Some(Hit::Edit(target, "note.title")) if target == id)
    );

    let history = s.engine.undo_manager().len();
    set_cell_text(&mut s, id, "note.title", "第一版标题".into()).unwrap();
    assert_eq!(s.engine.undo_manager().len(), history + 1);
    let current = s.engine.nodes().get(id).unwrap();
    assert_eq!(
        graphite_notes::title(current).as_deref(),
        Some("第一版标题")
    );
    assert!(current.attributes.get("note.title").is_none());
    let found = layout(&s);
    let mut seen = Vec::new();
    spec.visit_text(found.nodes().get(id).unwrap(), |text| {
        seen.push(text.to_owned())
    });
    assert_eq!(seen, ["第一版标题"]);
    assert!(s.undo());
    let current = s.engine.nodes().get(id).unwrap();
    assert_eq!(graphite_notes::title(current).as_deref(), Some(""));
    assert!(current.attributes.get("note.title").is_none());
    let found = layout(&s);
    let mut seen = Vec::new();
    spec.visit_text(found.nodes().get(id).unwrap(), |text| {
        seen.push(text.to_owned())
    });
    assert!(seen.is_empty());
}

#[test]
fn paste_into_composite_is_one_edit_and_keeps_bytes_after_reload() {
    let (mut s, id) = setup();
    let mut data = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(2, 1)
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    let img = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, data.into_inner());
    let kind = s.engine.nodes().get(id).unwrap().kind;
    crate::node_ui::paste_clipboard_image(&mut s, id, &img, kind);
    let node = s.engine.nodes().get(id).unwrap();
    let hash = graphite_notes::blocks_of(node)
        .unwrap()
        .media()
        .next()
        .unwrap()
        .asset
        .as_ref()
        .unwrap()
        .hash
        .clone();
    assert!(s.undo());
    assert!(
        graphite_notes::blocks_of(s.engine.nodes().get(id).unwrap())
            .unwrap()
            .media()
            .next()
            .is_none()
    );
    assert!(s.redo());
    s.save();
    s.open_project(s.project_id.unwrap()).unwrap();
    assert_eq!(s.engine.assets().get_by_hash(&hash), Some(img.bytes()));
    let node = s.engine.nodes().get(id).unwrap();
    assert_eq!(
        graphite_notes::blocks_of(node)
            .unwrap()
            .media()
            .next()
            .unwrap()
            .asset
            .as_ref()
            .unwrap()
            .hash,
        hash
    );
}

#[test]
fn scaled_controls_follow_pan_drag_and_do_not_overlap_new_cards() {
    let (mut s, id) = setup();
    let other = s.create_kind_at(
        graphite_notes::COMPOSITE_KIND,
        Point2D::from_f64(900., 500.),
    );
    let a = s.engine.spatial().bounds_of(id).unwrap().rect;
    let b = s.engine.spatial().bounds_of(other).unwrap().rect;
    assert!(!a.intersects(b));
    let mut t = s.engine.nodes().get(id).unwrap().transform;
    t.position = t.position + Vector2D::from_f64(60., -75.);
    s.preview_transforms.insert(id, t);
    let doc = layout(&s);
    let p = t.position + Point2D::ORIGIN.vector_to(row("note.title").center());
    s.camera.set_scale(Fixed::from_f64(1.75));
    s.set_canvas_origin(84., 40.);
    let screen = s.camera.world_to_screen(
        p,
        Size2D::from_f64(s.viewport.0 as f64, s.viewport.1 as f64),
    );
    let actual = s.screen_to_world(screen.x.to_f32() + 84., screen.y.to_f32() + 40.);
    assert!(
        matches!(hit(&doc, actual, None), Some(Hit::Edit(target, "note.title")) if target == id)
    );
}

#[test]
fn repeated_fields_can_be_composed_in_a_new_layout() {
    let spec = Panel {
        title: "笔记",
        width: 240.,
        rows: &[
            Row::Text {
                key: "title",
                placeholder: "标题",
                lines: 1,
            },
            Row::Text {
                key: "body",
                placeholder: "正文",
                lines: 3,
            },
            Row::Toggle {
                key: "pin",
                label: "置顶",
            },
        ],
    };
    let bounds: Vec<_> = spec.rows().map(|(_, r)| r).collect();
    assert!(bounds.windows(2).all(|p| !p[0].intersects(p[1])));
    assert_eq!(
        spec.size(false).height.to_f64(),
        bounds[2].max().y.to_f64() + PAD
    );
    assert!(spec.owns("body"));
}

#[test]
fn horizontal_and_nested_groups_share_a_band_without_overlap() {
    let spec = Panel {
        title: "组合",
        width: 240.,
        rows: &[
            Row::Text {
                key: "top",
                placeholder: "标题",
                lines: 1,
            },
            Row::Group {
                gap: 8.,
                children: &[
                    Row::Text {
                        key: "left",
                        placeholder: "左",
                        lines: 1,
                    },
                    Row::Group {
                        gap: 4.,
                        children: &[
                            Row::Toggle {
                                key: "a",
                                label: "A",
                            },
                            Row::Toggle {
                                key: "b",
                                label: "B",
                            },
                        ],
                    },
                ],
            },
        ],
    };
    let flat: Vec<_> = spec.rows().collect();
    let keys: Vec<_> = flat
        .iter()
        .map(|(row, _)| row.key().unwrap_or("?"))
        .collect();
    assert_eq!(keys, ["top", "left", "a", "b"]);
    // 横向第一行与嵌套组共享同一纵向带，左右分布不重叠。
    assert_eq!(flat[1].1.min().y, flat[2].1.min().y);
    assert_eq!(flat[2].1.min().y, flat[3].1.min().y);
    assert!(flat[1].1.max().x < flat[2].1.min().x);
    assert!(flat[2].1.max().x < flat[3].1.min().x);
    assert!(spec.owns("a") && spec.owns("b"));
    // 折叠状态只有一个 header，不渲染组内控件。
    assert_eq!(spec.size(true).height.to_f64(), HEADER);
}

#[test]
fn decimal_steps_are_exact_for_negative_and_fractional_values() {
    let n = Number {
        key: "test",
        label: "Test",
        min: -125,
        max: 125,
        step: 25,
        default: 0,
        decimals: 2,
        slider: false,
    };
    for value in (-125..=125).step_by(25) {
        assert_eq!(n.parse(&n.format(value)).unwrap(), value);
    }
    assert_eq!(n.parse("-.50").unwrap(), -50);
    assert_eq!(n.parse(" +1.2500 ").unwrap(), 125);
    assert!(n.parse("0.26").is_err());
    assert!(n.parse(".").is_err());
    assert!(n.parse("1e0").is_err());
}

#[test]
fn resize_reflows_controls_and_preserves_manual_size_across_fold() {
    use pg_interaction::resize::Handle;
    let (mut s, id) = setup();
    let original = layout(&s);
    let start = original.spatial().bounds_of(id).unwrap().rect.max();
    let end = start + Vector2D::from_f64(160., 90.);
    s.begin_resize(&original, id, Handle::SE, start);
    s.update_resize(end, false, false);
    let preview = layout(&s);
    let size = preview.nodes().get(id).unwrap().transform.size;
    let spec = note();
    let rows: Vec<_> = spec.fitted_rows(size).collect();
    let title = rows
        .iter()
        .find_map(|(r, rect)| (r.key() == Some("note.title")).then_some(*rect))
        .unwrap();
    let right = |r: Rect| {
        original.spatial().bounds_of(id).unwrap().rect.origin
            + Vector2D::from_f64(r.max().x.to_f64() - 4., r.center().y.to_f64())
    };
    assert!(matches!(
        hit(&preview, right(title), None),
        Some(Hit::Edit(_, "note.title"))
    ));
    s.finish_resize(end, false, false);
    submit(&mut s, id, spec.fold(size.width.to_f64()), None);
    assert_eq!(
        layout(&s)
            .nodes()
            .get(id)
            .unwrap()
            .transform
            .size
            .height
            .to_f64(),
        HEADER
    );
    submit(&mut s, id, spec.fold(size.width.to_f64()), None);
    assert_eq!(layout(&s).nodes().get(id).unwrap().transform.size, size);
    let min = minimum(s.engine.nodes().get(id).unwrap());
    s.begin_resize(&layout(&s), id, Handle::SE, end);
    s.finish_resize(end + Vector2D::from_f64(-900., -900.), false, false);
    assert_eq!(layout(&s).nodes().get(id).unwrap().transform.size, min);
    let tight: Vec<_> = spec.fitted_rows(min).collect();
    // The note panel's top row is a horizontal group, so its leaf cells
    // legitimately share a vertical band; only require distinct rectangles.
    assert!(tight.windows(2).all(|a| a[0].1 != a[1].1));
}

#[test]
fn grouped_numbers_stay_within_bands_and_both_decrement_buttons_are_reachable() {
    const PROGRESS: Number = Number {
        key: "note.progress",
        label: "进度 (%)",
        min: 0,
        max: 100,
        step: 5,
        default: 0,
        decimals: 0,
        slider: true,
    };
    const HOURS: Number = Number {
        key: "note.hours",
        label: "预计工时",
        min: 0,
        max: 240,
        step: 1,
        default: 1,
        decimals: 0,
        slider: false,
    };
    const SPEC: Panel = Panel {
        title: "Numbers",
        width: 288.,
        rows: &[Row::Group {
            gap: 8.,
            children: &[Row::Number(PROGRESS), Row::Number(HOURS)],
        }],
    };
    let (s, id) = setup();
    let n = s.engine.nodes().get(id).unwrap();
    for w in [SPEC.minimum().width.to_f64(), 288., 520.] {
        let size = Size2D::from_f64(w, SPEC.size(false).height.to_f64());
        let cells = SPEC.cells(id, size, &View::default());
        assert_eq!(cells.len(), 2);
        assert!(!cells[0].bounds.intersects(cells[1].bounds));
        for cell in cells {
            let parts = number::parts(cell.bounds);
            for part in [parts.minus, parts.input, parts.plus] {
                assert!(cell.bounds.contains(part.min()) && cell.bounds.contains(part.max()));
            }
            assert!(matches!(
                hit_cell(id, n, parts.minus.center(), cell, &View::default()),
                Some(Hit::Submit(..))
            ));
            assert!(matches!(
                hit_cell(id, n, parts.input.center(), cell, &View::default()),
                Some(Hit::Edit(..))
            ));
        }
    }
}

#[test]
fn grouped_previews_resize_as_one_vertical_band() {
    const PREVIEW: Row = Row::Preview {
        inputs: &["in", "in_top"],
        height: 98.,
        framing: |_| 0.16,
    };
    const SPEC: Panel = Panel {
        title: "Preview",
        width: 400.,
        rows: &[Row::Group {
            gap: 8.,
            children: &[PREVIEW, PREVIEW],
        }],
    };
    for height in [SPEC.minimum().height.to_f64(), 200., 300.] {
        let size = Size2D::from_f64(400., height);
        let cells: Vec<_> = SPEC.fitted_rows(size).collect();
        for (_, r) in cells {
            assert_eq!(r.min().y.to_f64(), HEADER);
            assert_eq!(r.max().y.to_f64(), height - PAD);
        }
    }
    assert_eq!(SPEC.minimum().height.to_f64(), HEADER + 72. + PAD);
}

#[test]
fn note_choice_anchors_to_its_column_and_hit_precedes_node_lookup() {
    let mut state = test_state();
    let id = state.create_kind_at(graphite_notes::COMPOSITE_KIND, Point2D::ORIGIN);
    let doc = layout(&state);
    let n = doc.nodes().get(id).unwrap();
    let spec = panel(n.kind).unwrap();
    let view = View::default();
    let key = "note.priority";
    let rows = spec.cells(id, n.transform.size, &view);
    let field = rows.iter().find(|c| c.row.key() == Some(key)).unwrap();
    let title = rows
        .iter()
        .find(|c| c.row.key() == Some("note.title"))
        .unwrap();
    assert_eq!(title.bounds.origin.x, field.bounds.origin.x);
    assert!(title.bounds.max().y < field.bounds.origin.y);
    let area = rect(0., 0., 360., 320.);
    for (_, option) in spec.menu(id, key, n.transform.size, &view, Some(area)) {
        assert_eq!(option.origin.x, field.bounds.origin.x);
        assert_eq!(option.size.width, field.bounds.size.width);
        assert!(area.contains(option.min()) && area.contains(option.max()));
    }
    const SPEC: Panel = Panel {
        title: "Two columns",
        width: 288.,
        rows: &[Row::Group {
            gap: 8.,
            children: &[
                Row::Text {
                    key: "custom.title",
                    placeholder: "标题",
                    lines: 1,
                },
                Row::Choice {
                    key: "custom.choice",
                    label: "选项",
                    items: &["甲", "乙"],
                },
            ],
        }],
    };
    let (_, outside) = SPEC
        .options("custom.choice", SPEC.size(false))
        .next()
        .unwrap();
    assert!(outside.origin.y < pg_model::Fixed::ZERO);
    let mut top_view = View::default();
    top_view.set(id, "note.tabs", 1);
    let (_, first) = spec
        .menu(id, key, n.transform.size, &view, None)
        .next()
        .unwrap();
    let global = world(&state, id, first);
    let Some(Hit::Submit(_, commands)) = hit_in(&doc, global, Some((id, key)), &top_view, None)
    else {
        panic!("choice not handled")
    };
    assert_eq!(commands.len(), 1);
}

#[test]
fn composite_media_tile_hit_keeps_block_identity() {
    let mut s = test_state();
    let id = s.create_kind_at(
        graphite_notes::COMPOSITE_KIND,
        Point2D::from_f64(300., 200.),
    );
    let asset = s.engine.put_asset("image/png", b"media");
    let mut blocks = graphite_notes::blocks_of(s.engine.nodes().get(id).unwrap()).unwrap();
    let block = blocks.append_image(asset);
    s.submit_payload(blocks.write_command(&s.engine, id).unwrap());
    let doc = layout(&s);
    let node = doc.nodes().get(id).unwrap();
    let view = View::default();
    let cell = panel(graphite_notes::COMPOSITE_KIND)
        .unwrap()
        .cells(id, node.transform.size, &view)
        .into_iter()
        .find(|cell| matches!(cell.row, Row::BlockStrip))
        .expect("composite media strip");
    let at = world(&s, id, block_tile(cell.bounds, 0));
    assert_eq!(
        media_at(&doc, at, &view),
        Some((id, block, graphite_notes::BlockKind::Image))
    );
    assert!(matches!(hit(&doc, at, None), Some(Hit::Media(target)) if target == id));
}

#[test]
fn composite_code_tile_edits_independently_and_removes() {
    let mut s = test_state();
    let id = s.create_kind_at(
        graphite_notes::COMPOSITE_KIND,
        Point2D::from_f64(300., 200.),
    );
    let mut initial = graphite_notes::blocks_of(s.engine.nodes().get(id).unwrap()).unwrap();
    initial.append_video(s.engine.put_asset("video/mp4", b"clip"));
    s.submit_payload(initial.write_command(&s.engine, id).unwrap());
    let first = crate::node_ui::insert_code_block(&mut s, id).unwrap();
    let second = crate::node_ui::insert_code_block(&mut s, id).unwrap();
    set_block_text(&mut s, id, first, "first".into()).unwrap();
    set_block_text(&mut s, id, second, "second".into()).unwrap();
    let doc = layout(&s);
    let node = doc.nodes().get(id).unwrap();
    let view = View::default();
    let cell = panel(graphite_notes::COMPOSITE_KIND)
        .unwrap()
        .cells(id, node.transform.size, &view)
        .into_iter()
        .find(|cell| matches!(cell.row, Row::BlockStrip))
        .expect("composite block strip");
    let media_at_point = world(&s, id, block_tile(cell.bounds, 0));
    let first_at = world(&s, id, block_tile(cell.bounds, 1));
    let second_at = world(&s, id, block_tile(cell.bounds, 2));
    assert!(matches!(hit(&doc, media_at_point, None), Some(Hit::Media(target)) if target == id));
    assert!(
        matches!(hit(&doc, first_at, None), Some(Hit::EditBlock(target, block)) if target == id && block == first)
    );
    assert!(
        matches!(hit(&doc, second_at, None), Some(Hit::EditBlock(target, block)) if target == id && block == second)
    );
    let remove_at = world(&s, id, tile_remove(cell.bounds, 1));
    let Some(Hit::RemoveBlock(target, removed)) = hit(&doc, remove_at, None) else {
        panic!("expected a block remove button")
    };
    assert_eq!(target, id);
    assert_eq!(removed, first);
    assert_eq!(
        media_at(&doc, world(&s, id, tile_remove(cell.bounds, 0)), &view),
        None
    );
    let command = graphite_notes::remove_block(&doc, id, removed).unwrap();
    apply(&mut s, id, vec![command]);
    let blocks = graphite_notes::blocks_of(s.engine.nodes().get(id).unwrap()).unwrap();
    assert_eq!(blocks.blocks.len(), 4);
    assert!(blocks.block(first).is_none());
    assert_eq!(blocks.block(second).unwrap().text, "second");
}

#[test]
fn registered_panel_consumes_control_but_lets_header_drag_through() {
    let (s, id) = setup();
    let doc = layout(&s);
    let view = View::default();
    let title = world(&s, id, row("note.title"));
    assert!(
        matches!(registry::press(&doc,title,&view),Some(Hit::Edit(owner,"note.title")) if owner==id)
    );
    let origin = doc.spatial().bounds_of(id).unwrap().rect.origin;
    let header = origin + Vector2D::from_f64(80., 20.);
    assert_eq!(pg_interaction::tool::hit_test(&doc, header), Some(id));
    assert!(registry::press(&doc, header, &view).is_none());
}

#[test]
fn slider_capture_finishes_once_and_cancel_does_not_edit() {
    let (mut s, id) = setup();
    let number = Number {
        key: "progress",
        label: "progress",
        min: 0,
        max: 100,
        step: 5,
        default: 0,
        decimals: 0,
        slider: true,
    };
    let area = rect(0., 0., 300., 60.);
    let track = number::parts(area).track;
    let Some(Hit::Slide(slider)) =
        number.hit(id, s.engine.nodes().get(id).unwrap(), area, track.center())
    else {
        panic!()
    };
    let start = s.engine.change_count();
    let at = Point2D::from_f64(2000., 0.);
    s.slider = pg_canvas_ui::node::Capture::begin(&s.engine, id, slider);
    assert!(s.move_slider(at));
    assert!(!s.tool.is_dragging());
    s.cancel_drag();
    assert!(!s.release_slider(at));
    assert_eq!(s.engine.change_count(), start);
    s.slider = pg_canvas_ui::node::Capture::begin(&s.engine, id, slider);
    assert!(s.release_slider(at));
    assert!(!s.release_slider(at));
    assert_eq!(number.read(s.engine.nodes().get(id).unwrap()), 100);
    assert!(s.undo());
    assert_eq!(number.read(s.engine.nodes().get(id).unwrap()), 0);
    let capture = pg_canvas_ui::node::Capture::begin(&s.engine, id, slider).unwrap();
    s.submit_payload(property(id, "progress", AttrValue::Int(15)));
    assert!(capture.release(&s.engine).is_none());
}

#[test]
fn unknown_kind_has_no_editable_controls() {
    let (mut s, _) = setup();
    let kind = KindId::from_u128(90101);
    let id = s.create_kind_at(kind, Point2D::from_f64(1500., 1000.));
    assert!(registry::read_only(&s.engine, id, s.plugins()));
    let at = s.engine.spatial().bounds_of(id).unwrap().rect.center();
    assert!(registry::press(&s.engine, at, &View::default()).is_none());
}

#[test]
fn future_note_preserves_exact_bytes_and_rejects_all_content_controls() {
    let (mut s, id) = setup();
    let block = insert_code_block(&mut s, id).unwrap();
    let mut content = s.engine.nodes().get(id).unwrap().content.clone();
    content.version += 1;
    s.submit_payload(Cmd::SetNodeContent {
        id,
        content: content.clone(),
        expected_version: s.engine.version_of(id),
    });
    let doc = layout(&s);
    assert!(read_only(&doc, id, s.plugins()));
    assert!(
        registry::press(
            &doc,
            world(&s, id, row(graphite_notes::NOTE_TITLE)),
            &View::default()
        )
        .is_none()
    );
    let before = s.engine.change_count();
    assert!(insert_code_block(&mut s, id).is_none());
    set_block_text(&mut s, id, block, "overwrite".into()).unwrap();
    set_cell_text(&mut s, id, graphite_notes::NOTE_BODY, "overwrite".into()).unwrap();
    s.set_node_text(id, "overwrite");
    assert!(graphite_notes::remove_block(&s.engine, id, block).is_none());
    assert!(
        graphite_notes::CompositeBlocks::with_defaults()
            .write_command(&s.engine, id)
            .is_none()
    );
    assert_eq!(s.engine.change_count(), before);
    assert_eq!(s.engine.nodes().get(id).unwrap().content, content);
    s.selection.select(id);
    let payload = s.copy_selection().unwrap();
    s.paste_payload(&payload).unwrap();
    let copy = s.selection.anchor().unwrap();
    assert_ne!(id, copy);
    assert_eq!(s.engine.nodes().get(copy).unwrap().content, content);
}

#[test]
fn stale_and_locked_block_actions_never_reset_a_note() {
    let (mut s, id) = setup();
    let block = insert_code_block(&mut s, id).unwrap();
    let before = s.engine.nodes().get(id).unwrap().content.clone();
    let missing = BlockId::new();
    assert!(graphite_notes::remove_block(&s.engine, id, missing).is_none());
    assert!(
        !MediaTarget::Replace(missing).accepts(s.engine.nodes().get(id).unwrap(), BlockKind::Image)
    );
    s.submit_payload(Cmd::SetNodeFlag {
        id,
        flag: NodeFlags::LOCKED.bits(),
        enabled: true,
    });
    assert!(graphite_notes::remove_block(&s.engine, id, block).is_none());
    assert!(insert_code_block(&mut s, id).is_none());
    s.set_node_text(id, "locked");
    assert_eq!(s.engine.nodes().get(id).unwrap().content, before);
}

#[test]
fn copied_note_edits_are_independent_and_keep_media_references() {
    use graphite_notes::{NOTE_BODY, NOTE_PRIORITY, NOTE_TITLE, blocks_of};
    let (mut s, id) = setup();
    for (key, value) in [
        (NOTE_TITLE, "标题"),
        (NOTE_BODY, "正文"),
        (NOTE_PRIORITY, "重要"),
        (PARAGRAPH_KEY, "段落"),
        (FORMULA_KEY, "a+b"),
    ] {
        set_cell_text(&mut s, id, key, value.into()).unwrap();
        let node = s.engine.nodes().get(id).unwrap();
        assert!(node.attributes.get(key).is_none());
        assert_eq!(cell_text(node, key), value);
    }
    let asset = s.engine.put_asset("image/png", b"shared bytes");
    apply_media_asset(
        &mut s,
        id,
        BlockKind::Image,
        asset.clone(),
        MediaTarget::Append,
    );
    let original = blocks_of(s.engine.nodes().get(id).unwrap()).unwrap();
    assert_eq!(original.searchable_text(), "标题\n正文\n段落\na+b");
    s.selection.select(id);
    let payload = s.copy_selection().unwrap();
    s.paste_payload(&payload).unwrap();
    let copy = s.selection.anchor().unwrap();
    assert_ne!(id, copy);
    assert_eq!(
        blocks_of(s.engine.nodes().get(copy).unwrap()).unwrap(),
        original
    );
    set_cell_text(&mut s, copy, NOTE_BODY, "副本".into()).unwrap();
    let changed = blocks_of(s.engine.nodes().get(copy).unwrap()).unwrap();
    assert_eq!(changed.body, "副本");
    assert_eq!(changed.media().next().unwrap().asset.as_ref(), Some(&asset));
    assert_eq!(
        blocks_of(s.engine.nodes().get(id).unwrap()).unwrap(),
        original
    );
    assert!(s.undo());
    assert_eq!(
        blocks_of(s.engine.nodes().get(copy).unwrap()).unwrap(),
        original
    );
}
