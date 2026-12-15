use super::CanvasPanel;
use gpui_kit::{Context, PathPromptOptions};
use pg_model::{AttrValue, AttributeTarget, Document, NodeFlags, ResolvedCommand as Cmd};
impl CanvasPanel {
    pub(super) fn attach_image(
        &mut self,
        layout: &Document,
        position: (f32, f32),
        cx: &mut Context<Self>,
    ) -> bool {
        let state = self.state.read(cx);
        if state.create_kind != crate::app_state::CreateKind::None
            || state.tool.tool() != pg_interaction::ToolKind::Select
        {
            return false;
        }
        let at = state.screen_to_world(position.0, position.1);
        let Some(id) = pg_interaction::tool::hit_test(layout, at) else {
            return false;
        };
        if !layout.nodes().get(id).is_some_and(|n| {
            n.kind.get().as_u128() == crate::node_registry::IMAGE
                && !n.flags.contains(NodeFlags::LOCKED)
        }) {
            return false;
        }
        let doc = layout.id;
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
                    image::load_from_memory(&bytes).map_err(|err| err.to_string())?;
                    Ok::<_, String>((mime, bytes))
                })
                .await;
            cx.update(|cx| {
                state.update(cx, |s, ctx| {
                    if s.document.id != doc
                        || !s
                            .document
                            .nodes()
                            .get(id)
                            .is_some_and(|n| !n.flags.contains(NodeFlags::LOCKED))
                    {
                        return;
                    }
                    match image {
                        Ok((mime, bytes)) => {
                            let asset = s.document.assets_mut().put(mime, &bytes);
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
                        Err(err) => s.edit_error = Some(err),
                    }
                    ctx.notify();
                })
            });
        })
        .detach();
        true
    }
}
