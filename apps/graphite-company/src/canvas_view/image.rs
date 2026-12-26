//! File pickers for image nodes and composite media tiles.

use super::CanvasPanel;
use gpui_kit::{Context, PathPromptOptions};
use graphite_notes::BlockKind;
use pg_canvas_ui::node::Capture;
use pg_model::{AttrValue, AttributeTarget, Document, NodeFlags, NodeId, ResolvedCommand as Cmd};

/// Which file types a media pick accepts.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MediaKind {
    Image,
    Video,
    Audio,
}

impl MediaKind {
    fn from_block(kind: BlockKind) -> Option<Self> {
        match kind {
            BlockKind::Image => Some(Self::Image),
            BlockKind::Video => Some(Self::Video),
            BlockKind::Audio => Some(Self::Audio),
            _ => None,
        }
    }

    fn block(self) -> BlockKind {
        match self {
            Self::Image => BlockKind::Image,
            Self::Video => BlockKind::Video,
            Self::Audio => BlockKind::Audio,
        }
    }

    fn prompt(self) -> &'static str {
        let ui = crate::i18n::ui();
        match self {
            Self::Image => ui.image,
            Self::Video => ui.video,
            Self::Audio => ui.audio,
        }
    }

    fn read(self, path: &std::path::Path) -> pg_error::AppResult<(String, Vec<u8>)> {
        match self {
            Self::Image => {
                let (mime, bytes) = pg_storage::read_image(path)?;
                image::load_from_memory(&bytes).map_err(|err| {
                    pg_error::AppError::new(pg_error::ErrorCode::InvalidFile, "cannot decode image")
                        .with_source(err)
                        .with_field("path", path.display().to_string())
                })?;
                Ok((mime, bytes))
            }
            Self::Video => pg_storage::read_video(path),
            Self::Audio => pg_storage::read_audio(path),
        }
    }
}

enum Target {
    Tile(NodeId, crate::node_ui::MediaTarget, MediaKind),
    ImageNode(NodeId),
}

impl CanvasPanel {
    /// Double-click: pick a file for an image node, or replace the bytes of
    /// a composite note's media tile.
    pub(super) fn attach_media(
        &mut self,
        layout: &Document,
        position: (f32, f32),
        cx: &mut Context<Self>,
    ) -> bool {
        let target = {
            let state = self.state.read(cx);
            if state.create_kind != crate::app_state::CreateKind::None
                || state.tool.tool() != pg_interaction::ToolKind::Select
            {
                return false;
            }
            let at = state.screen_to_world(position.0, position.1);
            let view = self.editor.view.clone();
            if let Some((id, block, kind)) = crate::node_ui::media_at(layout, at, &view)
                && let Some(kind) = MediaKind::from_block(kind)
            {
                Target::Tile(id, crate::node_ui::MediaTarget::Replace(block), kind)
            } else if let Some(id) = pg_interaction::tool::hit_test(layout, at)
                && layout.nodes().get(id).is_some_and(|n| {
                    n.kind.get().as_u128() == crate::node_registry::IMAGE
                        && !n.flags.contains(NodeFlags::LOCKED)
                })
            {
                Target::ImageNode(id)
            } else {
                return false;
            }
        };
        match target {
            Target::Tile(id, replace, kind) => {
                self.pick_media_file(id, kind, replace, cx);
                true
            }
            Target::ImageNode(id) => self.attach_image_file(layout, id, cx),
        }
    }

    /// Pick an image and store it on an image node's attributes.
    fn attach_image_file(&mut self, doc: &Document, id: NodeId, cx: &mut Context<Self>) -> bool {
        let Some(capture) = Capture::begin(doc, id, ()) else {
            return false;
        };
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(crate::i18n::ui().image.into()),
        });
        let state = self.state.clone();
        cx.spawn(async move |_, cx| {
            let selected = match result.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Err(e)) => {
                    log::warn!("image picker: {e}");
                    return;
                }
                _ => return,
            };
            let Some(path) = selected.into_iter().next() else {
                return;
            };
            let image = cx
                .background_executor()
                .spawn(async move {
                    let (mime, bytes) = pg_storage::read_image(&path)?;
                    image::load_from_memory(&bytes).map_err(|err| {
                        pg_error::AppError::new(
                            pg_error::ErrorCode::InvalidFile,
                            "cannot decode image",
                        )
                        .with_source(err)
                        .with_field("path", path.display().to_string())
                    })?;
                    Ok::<_, pg_error::AppError>((mime, bytes))
                })
                .await;
            cx.update(|cx| {
                state.update(cx, |s, ctx| {
                    if capture.release(&s.engine).is_none() {
                        return;
                    }
                    match image {
                        Ok((mime, bytes)) => {
                            let asset = s.engine.put_asset(&mime, &bytes);
                            s.submit_payloads(
                                [("asset_hash", asset.hash), ("mime", asset.mime)]
                                    .into_iter()
                                    .map(|(key, value)| Cmd::SetAttribute {
                                        target: AttributeTarget::Node(id),
                                        key: key.into(),
                                        value: AttrValue::Str(value),
                                    })
                                    .collect(),
                            );
                        }
                        Err(err) => s.edit_error = Some(crate::ui_error::UiError::from(err)),
                    }
                    ctx.notify();
                })
            });
        })
        .detach();
        true
    }

    /// Pick a media file of `kind` and append it to (or replace bytes in) a
    /// composite note's media strip. One undo unit per pick.
    pub(super) fn pick_media_file(
        &mut self,
        node: NodeId,
        kind: MediaKind,
        target: crate::node_ui::MediaTarget,
        cx: &mut Context<Self>,
    ) {
        let doc = &self.state.read(cx).engine;
        if !doc
            .nodes()
            .get(node)
            .is_some_and(|n| target.accepts(n, kind.block()))
        {
            return;
        }
        let Some(capture) = Capture::begin(doc, node, ()) else {
            return;
        };
        let result = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(kind.prompt().into()),
        });
        let state = self.state.clone();
        cx.spawn(async move |_, cx| {
            let selected = match result.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Err(e)) => {
                    log::warn!("media picker: {e}");
                    return;
                }
                _ => return,
            };
            let Some(path) = selected.into_iter().next() else {
                return;
            };
            let picked = cx
                .background_executor()
                .spawn(async move { kind.read(&path) })
                .await;
            cx.update(|cx| {
                state.update(cx, |s, ctx| {
                    if capture.release(&s.engine).is_none()
                        || !s
                            .engine
                            .nodes()
                            .get(node)
                            .is_some_and(|n| target.accepts(n, kind.block()))
                    {
                        return;
                    }
                    match picked {
                        Ok((mime, bytes)) => {
                            let asset = s.engine.put_asset(&mime, &bytes);
                            crate::node_ui::apply_media_asset(s, node, kind.block(), asset, target);
                            s.selection.select(node);
                        }
                        Err(err) => s.edit_error = Some(crate::ui_error::UiError::from(err)),
                    }
                    ctx.notify();
                })
            });
        })
        .detach();
    }
}
