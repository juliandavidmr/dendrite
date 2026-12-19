//! Image blocks: lossless insertion (paste, file drop, `/image` picker), rendering from the
//! asset store, and width resizing. Resizing only changes `width_pct`; the stored bytes are
//! never re-encoded or resampled.

use std::{path::PathBuf, sync::Arc};

use gpui::{
    AnyElement, ClipboardEntry, Context, CursorStyle, DragMoveEvent, EmptyView, ExternalPaths,
    ImageFormat, PathPromptOptions, SharedString, Window, div, img, prelude::*, px, relative,
};
use gpui_component::tooltip::Tooltip;
use notes_domain::{Block, BlockId, BlockKind, clamp_image_width_pct};

use super::{Editor, theme};

/// Drag payload for an image's resize handle.
#[derive(Clone, Copy, Debug)]
pub(super) struct ImageResizeDrag {
    pub block_id: BlockId,
}

#[derive(Clone)]
pub(super) struct LoadedImage {
    pub image: Arc<gpui::Image>,
    /// Natural size in pixels; `0` when unknown (SVG without intrinsic size).
    pub width: u32,
    pub height: u32,
}

fn gpui_format(format: &str) -> Option<ImageFormat> {
    Some(match format {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "webp" => ImageFormat::Webp,
        "gif" => ImageFormat::Gif,
        "svg" => ImageFormat::Svg,
        "bmp" => ImageFormat::Bmp,
        "tif" | "tiff" => ImageFormat::Tiff,
        _ => return None,
    })
}

