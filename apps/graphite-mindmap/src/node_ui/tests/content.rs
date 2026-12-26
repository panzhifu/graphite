use super::*;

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
