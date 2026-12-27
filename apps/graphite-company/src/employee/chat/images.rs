//! User image attachments for the employee chat composer.

use super::super::EmployeeView;
use base64::Engine as _;
use gpui_kit::{
    AnyElement, ClipboardEntry, ClipboardItem, Context, Image, ImageFormat, ObjectFit,
    PathPromptOptions, StyledImage, Window,
    component::{ActiveTheme, h_flex},
    div, img,
    prelude::*,
    px,
};
use image::{ExtendedColorType, ImageEncoder as _, codecs::png::PngEncoder};
use pg_agent_core::ModelImage;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

const MAX_SIDE: u32 = 1600;
const MAX_ATTACHMENTS: usize = 4;
const MAX_INPUT_BYTES: u64 = 24 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct ChatImage {
    pub(super) model: ModelImage,
    pub(super) preview: Arc<Image>,
}

fn decode_image(bytes: &[u8]) -> Result<ChatImage, String> {
    let image = image::load_from_memory(bytes).map_err(|error| format!("无法读取图片：{error}"))?;
    let resized = if image.width() > MAX_SIDE || image.height() > MAX_SIDE {
        image.resize(MAX_SIDE, MAX_SIDE, image::imageops::FilterType::Lanczos3)
    } else {
        image
    };
    let rgba = resized.to_rgba8();
    let (width, height) = rgba.dimensions();
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(rgba.as_raw(), width, height, ExtendedColorType::Rgba8)
        .map_err(|error| format!("无法编码图片：{error}"))?;
    let data = base64::engine::general_purpose::STANDARD.encode(&png);
    Ok(ChatImage {
        model: ModelImage::new("image/png", data),
        preview: Arc::new(Image::from_bytes(ImageFormat::Png, png)),
    })
}

pub(super) fn from_model(image: &ModelImage) -> Result<ChatImage, String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&image.data)
        .map_err(|error| format!("图片数据无效：{error}"))?;
    decode_image(&bytes)
}

fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
            )
        })
}

fn load_path(path: &Path) -> Result<ChatImage, String> {
    let metadata = std::fs::metadata(path).map_err(|error| format!("读取图片失败：{error}"))?;
    if metadata.len() > MAX_INPUT_BYTES {
        return Err(format!(
            "图片过大（上限 {} MB）",
            MAX_INPUT_BYTES / 1024 / 1024
        ));
    }
    let bytes = std::fs::read(path).map_err(|error| format!("读取图片失败：{error}"))?;
    decode_image(&bytes)
}

fn load_paths(paths: Vec<PathBuf>) -> Result<Vec<ChatImage>, String> {
    let mut images = Vec::new();
    let mut first_error = None;
    for path in paths {
        if !is_image_path(&path) {
            continue;
        }
        match load_path(&path) {
            Ok(image) => images.push(image),
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(format!("{}：{error}", path.display()));
                }
            }
        }
    }
    if images.is_empty()
        && let Some(error) = first_error
    {
        return Err(error);
    }
    Ok(images)
}

pub(super) fn images_from_clipboard(item: &ClipboardItem) -> Vec<ChatImage> {
    let mut images = Vec::new();
    for entry in item.entries() {
        match entry {
            ClipboardEntry::Image(image) => match decode_image(image.bytes()) {
                Ok(image) => images.push(image),
                Err(error) => {
                    log::warn!(target: "employee.chat", "clipboard image rejected: {error}");
                }
            },
            ClipboardEntry::ExternalPaths(paths) => {
                if let Ok(loaded) = load_paths(paths.0.iter().cloned().collect()) {
                    images.extend(loaded);
                }
            }
            ClipboardEntry::String(_) => {}
        }
    }
    images
}

impl EmployeeView {
    pub(super) fn pick_chat_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.streaming {
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let loaded = cx
                .background_executor()
                .spawn(async move { load_paths(paths) })
                .await;
            let _ = this.update_in(cx, |view, _, cx| match loaded {
                Ok(images) if !images.is_empty() => view.add_chat_images(images, cx),
                Ok(_) => {}
                Err(error) => {
                    view.chat.error = Some(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn add_chat_images(&mut self, images: Vec<ChatImage>, cx: &mut Context<Self>) {
        if self.chat.streaming {
            return;
        }
        let mut full = false;
        for image in images {
            if self.chat.attachments.len() >= MAX_ATTACHMENTS {
                full = true;
                break;
            }
            self.chat.attachments.push(image);
        }
        if full {
            self.chat.error = Some(format!("每条消息最多附加 {MAX_ATTACHMENTS} 张图片"));
        } else {
            self.chat.error = None;
        }
        cx.notify();
    }

    pub(super) fn remove_chat_attachment(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.chat.attachments.len() {
            self.chat.attachments.remove(index);
            cx.notify();
        }
    }

    pub(super) fn chat_attachment_strip(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.chat.attachments.is_empty() {
            return None;
        }
        let theme = cx.theme();
        let mut strip = h_flex().w_full().flex_wrap().gap_2();
        for (index, attachment) in self.chat.attachments.iter().enumerate() {
            strip = strip.child(
                div()
                    .relative()
                    .size(px(68.))
                    .rounded(px(9.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        img(attachment.preview.clone())
                            .w(px(68.))
                            .h(px(68.))
                            .object_fit(ObjectFit::Cover),
                    )
                    .child(
                        div()
                            .id(("chat-remove-image", index))
                            .absolute()
                            .top(px(3.))
                            .right(px(3.))
                            .size(px(18.))
                            .rounded(px(9.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(theme.danger)
                            .text_color(theme.primary_foreground)
                            .text_size(px(12.))
                            .child("×")
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.remove_chat_attachment(index, cx)
                            })),
                    ),
            );
        }
        Some(strip.into_any_element())
    }
}