/// File name without extension, used as the image's alt text.
fn alt_from_path(path: &std::path::Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl Editor {
    /// Decoded-once handle for an asset, cached per hash for the session.
    fn loaded_image(&mut self, hash: &str) -> Option<LoadedImage> {
        if let Some(cached) = self.blocks.images.get(hash) {
            return cached.clone();
        }
        let loaded = self
            .state
            .image_asset(hash)
            .ok()
            .flatten()
            .and_then(|asset| {
                let format = gpui_format(&asset.meta.format)?;
                Some(LoadedImage {
                    image: Arc::new(gpui::Image::from_bytes(format, asset.bytes)),
                    width: asset.meta.width,
                    height: asset.meta.height,
                })
            });
        self.blocks.images.insert(hash.to_owned(), loaded.clone());
        loaded
    }

    /// Stores each image losslessly and inserts it as a block at `anchor`: an empty text
    /// block is replaced, otherwise images go right after it. Typing continues below.
    pub(super) fn insert_images(
        &mut self,
        images: Vec<(Vec<u8>, String)>,
        anchor: Option<BlockId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut stored = Vec::new();
        let mut failed = 0usize;
        let mut last_error = None;
        for (bytes, alt) in images {
            match self.state.store_image(&bytes) {
                Ok(meta) => stored.push((meta, alt)),
                Err(error) => {
                    failed += 1;
                    last_error = Some(error.to_string());
                }
            }
        }
        if stored.is_empty() {
            if let Some(error) = last_error {
                self.status.set_error(error);
            }
            cx.notify();
            return;
        }
        self.push_block_undo();
        let doc = &mut self.blocks.doc;
        let anchor = anchor.filter(|id| doc.get(*id).is_some());
        let mut replace = anchor.filter(|id| {
            doc.get(*id)
                .is_some_and(|b| b.is_text_block() && b.plain_text().trim().is_empty())
        });
        let mut after = anchor.or_else(|| doc.blocks.last().map(|b| b.id));
        for (meta, alt) in stored {
            let block = Block::image(meta.hash, meta.format, alt);
            let id = match replace.take() {
                Some(id) => {
                    if let Some(target) = doc.get_mut(id) {
                        target.kind = block.kind;
                        target.color = None;
                    }
                    id
                }
                None => doc.insert_block_after(after, block),
            };
            after = Some(id);
        }
        // Keep a text block below the last image so typing continues somewhere visible.
        let last = after.expect("at least one image was inserted");
        let next_is_text = doc
            .index_of(last)
            .and_then(|i| doc.blocks.get(i + 1))
            .is_some_and(|b| b.is_text_block());
        let next = if next_is_text {
            let i = doc.index_of(last).unwrap_or_default();
            doc.blocks[i + 1].id
        } else {
            doc.insert_block_after(Some(last), Block::paragraph(""))
        };
        self.focus_block(next, Some(0), window, cx);
        self.commit_block_document(window, cx);
        if failed > 0 {
            self.status.set_error(format!(
                "{failed} file(s) skipped: {}",
                last_error.unwrap_or_default()
            ));
        }
    }

    /// Images on the clipboard (screenshots, "Copy image" in a browser). Empty when the
    /// clipboard also carries real text: spreadsheets and rich-text apps put a picture of
    /// copied cells next to the text, and the text is what the user means to paste.
    pub(super) fn clipboard_images(cx: &mut Context<Self>) -> Vec<(Vec<u8>, String)> {
        let Some(item) = cx.read_from_clipboard() else {
            return Vec::new();
        };
        let text = item.text().unwrap_or_default();
        let text = text.trim();
        // A lone URL often accompanies a copied image; anything else is text to paste.
        if !text.is_empty() && text.contains(char::is_whitespace) {
            return Vec::new();
        }
        if !text.is_empty() && !text.contains("://") {
            return Vec::new();
        }
        item.entries()
            .iter()
            .filter_map(|entry| match entry {
                ClipboardEntry::Image(image) => Some((image.bytes.clone(), String::new())),
                _ => None,
            })
            .collect()
    }

    /// Reads dropped or picked files off the UI thread, then inserts them.
    pub(super) fn insert_image_files(
        &mut self,
        paths: Vec<PathBuf>,
        anchor: Option<BlockId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let read = cx.background_executor().spawn(async move {
            paths
                .into_iter()
                .filter_map(|path| Some((std::fs::read(&path).ok()?, alt_from_path(&path))))
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let images = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.insert_images(images, anchor, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn handle_dropped_paths(
        &mut self,
        paths: &ExternalPaths,
        anchor: Option<BlockId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.insert_image_files(paths.paths().to_vec(), anchor, window, cx);
    }

    /// Opens the system picker and inserts the chosen images at `anchor`.
    pub(super) fn pick_images(
        &mut self,
        anchor: Option<BlockId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Insert Image".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.insert_image_files(paths, anchor, window, cx);
            });
        })
        .detach();
    }

    /// Commits the width chosen with the resize handle as one undoable edit.
    pub(super) fn finish_image_resize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, pct)) = self.blocks.image_resize.take() else {
            return;
        };
        let current = match self.blocks.doc.get(id).map(|b| &b.kind) {
            Some(BlockKind::Image { width_pct, .. }) => *width_pct,
            _ => return,
        };
        if current == Some(pct) {
            cx.notify();
            return;
        }
        self.push_block_undo();
        if self.blocks.doc.set_image_width(id, Some(pct)) {
            self.commit_block_document(window, cx);
        }
    }

    fn reset_image_width(&mut self, id: BlockId, window: &mut Window, cx: &mut Context<Self>) {
        self.blocks.image_resize = None;
        self.push_block_undo();
        if self.blocks.doc.set_image_width(id, None) {
            self.commit_block_document(window, cx);
            self.status.set_info("Image reset to its natural size");
        }
    }

    pub(super) fn render_image_block(
        &mut self,
        index: usize,
        block_id: BlockId,
        asset: &str,
        alt: &str,
        width_pct: Option<u8>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let loaded = self.loaded_image(asset);
        let live = self
            .blocks
            .image_resize
            .filter(|(id, _)| *id == block_id)
            .map(|(_, pct)| pct);
        let pct = live.or(width_pct);
        let selected = self.blocks.selected_blocks.contains(&block_id);
        let group = SharedString::from(format!("blk-img-{index}"));

        let container = div()
            .id(("blk-img", index))
            .w_full()
            .py_1()
            // The container spans the text column, so its bounds give the width percentage.
            .on_drag_move(cx.listener(
                move |this, drag: &DragMoveEvent<ImageResizeDrag>, _, cx| {
                    if drag.drag(cx).block_id != block_id {
                        return;
                    }
                    let column = f32::from(drag.bounds.size.width);
                    if column <= 0. {
                        return;
                    }
                    let x = f32::from(drag.event.position.x - drag.bounds.origin.x);
                    let pct =
                        clamp_image_width_pct((x / column * 100.).round().clamp(0., 255.) as u8);
                    if this.blocks.image_resize != Some((block_id, pct)) {
                        this.blocks.image_resize = Some((block_id, pct));
                        cx.notify();
                    }
                },
            ));

        let Some(loaded) = loaded else {
            return container
                .child(
                    div()
                        .id(("blk-img-missing", index))
                        .px_3()
                        .py_4()
                        .rounded(px(theme::RADIUS_MD))
                        .border_1()
                        .border_dashed()
                        .border_color(theme::border_strong())
                        .text_sm()
                        .text_color(theme::ink_muted())
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.enter_block_selection(vec![block_id], window, cx);
                        }))
                        .child(if alt.is_empty() {
                            "Image not available on this device".to_owned()
                        } else {
                            format!("Image not available on this device: {alt}")
                        }),
                )
                .into_any_element();
        };

        let frame = div()
            .id(("blk-img-frame", index))
            .group(group.clone())
            .relative()
            .max_w_full()
            .map(|frame| match pct {
                Some(pct) => frame.w(relative(f32::from(pct) / 100.)),
                None if loaded.width > 0 => frame.w(px(loaded.width as f32)),
                None => frame.w_full(),
            })
            // The frame takes the image's proportions, so a narrower image is also shorter
            // instead of sitting in a box sized for the full column.
            .when(loaded.width > 0 && loaded.height > 0, |mut frame| {
                frame.style().aspect_ratio = Some(loaded.width as f32 / loaded.height as f32);
                frame
            })
            .rounded(px(theme::RADIUS_MD))
            .border_2()
            .border_color(if selected {
                theme::drop_target_border()
            } else {
                gpui::transparent_black()
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.enter_block_selection(vec![block_id], window, cx);
            }))
            .child(
                img(loaded.image.clone())
                    .size_full()
                    .rounded(px(theme::RADIUS_SM)),
            )
            .when_some(live, |frame, pct| {
                frame.child(
                    div()
                        .absolute()
                        .top_2()
                        .right_3()
                        .px_1p5()
                        .py_0p5()
                        .rounded(px(theme::RADIUS_SM))
                        .bg(theme::surface_elevated())
                        .shadow(theme::shadow_chip())
                        .text_xs()
                        .text_color(theme::ink())
                        .child(format!("{pct}%")),
                )
            })
            .child(
                div()
                    .id(("blk-img-resize", index))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right(px(-6.))
                    .w(px(12.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor(CursorStyle::ResizeColumn)
                    .tooltip(|window, cx| {
                        Tooltip::new("Drag to resize · double-click for natural size")
                            .build(window, cx)
                    })
                    .on_drag(ImageResizeDrag { block_id }, |_, _, _, cx| {
                        cx.new(|_| EmptyView)
                    })
                    .on_click(
                        cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            cx.stop_propagation();
                            if event.click_count() == 2 {
                                this.reset_image_width(block_id, window, cx);
                            }
                        }),
                    )
                    .child(
                        div()
                            .w(px(4.))
                            .h(px(36.))
                            .max_h_full()
                            .rounded_full()
                            .bg(theme::ink_muted())
                            .border_1()
                            .border_color(theme::canvas())
                            .invisible()
                            .group_hover(group, |s| s.visible())
                            .when(live.is_some(), |s| s.visible()),
                    ),
            );

        container.child(frame).into_any_element()
    }
}
