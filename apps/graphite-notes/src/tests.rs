use super::*;
use pg_model::{ActorId, AssetRef, Revision, Transform2D};

fn note(kind: KindId) -> Node {
    let mut n = Node::new(
        kind,
        Transform2D::default(),
        Revision::new(1, ActorId::new()),
    );
    n.content = initial_content(kind, "标题").unwrap();
    n
}

fn round_trip(blocks: &CompositeBlocks) -> CompositeBlocks {
    let mut n = note(COMPOSITE_KIND);
    n.content = blocks.content().unwrap();
    assert_eq!(n.content.version, NOTE_VERSION);
    blocks_of(&n).unwrap()
}

#[test]
fn defaults_create_two_distinct_blocks() {
    let blocks = CompositeBlocks::with_defaults();
    assert_eq!(blocks.blocks.len(), 2);
    assert_eq!(blocks.blocks[0].kind, BlockKind::Paragraph);
    assert_eq!(blocks.blocks[1].kind, BlockKind::Formula);
    assert_ne!(blocks.blocks[0].id, blocks.blocks[1].id);
    blocks.validate().unwrap();
}

#[test]
fn json_round_trip_preserves_order_kinds_and_text() {
    let mut blocks = CompositeBlocks::with_defaults();
    let paragraph = blocks.blocks[0].id;
    let formula = blocks.blocks[1].id;
    blocks.set_block_text(paragraph, "面积公式").unwrap();
    blocks.set_block_text(formula, r"\frac{1}{2} b h").unwrap();

    let parsed = round_trip(&blocks);
    assert_eq!(parsed, blocks);
    assert_eq!(parsed.blocks[0].id, paragraph);
    assert_eq!(parsed.blocks[1].id, formula);
    assert_eq!(parsed.blocks[1].kind, BlockKind::Formula);
    assert_eq!(parsed.searchable_text(), "面积公式\n\\frac{1}{2} b h");
}

fn asset(hash: &str) -> AssetRef {
    AssetRef {
        hash: hash.into(),
        mime: "image/png".into(),
    }
}

#[test]
fn media_blocks_round_trip_with_references() {
    let mut blocks = CompositeBlocks::with_defaults();
    let image = blocks.append_image(asset("deadbeef"));
    let video = blocks.append_video(AssetRef {
        hash: "cafebabe".into(),
        mime: "video/mp4".into(),
    });
    let audio = blocks.append_audio(AssetRef {
        hash: "0123456".into(),
        mime: "audio/mpeg".into(),
    });
    assert_eq!(blocks.media().count(), 3);
    assert_eq!(
        blocks.media().map(|block| block.kind).collect::<Vec<_>>(),
        [BlockKind::Image, BlockKind::Video, BlockKind::Audio]
    );

    let parsed = round_trip(&blocks);
    assert_eq!(parsed, blocks);
    assert_eq!(parsed.block(image).unwrap().asset, Some(asset("deadbeef")));
    assert_eq!(
        parsed
            .block(video)
            .unwrap()
            .asset
            .as_ref()
            .map(|a| a.mime.as_str()),
        Some("video/mp4")
    );
    assert!(parsed.block(audio).unwrap().kind.is_media());
    assert_eq!(parsed.blocks[0].kind, BlockKind::Paragraph);
    assert_eq!(parsed.blocks[0].asset, None);
    assert_eq!(parsed.searchable_text(), "");
}

#[test]
fn replacing_bytes_and_removing_media_keep_the_rest() {
    let mut blocks = CompositeBlocks::with_defaults();
    let image = blocks.append_image(asset("first"));
    let code = blocks.append_code("fn main() {}");
    blocks
        .set_block_asset(
            image,
            AssetRef {
                hash: "second".into(),
                mime: "image/webp".into(),
            },
        )
        .unwrap();
    assert_eq!(
        blocks
            .block(image)
            .unwrap()
            .asset
            .as_ref()
            .map(|a| a.hash.as_str()),
        Some("second")
    );
    assert_eq!(blocks.block(code).unwrap().text, "fn main() {}");
    blocks.remove(image).unwrap();
    assert_eq!(blocks.media().count(), 0);
    assert_eq!(blocks.block(code).unwrap().text, "fn main() {}");
    assert_eq!(
        blocks.set_block_asset(image, asset("gone")),
        Err(CompositeError::UnknownBlock(image))
    );
}

#[test]
fn malformed_or_future_notes_cannot_be_rewritten() {
    for kind in [SIMPLE_NOTE_KIND, COMPOSITE_KIND] {
        let mut n = note(kind);
        let mut json: serde_json::Value = serde_json::from_slice(&n.content.data).unwrap();
        json["future"] = true.into();
        for data in [
            NodeContent::default(),
            NodeContent::new(NOTE_VERSION + 1, n.content.data.clone()),
            NodeContent::new(NOTE_VERSION, vec![255]),
            encode(&json).unwrap(),
        ] {
            n.content = data.clone();
            assert!(!editable(&n));
            assert!(title(&n).is_none());
            assert!(searchable_text(&n).is_none());
            assert!(set_title(&n, "替换").is_none());
            assert_eq!(n.content, data);
        }
    }
}

#[test]
fn reject_unknown_block_and_asset_fields_and_kinds() {
    let mut n = note(COMPOSITE_KIND);
    let mut blocks = CompositeBlocks::default();
    blocks.append_image(asset("abc"));
    for path in ["/blocks/0", "/blocks/0/asset", "/blocks/0/kind"] {
        let mut json = serde_json::to_value(&blocks).unwrap();
        let section = json.pointer_mut(path).unwrap();
        if section.is_object() {
            section["extra"] = true.into();
        } else {
            *section = "new".into();
        }
        n.content = encode(&json).unwrap();
        assert!(!editable(&n));
        assert!(set_title(&n, "改").is_none());
    }
}

#[test]
fn duplicate_block_ids_and_mismatched_references_fail_on_read_and_write() {
    let mut n = note(COMPOSITE_KIND);
    let base = CompositeBlocks::with_defaults();
    let mut duplicate = base.clone();
    duplicate.blocks.push(base.blocks[0].clone());
    assert_eq!(
        duplicate.validate(),
        Err(CompositeError::DuplicateBlock(base.blocks[0].id))
    );
    let mut missing = base.clone();
    missing.append(BlockKind::Image, "");
    let mut unexpected = base;
    let id = unexpected.blocks[0].id;
    assert_eq!(
        unexpected.set_block_asset(id, asset("abc")),
        Err(CompositeError::AssetMismatch(id))
    );
    unexpected.blocks[0].asset = Some(asset("abc"));
    for blocks in [duplicate, missing, unexpected] {
        assert!(blocks.content().is_none());
        n.content = encode(&blocks).unwrap();
        assert!(blocks_of(&n).is_none());
    }
}

#[test]
fn title_edits_preserve_other_fields_and_never_assign_other_kinds() {
    let mut n = note(COMPOSITE_KIND);
    let mut blocks = blocks_of(&n).unwrap();
    blocks.body = "正文".into();
    blocks.priority = "重要".into();
    blocks.append_code("source");
    n.content = blocks.content().unwrap();
    n.content = set_title(&n, "").unwrap();
    blocks.title.clear();
    assert_eq!(blocks_of(&n), Some(blocks));
    assert_eq!(searchable_text(&n).as_deref(), Some("正文\nsource"));
    n.kind = KindId::from_u128(914);
    assert!(initial_content(n.kind, "x").is_none());
    assert!(set_title(&n, "x").is_none());
    assert!(!editable(&n));
}
