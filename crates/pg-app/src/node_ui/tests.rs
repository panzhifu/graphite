use super::*;
use crate::{app_state::tests::test_state, canvas_view::canvas_layout};
use pg_interaction::wires::WireLayout;
use pg_model::{Endpoint, Fixed, KindId, Vector2D};

fn setup() -> (AppState, NodeId) {
    let mut s = test_state();
    s.create_project("笔记测试").unwrap();
    let id = s.create_kind_at(KindId::from_u128(NOTE), Point2D::from_f64(400., 300.));
    (s, id)
}
fn layout(s: &AppState) -> Document {
    canvas_layout(s, |_, _| {
        panic!("custom panels must not use the plain text size")
    })
}
fn world(s: &AppState, id: NodeId, r: Rect) -> Point2D {
    s.document.nodes().get(id).unwrap().transform.position + Point2D::ORIGIN.vector_to(r.center())
}
fn note() -> &'static Panel {
    panel(KindId::from_u128(NOTE)).unwrap()
}
fn row(key: &str) -> Rect {
    note()
        .rows()
        .find_map(|(row, r)| (row.key() == Some(key)).then_some(r))
        .unwrap_or_else(|| panic!("expected row {key}"))
}
fn preview_row() -> Rect {
    note()
        .rows()
        .find_map(|(row, r)| matches!(row, Row::Preview { .. }).then_some(r))
        .expect("note panel has a preview")
}
/// The numbers live on the plan tab; select it in the view used for hit tests.
fn plan_view(id: NodeId) -> View {
    let mut v = View::default();
    v.set(id, "note.tabs", 1);
    v
}
fn hit_view(doc: &Document, at: Point2D, menu: Menu, view: &View) -> Option<Hit> {
    hit_in(doc, at, menu, view, None)
}
fn submit_view(s: &mut AppState, id: NodeId, r: Rect, menu: Menu, view: &View) {
    let Some(Hit::Submit(target, commands)) = hit_view(&layout(s), world(s, id, r), menu, view)
    else {
        panic!("expected a control")
    };
    assert_eq!(target, id);
    apply(s, target, commands);
    assert!(!s.tool.is_dragging());
}
fn submit(s: &mut AppState, id: NodeId, r: Rect, menu: Menu) {
    submit_view(s, id, r, menu, &View::default());
}
fn plan_cell(id: NodeId, s: &AppState, key: &str) -> (Number, Rect) {
    let node = s.document.nodes().get(id).unwrap();
    let view = plan_view(id);
    note()
        .cells(id, node.transform.size, &view)
        .into_iter()
        .find_map(|cell| match cell.row {
            Row::Number(n) if n.key == key => Some((n, cell.bounds)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected number {key}"))
}

#[test]
fn panel_size_matches_render_hit_and_wire_geometry() {
    let (mut s, id) = setup();
    let doc = layout(&s);
    let bounds = doc.spatial().bounds_of(id).unwrap().rect;
    assert_eq!(bounds.size, note().size(false));
    let tree = pg_model::build_render_tree_for_camera(
        &doc,
        &s.plugins,
        &s.camera,
        Size2D::from_f64(800., 600.),
    );
    assert_eq!(tree.visible().next().unwrap().world_bounds, bounds);
    let input = Endpoint::new(id, "in");
    let wire = WireLayout::new(&doc, Fixed::ONE);
    assert_eq!(
        wire.ports[&input].y,
        bounds.center().y - Fixed::from_f64(11.)
    );
    assert_eq!(
        wire.ports[&Endpoint::new(id, "out_left")].y,
        bounds.center().y + Fixed::from_f64(11.)
    );
    assert!(hit(&doc, wire.ports[&input], None).is_none());
    assert!(matches!(hit(&doc, world(&s, id, row("note.title")), None),
            Some(Hit::Edit(target, "note.title")) if target == id));
    submit(&mut s, id, note().fold(bounds.size.width.to_f64()), None);
    let folded = layout(&s);
    assert_eq!(
        s.document.spatial().bounds_of(id),
        folded.spatial().bounds_of(id)
    );
    assert_eq!(
        folded.spatial().bounds_of(id).unwrap().rect.size,
        note().size(true)
    );
    assert!(pg_interaction::tool::hit_test(&folded, world(&s, id, row("note.title"))).is_none());
    assert_eq!(
        WireLayout::new(&folded, Fixed::ONE).ports[&input].y,
        bounds.min().y + Fixed::from_f64(10.)
    );
    assert!(s.undo());
    assert_eq!(layout(&s).spatial().bounds_of(id).unwrap().rect, bounds);
}

#[test]
fn preview_paste_is_one_edit_and_keeps_bytes_after_reload() {
    let (mut s, id) = setup();
    let preview = preview_row();
    assert!(matches!(
        hit(&layout(&s), world(&s, id, paste_button(preview)), None),
        Some(Hit::Paste(_))
    ));
    let mut data = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(2, 1)
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    let img = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, data.into_inner());
    let kind = s.document.nodes().get(id).unwrap().kind;
    crate::node_ui::paste_clipboard_image(&mut s, id, &img, kind);
    let hash = string(s.document.nodes().get(id).unwrap(), "asset_hash")
        .unwrap()
        .to_owned();
    assert!(s.undo());
    assert!(string(s.document.nodes().get(id).unwrap(), "asset_hash").is_none());
    assert!(s.redo());
    s.save();
    s.open_project(s.project_id.unwrap()).unwrap();
    assert_eq!(s.document.assets().get_by_hash(&hash), Some(img.bytes()));
    assert_eq!(
        string(s.document.nodes().get(id).unwrap(), "asset_hash"),
        Some(hash.as_str())
    );
}

#[test]
fn scaled_controls_follow_pan_drag_and_do_not_overlap_new_cards() {
    let (mut s, id) = setup();
    let other = s.create_kind_at(KindId::from_u128(NOTE), Point2D::from_f64(900., 500.));
    let a = s.document.spatial().bounds_of(id).unwrap().rect;
    let b = s.document.spatial().bounds_of(other).unwrap().rect;
    assert!(!a.intersects(b));
    let mut t = s.document.nodes().get(id).unwrap().transform;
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
fn numeric_fields_reject_invalid_values_and_respect_step_limits() {
    let (mut s, id) = setup();
    let before = s.document.clone();
    let view = plan_view(id);
    for (key, invalid) in [
        ("note.progress", "-1"),
        ("note.progress", "105"),
        ("note.progress", "101"),
        ("note.hours", "241"),
        ("note.hours", "NaN"),
        ("note.hours", ""),
        ("note.hours", "1.5"),
        ("note.hours", "文字"),
    ] {
        assert!(
            editor::commit_value(&mut s, id, key, invalid.into()).is_err(),
            "accepted {invalid}"
        );
    }
    let (progress, progress_rect) = plan_cell(id, &s, "note.progress");
    let parts = number::parts(progress_rect);
    submit_view(&mut s, id, parts.minus, None, &view);
    assert_eq!(s.document, before);
    assert!(matches!(
        hit_view(&layout(&s), world(&s, id, parts.input), None, &view),
        Some(Hit::Edit(_, "note.progress"))
    ));
    submit_view(&mut s, id, parts.plus, None, &view);
    assert_eq!(progress.read(s.document.nodes().get(id).unwrap()), 5);
    let (hours, hours_rect) = plan_cell(id, &s, "note.hours");
    editor::commit_value(&mut s, id, hours.key, "29".into()).unwrap();
    submit_view(&mut s, id, number::parts(hours_rect).plus, None, &view);
    assert_eq!(hours.read(s.document.nodes().get(id).unwrap()), 30);
    assert!(s.undo());
    assert_eq!(hours.read(s.document.nodes().get(id).unwrap()), 29);
}

#[test]
fn slider_previews_without_committing_then_undoes_in_one_step() {
    let (mut s, id) = setup();
    let view = plan_view(id);
    let (number, rect) = plan_cell(id, &s, "note.progress");
    let middle = world(&s, id, number::parts(rect).track);
    let Some(Hit::Slide(drag)) = hit_view(&layout(&s), middle, None, &view) else {
        panic!("missing slider")
    };
    let left = middle + Vector2D::from_f64(-500., 0.);
    let right = middle + Vector2D::from_f64(500., 0.);
    let before = s.document.clone();
    s.slider = Some(drag);
    assert!(s.move_slider(left));
    assert_eq!(s.slider.unwrap().value, 0);
    assert!(s.move_slider(right));
    assert_eq!(s.slider.unwrap().value, 100);
    s.cancel_drag();
    assert!(!s.release_slider(right));
    assert_eq!(s.document, before);
    s.slider = Some(drag);
    for x in -100..100 {
        assert!(s.move_slider(middle + Vector2D::from_f64(f64::from(x), 0.)));
    }
    assert_eq!(s.document, before);
    assert!(s.release_slider(right));
    assert!(s.slider.is_none());
    assert_eq!(number.read(s.document.nodes().get(id).unwrap()), 100);
    assert!(s.undo());
    assert_eq!(number.read(s.document.nodes().get(id).unwrap()), 0);
    assert!(s.redo());
    assert_eq!(number.read(s.document.nodes().get(id).unwrap()), 100);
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
        assert_eq!(n.parse(&n.format(value)), Ok(value));
    }
    assert_eq!(n.parse("-.50"), Ok(-50));
    assert_eq!(n.parse(" +1.2500 "), Ok(125));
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
    assert!(rows.iter().any(|(r, _)| matches!(r, Row::Preview { .. })));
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
    let min = minimum(s.document.nodes().get(id).unwrap());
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
    let n = s.document.nodes().get(id).unwrap();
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
                hit_cell(
                    &s.document,
                    id,
                    n,
                    parts.minus.center(),
                    cell,
                    &View::default()
                ),
                Some(Hit::Submit(..))
            ));
            assert!(matches!(
                hit_cell(
                    &s.document,
                    id,
                    n,
                    parts.input.center(),
                    cell,
                    &View::default()
                ),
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
    let id = state.create_kind_at(KindId::from_u128(NOTE), Point2D::ORIGIN);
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
fn tabs_section_scroll_and_nested_edits_share_one_geometry() {
    let mut s = test_state();
    let id = s.create_kind_at(KindId::from_u128(NOTE), Point2D::ORIGIN);
    let doc = layout(&s);
    let node = doc.nodes().get(id).unwrap();
    let spec = panel(node.kind).unwrap();
    let size = node.transform.size;
    let mut view = View::default();
    let find = |view: &View, key: &str| {
        spec.cells(id, size, view)
            .into_iter()
            .find(|c| c.row.key() == Some(key))
    };
    assert!(find(&view, "note.body").is_some());
    let tabs = spec
        .cells(id, size, &view)
        .into_iter()
        .find(|c| matches!(c.row, Row::Tabs { .. }))
        .unwrap();
    let Some(Hit::View(owner, key, index)) =
        hit_in(&doc, world(&s, id, tabs.bounds), None, &view, None)
    else {
        panic!()
    };
    assert_eq!(index, 1);
    view.set(owner, key, index);
    assert!(find(&view, "note.body").is_none());
    let field = find(&view, "note.hours").unwrap();
    let plus = number::parts(field.bounds).plus;
    let Some(Hit::Submit(_, commands)) = hit_in(&doc, world(&s, id, plus), None, &view, None)
    else {
        panic!()
    };
    apply(&mut s, id, commands);
    assert_eq!(
        s.document
            .nodes()
            .get(id)
            .unwrap()
            .attributes
            .get("note.hours"),
        Some(&AttrValue::Int(2))
    );
    assert!(s.undo());
    let section = spec
        .cells(id, size, &view)
        .into_iter()
        .find(|c| matches!(c.row, Row::Section { .. }))
        .unwrap();
    let Some(Hit::View(_, key, index)) =
        hit_in(&doc, world(&s, id, section.bounds), None, &view, None)
    else {
        panic!()
    };
    view.set(id, key, index);
    assert!(find(&view, "note.hours").is_none());
    view.set(id, "note.tabs", 2);
    let list = spec
        .cells(id, size, &view)
        .into_iter()
        .find(|c| matches!(c.row, Row::ScrollArea { .. }))
        .unwrap();
    assert!(find(&view, "note.item6").is_none());
    assert!(view.scroll(spec, id, size, list.bounds.center(), -500.));
    assert!(find(&view, "note.item1").is_none());
    let last = find(&view, "note.item6").unwrap();
    assert!(matches!(
        hit_in(&doc, world(&s, id, last.bounds), None, &view, None),
        Some(Hit::Edit(..))
    ));
    assert!(!view.scroll(spec, id, size, Point2D::ORIGIN, 30.));
    editor::commit_value(&mut s, id, "note.item6", "OK".into()).unwrap();
    assert_eq!(
        string(s.document.nodes().get(id).unwrap(), "note.item6"),
        Some("OK")
    );
    assert!(spec.owns("note.item6"));
    assert!(spec.owns("note.body"));
    assert!(!spec.owns("note.list"));
}

#[test]
fn composite_media_tile_hit_keeps_block_identity() {
    let mut s = test_state();
    let id = s.create_kind_at(pg_model::COMPOSITE_KIND, Point2D::from_f64(300., 200.));
    let asset = s.document.assets_mut().put("image/png", b"media");
    let mut blocks = pg_model::CompositeBlocks::with_defaults();
    let block = blocks.append_image(asset);
    s.submit_payload(blocks.command(id));
    let doc = layout(&s);
    let node = doc.nodes().get(id).unwrap();
    let view = View::default();
    let cell = panel(pg_model::COMPOSITE_KIND)
        .unwrap()
        .cells(id, node.transform.size, &view)
        .into_iter()
        .find(|cell| matches!(cell.row, Row::BlockStrip))
        .expect("composite media strip");
    let at = world(&s, id, block_tile(cell.bounds, 0));
    assert_eq!(
        media_at(&doc, at, &view),
        Some((id, block, pg_model::BlockKind::Image))
    );
    assert!(matches!(hit(&doc, at, None), Some(Hit::Media(target)) if target == id));
}

#[test]
fn composite_code_tile_edits_independently_and_removes() {
    let mut s = test_state();
    let id = s.create_kind_at(pg_model::COMPOSITE_KIND, Point2D::from_f64(300., 200.));
    let mut initial = pg_model::CompositeBlocks::with_defaults();
    initial.append_video(s.document.assets_mut().put("video/mp4", b"clip"));
    s.submit_payload(initial.command(id));
    let first = crate::node_ui::insert_code_block(&mut s, id).unwrap();
    let second = crate::node_ui::insert_code_block(&mut s, id).unwrap();
    set_block_text(&mut s, id, first, "first".into()).unwrap();
    set_block_text(&mut s, id, second, "second".into()).unwrap();
    let doc = layout(&s);
    let node = doc.nodes().get(id).unwrap();
    let view = View::default();
    let cell = panel(pg_model::COMPOSITE_KIND)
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
    let mut blocks = pg_model::blocks_of(node).unwrap();
    blocks.remove(removed).unwrap();
    apply(&mut s, id, vec![blocks.command(id)]);
    let blocks = pg_model::blocks_of(s.document.nodes().get(id).unwrap()).unwrap();
    assert_eq!(blocks.blocks.len(), 4);
    assert!(blocks.block(first).is_none());
    assert_eq!(blocks.block(second).unwrap().text, "second");
}
