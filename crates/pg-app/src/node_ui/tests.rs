use super::*;
use crate::{app_state::tests::test_state, canvas_view::canvas_layout};
use pg_interaction::wires::WireLayout;
use pg_model::{Endpoint, Fixed, Vector2D};

fn setup() -> (AppState, NodeId) {
    let mut s = test_state();
    s.create_project("分镜卡测试").unwrap();
    create_storyboard(&mut s);
    let id = s.selection.anchor().unwrap();
    (s, id)
}
fn layout(s: &AppState) -> Document {
    canvas_layout(s, |_| {
        panic!("custom panels must not use the plain text size")
    })
}
fn world(s: &AppState, id: NodeId, r: Rect) -> Point2D {
    s.document.nodes().get(id).unwrap().transform.position + Point2D::ORIGIN.vector_to(r.center())
}
fn row(index: usize) -> Rect {
    storyboard::PANEL.rows().nth(index).unwrap().1
}
fn key_row(key: &str) -> Rect {
    storyboard::PANEL
        .rows()
        .find_map(|(row, r)| (row.key() == Some(key)).then_some(r))
        .unwrap_or_else(|| panic!("expected row {key}"))
}
fn submit(s: &mut AppState, id: NodeId, r: Rect, menu: Menu) {
    let Some(Hit::Submit(target, commands)) = hit(&layout(s), world(s, id, r), menu) else {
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
    assert_eq!(bounds.size, storyboard::PANEL.size(false));
    let tree = pg_model::build_render_tree_for_camera(
        &doc,
        &s.plugins,
        &s.camera,
        Size2D::from_f64(800., 600.),
    );
    assert_eq!(tree.visible().next().unwrap().world_bounds, bounds);
    let input = Endpoint::new(id, "in");
    let wire = WireLayout::new(&doc, Fixed::ONE);
    assert_eq!(wire.ports[&input].y, bounds.center().y);
    assert!(hit(&doc, wire.ports[&input], None).is_none());
    assert!(hit(&doc, world(&s, id, rect(10., 0., 180., 38.)), None).is_none());
    assert!(
        matches!(hit(&doc,world(&s,id,row(1)),None),Some(Hit::Edit(target,storyboard::DESCRIPTION)) if target==id)
    );
    submit(
        &mut s,
        id,
        storyboard::PANEL.fold(storyboard::PANEL.width),
        None,
    );
    let folded = layout(&s);
    assert_eq!(
        s.document.spatial().bounds_of(id),
        folded.spatial().bounds_of(id)
    );
    assert_eq!(
        folded.spatial().bounds_of(id).unwrap().rect.size,
        storyboard::PANEL.size(true)
    );
    assert!(pg_interaction::tool::hit_test(&folded, world(&s, id, row(1))).is_none());
    assert_eq!(
        WireLayout::new(&folded, Fixed::ONE).ports[&input].y,
        bounds.min().y + Fixed::from_f64(20.)
    );
    assert!(s.undo());
    assert_eq!(layout(&s).spatial().bounds_of(id).unwrap().rect, bounds);
}

#[test]
fn choice_toggle_text_reset_and_save_round_trip() {
    let (mut s, id) = setup();
    let desc = "夜色中的车站";
    apply(
        &mut s,
        id,
        vec![property(
            id,
            storyboard::DESCRIPTION,
            AttrValue::Str(desc.into()),
        )],
    );
    let Some(Hit::Choose(target, key)) = hit(&layout(&s), world(&s, id, row(2)), None) else {
        panic!()
    };
    let (_, option) = storyboard::PANEL
        .options(key, storyboard::PANEL.size(false))
        .nth(2)
        .unwrap();
    submit(&mut s, id, option, Some((target, key)));
    submit(&mut s, id, row(5), None);
    let attrs = s.document.nodes().get(id).unwrap().attributes.clone();
    assert_eq!(attrs.get(storyboard::CHECKED), Some(&AttrValue::Bool(true)));
    assert_eq!(attrs.get(key).unwrap().as_str(), Some("中景"));
    assert_eq!(
        attrs.get(storyboard::DESCRIPTION).unwrap().as_str(),
        Some(desc)
    );
    submit(&mut s, id, row(6), None);
    assert!(
        s.document
            .nodes()
            .get(id)
            .unwrap()
            .attributes
            .get(key)
            .is_none()
    );
    assert!(s.undo());
    assert_eq!(s.document.nodes().get(id).unwrap().attributes, attrs);
    assert!(s.redo());
    assert!(s.undo());
    s.save();
    s.open_project(s.project_id.unwrap()).unwrap();
    assert_eq!(s.document.nodes().get(id).unwrap().attributes, attrs);
}

#[test]
fn preview_paste_is_one_edit_and_keeps_bytes_after_reload() {
    let (mut s, id) = setup();
    assert!(matches!(
        hit(&layout(&s), world(&s, id, paste_button(row(0))), None),
        Some(Hit::Paste(_))
    ));
    let mut data = std::io::Cursor::new(Vec::new());
    image::RgbaImage::new(2, 1)
        .write_to(&mut data, image::ImageFormat::Png)
        .unwrap();
    let img = gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, data.into_inner());
    editor::paste_image(&mut s, id, &img);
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
    create_storyboard(&mut s);
    let other = s.selection.anchor().unwrap();
    let a = s.document.spatial().bounds_of(id).unwrap().rect;
    let b = s.document.spatial().bounds_of(other).unwrap().rect;
    assert!(!a.intersects(b));
    let mut t = s.document.nodes().get(id).unwrap().transform;
    t.position = t.position + Vector2D::from_f64(60., -75.);
    s.preview_transforms.insert(id, t);
    let doc = layout(&s);
    let p = t.position + Point2D::ORIGIN.vector_to(row(5).center());
    s.camera.set_scale(Fixed::from_f64(1.75));
    s.set_canvas_origin(84., 40.);
    let screen = s.camera.world_to_screen(
        p,
        Size2D::from_f64(s.viewport.0 as f64, s.viewport.1 as f64),
    );
    let actual = s.screen_to_world(screen.x.to_f32() + 84., screen.y.to_f32() + 40.);
    assert!(matches!(hit(&doc,actual,None),Some(Hit::Submit(target,_)) if target==id));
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

fn numeric(index: usize) -> Number {
    let key = match index {
        3 => "shot.number",
        4 => "shot.duration_ds",
        _ => panic!("unexpected numeric row index {index}"),
    };
    storyboard::PANEL
        .rows()
        .find_map(|(row, _)| match row {
            Row::Number(n) if n.key == key => Some(n),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected number row {key}"))
}

#[test]
fn multiline_and_decimal_survive_reset_undo_and_reload() {
    let (mut s, id) = setup();
    let text = "夜晚的站台\n\n列车进站 🚆\n远处的灯光渐暗\n";
    editor::commit_value(&mut s, id, storyboard::DESCRIPTION, text.into()).unwrap();
    editor::commit_value(&mut s, id, "shot.duration_ds", " 12.3 ".into()).unwrap();
    editor::commit_value(&mut s, id, "shot.number", "27".into()).unwrap();
    submit(&mut s, id, row(6), None);
    let node = s.document.nodes().get(id).unwrap();
    assert_eq!(numeric(4).read(node), 30);
    assert_eq!(numeric(3).read(node), 1);
    assert_eq!(string(node, storyboard::DESCRIPTION), None);
    assert!(s.undo());
    s.save();
    s.open_project(s.project_id.unwrap()).unwrap();
    let node = s.document.nodes().get(id).unwrap();
    assert_eq!(string(node, storyboard::DESCRIPTION), Some(text));
    assert_eq!(numeric(4).format(numeric(4).read(node)), "12.3");
    assert_eq!(numeric(3).read(node), 27);
}

#[test]
fn numeric_fields_reject_invalid_values_and_respect_step_limits() {
    let (mut s, id) = setup();
    let before = s.document.clone();
    for (index, invalid) in [
        (3, "0"),
        (3, "10000"),
        (3, "1.2"),
        (3, "1.00000001"),
        (4, "NaN"),
        (4, ""),
        (4, "-1"),
        (4, "0.01"),
        (4, "30.1"),
        (4, "30.00000001"),
        (4, "inf"),
        (4, "文字"),
    ] {
        assert!(
            editor::commit_value(&mut s, id, numeric(index).key, invalid.into()).is_err(),
            "accepted {invalid}"
        );
    }
    let parts = number::parts(key_row("shot.number"));
    submit(&mut s, id, parts.minus, None);
    assert_eq!(s.document, before);
    assert!(matches!(
        hit(&layout(&s), world(&s, id, parts.input), None),
        Some(Hit::Edit(_, "shot.number"))
    ));
    submit(&mut s, id, parts.plus, None);
    assert_eq!(numeric(3).read(s.document.nodes().get(id).unwrap()), 2);
    let n = numeric(4);
    editor::commit_value(&mut s, id, n.key, "29.9".into()).unwrap();
    submit(
        &mut s,
        id,
        number::parts(key_row("shot.duration_ds")).plus,
        None,
    );
    assert_eq!(n.read(s.document.nodes().get(id).unwrap()), 300);
    submit(
        &mut s,
        id,
        number::parts(key_row("shot.duration_ds")).plus,
        None,
    );
    assert!(s.undo());
    assert_eq!(n.read(s.document.nodes().get(id).unwrap()), 299);
}

#[test]
fn slider_previews_without_committing_then_undoes_in_one_step() {
    let (mut s, id) = setup();
    let middle = world(&s, id, number::parts(key_row("shot.duration_ds")).track);
    let Some(Hit::Slide(drag)) = hit(&layout(&s), middle, None) else {
        panic!("missing slider")
    };
    let left = middle + Vector2D::from_f64(-500., 0.);
    let right = middle + Vector2D::from_f64(500., 0.);
    let before = s.document.clone();
    s.slider = Some(drag);
    assert!(s.move_slider(left));
    assert_eq!(s.slider.unwrap().value, 1);
    assert!(s.move_slider(right));
    assert_eq!(s.slider.unwrap().value, 300);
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
    assert_eq!(numeric(4).read(s.document.nodes().get(id).unwrap()), 300);
    assert!(s.undo());
    assert_eq!(numeric(4).read(s.document.nodes().get(id).unwrap()), 30);
    assert!(s.redo());
    assert_eq!(numeric(4).read(s.document.nodes().get(id).unwrap()), 300);
}

#[test]
fn decimal_steps_are_exact_for_negative_and_fractional_values() {
    let n = Number {
        min: -125,
        max: 125,
        step: 25,
        default: 0,
        decimals: 2,
        ..numeric(4)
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
    let spec = &storyboard::PANEL;
    let rows: Vec<_> = spec.fitted_rows(size).map(|(_, r)| r).collect();
    assert_eq!(rows[0].size.height.to_f64(), 234.);
    assert_eq!(rows[1].size.width.to_f64(), 416.);
    let right = |r: Rect| {
        original.spatial().bounds_of(id).unwrap().rect.origin
            + Vector2D::from_f64(r.max().x.to_f64() - 4., r.center().y.to_f64())
    };
    assert!(matches!(
        hit(&preview, right(rows[1]), None),
        Some(Hit::Edit(_, storyboard::DESCRIPTION))
    ));
    assert!(matches!(
        hit(&preview, right(rows[2]), None),
        Some(Hit::Choose(_, storyboard::SHOT))
    ));
    assert!(matches!(
        hit(&preview, right(number::parts(rows[4]).track), None),
        Some(Hit::Slide(_))
    ));
    assert_eq!(
        rows.last().copied().unwrap().max().y.to_f64() + PAD,
        size.height.to_f64()
    );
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
    let tight: Vec<_> = spec.fitted_rows(min).map(|(_, r)| r).collect();
    assert!(tight.windows(2).all(|a| !a[0].intersects(a[1])));
    assert_eq!(tight[0].size.height.to_f64(), 72.);
}
