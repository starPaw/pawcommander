//! Quick Look layout and controls shared by the inline and separate viewers.
use super::{
    draw_loading, draw_text, tool_clicked, Codec, Content, Fingerprint, Preview, DEFAULT_TEXT_SIZE,
};
#[cfg(target_os = "macos")]
use super::{metadata, summary};
use crate::{
    i18n::{file_error, text},
    vfs::Location,
};
use eframe::egui;

#[derive(Debug, Default, PartialEq, Eq)]
struct Tools {
    encoding: Option<Codec>,
    text_size: bool,
    #[cfg(target_os = "macos")]
    metadata: bool,
    #[cfg(target_os = "macos")]
    ocr: bool,
    #[cfg(target_os = "macos")]
    summary: bool,
}

#[derive(Default)]
struct Layout {
    paged: bool,
    tools: Tools,
}

impl Layout {
    fn for_content(content: &Content, _local: bool) -> Self {
        let mut layout = Self::default();
        let tools = &mut layout.tools;
        tools.encoding = content.encoding();
        match content {
            Content::Text { .. } | Content::LargeText(_) => {
                layout.paged = matches!(content, Content::LargeText(_));
                tools.text_size = true;
                #[cfg(target_os = "macos")]
                {
                    tools.summary = _local;
                }
            }
            Content::Table(_) => {
                layout.paged = true;
                tools.text_size = true;
            }
            #[cfg(target_os = "macos")]
            Content::Image { .. } => {
                tools.metadata = true;
                tools.ocr = _local;
            }
            #[cfg(target_os = "macos")]
            Content::Pdf(_) => {
                layout.paged = true;
                tools.ocr = _local;
                tools.summary = _local;
            }
            #[cfg(target_os = "macos")]
            Content::Media(_) => {}
            #[cfg(not(target_os = "macos"))]
            Content::Image { .. } => {}
            Content::Directory | Content::Unavailable(_) | Content::TextError(..) => {}
        }
        layout
    }
}

impl Preview {
    /// Only the active viewer may consume shortcuts shared with the file list.
    pub(crate) fn set_quick_look_shortcuts(&mut self, enabled: bool) {
        self.quick_look_shortcuts = enabled;
    }

    fn quick_look_layout(&self, path: &Location) -> Layout {
        if matches!(self.hex, Some(Ok(_))) {
            return Layout {
                paged: true,
                tools: Tools {
                    text_size: true,
                    ..Default::default()
                },
            };
        }
        match &self.result {
            Some(Ok(loaded)) => Layout::for_content(&loaded.content, path.local().is_some()),
            _ => Layout::default(),
        }
    }

    fn quick_look_tools(&mut self, ui: &mut egui::Ui, tools: Tools) -> bool {
        if let Some(actual) = tools.encoding
            && self.encoding_picker(ui, actual)
        {
            return true;
        }
        if tools.text_size {
            ui.separator();
            text_size_controls(ui, &mut self.text_size);
        }
        #[cfg(target_os = "macos")]
        {
            if tools.metadata || tools.ocr {
                ui.separator();
            }
            if tools.metadata {
                ui.toggle_value(&mut self.show_metadata, text!("Метаданные"));
            }
            if self.summary.is_none() {
                if tools.summary && ui.button(text!("Локальное резюме")).clicked() {
                    self.ocr = None;
                    self.summary = Some(Box::new(summary::Panel::check(ui.ctx())));
                } else if tools.ocr {
                    self.ocr
                        .get_or_insert_with(Default::default)
                        .open_button(ui);
                }
            }
        }
        false
    }

    pub fn show_quick_look(
        &mut self,
        ui: &mut egui::Ui,
        path: &Location,
        fingerprint: Fingerprint,
    ) {
        let changed_path = self.target.as_ref().map(|target| &target.location) != Some(path);
        let compact = ui.available_width() < 680.0 && ui.available_height() < 340.0;
        let (paged, changed_encoding) = ui
            .horizontal_wrapped(|ui| {
                ui.spacing_mut().button_padding = egui::vec2(8.0, 4.0);
                ui.spacing_mut().item_spacing.x = 5.0;
                if !path.is_archive() {
                    let previous = self.hex_mode;
                    ui.selectable_value(&mut self.hex_mode, false, text!("Предпросмотр"));
                    ui.selectable_value(&mut self.hex_mode, true, "Hex");
                    if self.hex_mode != previous {
                        self.refresh();
                    }
                }
                self.update(ui.ctx(), Some(path), Some(fingerprint));
                let layout = self.quick_look_layout(path);
                if compact && layout.tools != Tools::default() {
                    ui.separator();
                    ui.toggle_value(&mut self.compact_tools_open, text!("Инструменты"));
                    if !self.compact_tools_open {
                        return (layout.paged, false);
                    }
                }
                (layout.paged, self.quick_look_tools(ui, layout.tools))
            })
            .inner;
        ui.separator();
        if changed_encoding {
            return;
        }
        // Paged readers and the summary panel have their own controls. In a
        // short window let those rows scroll out of the way to reach the document.
        #[cfg(target_os = "macos")]
        let paged = paged || self.summary.is_some();
        if ui.available_height() < 245.0 && paged {
            egui::ScrollArea::vertical()
                .id_salt(("quick-look-page", self.generation))
                .min_scrolled_height(0.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.set_height(380.0);
                    self.quick_look_content(ui, path, fingerprint, changed_path);
                });
        } else {
            self.quick_look_content(ui, path, fingerprint, changed_path);
        }
    }

    fn quick_look_content(
        &mut self,
        ui: &mut egui::Ui,
        path: &Location,
        fingerprint: Fingerprint,
        changed_path: bool,
    ) {
        #[cfg(not(target_os = "macos"))]
        let _ = (path, fingerprint);
        let font_size = f32::from(self.text_size);
        if let Some(hex) = &mut self.hex {
            match hex {
                Ok(document) => {
                    ui.push_id(("hex", self.generation), |ui| document.show(ui, font_size));
                }
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, file_error(error));
                }
            }
            return;
        }
        self.upload_texture(ui.ctx());
        let image_shortcuts = self.quick_look_shortcuts && !self.text_input(ui.ctx());
        if let Some(Ok(loaded)) = &mut self.result {
            #[cfg(target_os = "macos")]
            if let Some(local) = path.local() {
                if let Some(panel) = &mut self.summary {
                    if panel.show(ui, local, fingerprint, loaded.content.encoding()) {
                        self.summary = None;
                        ui.ctx().request_repaint();
                    }
                    return;
                }
                if let Content::Pdf(document) = &mut loaded.content {
                    // Opening a summary drops the OCR panel. A collapsed toolbar
                    // may leave it absent when the user returns to the PDF.
                    if let Some(panel) = &mut self.ocr {
                        let page = panel.show(ui, local, fingerprint);
                        document.set_ocr(panel.open(), page);
                    } else {
                        document.set_ocr(false, None);
                    }
                }
            }
            match &mut loaded.content {
                Content::Table(table) => {
                    ui.push_id(("table-preview", self.generation), |ui| {
                        table.show(ui, font_size)
                    });
                    return;
                }
                Content::LargeText(document) => {
                    ui.push_id(("large-text", self.generation), |ui| {
                        document.show(ui, font_size)
                    });
                    return;
                }
                #[cfg(target_os = "macos")]
                Content::Pdf(document) => {
                    ui.push_id(("pdf-preview", self.generation), |ui| {
                        document.show(ui, self.quick_look_shortcuts)
                    });
                    return;
                }
                #[cfg(target_os = "macos")]
                Content::Media(player) => {
                    ui.push_id(("media-preview", self.generation), |ui| {
                        player.show(ui, &self.cancel)
                    });
                    return;
                }
                Content::Image {
                    original_size,
                    #[cfg(target_os = "macos")]
                    exif,
                    ..
                } => {
                    #[cfg(target_os = "macos")]
                    if self.show_metadata || self.ocr.as_ref().is_some_and(|panel| panel.open()) {
                        egui::ScrollArea::vertical()
                            .id_salt(("image-details", self.generation))
                            .max_height((ui.available_height() * 0.45).clamp(0.0, 200.0))
                            .min_scrolled_height(0.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                if let Some(local) = path.local()
                                    && let Some(panel) = &mut self.ocr
                                {
                                    panel.show(ui, local, fingerprint);
                                }
                                if self.show_metadata {
                                    metadata::show_image(ui, *original_size, exif.as_deref());
                                }
                            });
                    }
                    if let Some(texture) = &self.texture {
                        self.image_view
                            .show(ui, texture, *original_size, image_shortcuts);
                    }
                    return;
                }
                _ => {}
            }
        }
        let mut scroll = egui::ScrollArea::vertical().id_salt((
            "quick-look-content",
            self.generation,
            self.text.revision,
        ));
        if changed_path {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll
            .auto_shrink([false, false])
            .show(ui, |ui| match &self.result {
                None => draw_loading(ui),
                Some(Err(error)) => {
                    ui.colored_label(ui.visuals().error_fg_color, file_error(error));
                }
                Some(Ok(loaded)) => match &loaded.content {
                    Content::Text {
                        body,
                        truncated,
                        code,
                        markup,
                        ..
                    } => {
                        ui.push_id(self.generation, |ui| {
                            draw_text(
                                ui,
                                body,
                                *truncated,
                                code,
                                markup.as_ref(),
                                &mut self.text,
                                font_size,
                            )
                        });
                    }
                    Content::Unavailable(error) => {
                        ui.label(file_error(error));
                    }
                    Content::TextError(_, error) => {
                        ui.colored_label(ui.visuals().error_fg_color, file_error(error));
                    }
                    Content::Directory => {
                        ui.label(&loaded.kind);
                    }
                    Content::Image { .. } | Content::Table(_) | Content::LargeText(_) => {}
                    #[cfg(target_os = "macos")]
                    Content::Pdf(_) | Content::Media(_) => {}
                },
            });
    }
}

fn text_size_controls(ui: &mut egui::Ui, size: &mut u8) {
    let smaller = ui.add_enabled(*size > 10, egui::Button::new("A−"));
    let reset = ui.button(size.to_string());
    let larger = ui.add_enabled(*size < 30, egui::Button::new("A+"));
    if tool_clicked(smaller, text!("Уменьшить текст"), "") {
        *size -= 2;
    } else if tool_clicked(larger, text!("Увеличить текст"), "") {
        *size += 2;
    } else if tool_clicked(reset, text!("Сбросить размер текста"), "") {
        *size = DEFAULT_TEXT_SIZE;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::{table, text_content, TEXT_LIMIT};

    #[test]
    fn quick_look_text_controls_follow_decoding_and_paging() {
        let target = Location::Local("/fixtures/sample.txt".into()).into();
        let broken = text_content(&target, vec![0xff], true, None);
        let layout = Layout::for_content(&broken, true);
        assert!(!layout.paged);
        assert_eq!(
            layout.tools,
            Tools {
                encoding: Some(Codec::Utf8),
                ..Default::default()
            }
        );

        for (size, paged) in [(12, false), (TEXT_LIMIT + 1, true)] {
            let text = text_content(&target, vec![b'a'; size], true, None);
            let layout = Layout::for_content(&text, true);
            assert_eq!(layout.paged, paged);
            assert!(layout.tools.text_size);
            assert_eq!(layout.tools.encoding, Some(Codec::Utf8));
            #[cfg(target_os = "macos")]
            {
                assert!(layout.tools.summary);
                assert!(!Layout::for_content(&text, false).tools.summary);
            }
        }
    }

    #[test]
    fn quick_look_tables_have_paging_and_text_size_but_no_summary() {
        let target = Location::Local("/fixtures/sample.tsv".into()).into();
        let table = Content::Table(Box::new(table::Document::new(
            target,
            table::Separator::Tab,
            Codec::Windows1251,
        )));
        let layout = Layout::for_content(&table, true);
        assert!(layout.paged);
        assert!(layout.tools.text_size);
        assert_eq!(layout.tools.encoding, Some(Codec::Windows1251));
        #[cfg(target_os = "macos")]
        assert!(!layout.tools.summary);
    }

    #[test]
    fn quick_look_has_no_tools_for_a_directory() {
        assert_eq!(
            Layout::for_content(&Content::Directory, true).tools,
            Tools::default()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn quick_look_offers_image_metadata_everywhere_and_ocr_only_locally() {
        let image = Content::Image {
            image: None,
            original_size: [80, 60],
            exif: None,
        };
        for local in [true, false] {
            let layout = Layout::for_content(&image, local);
            assert!(!layout.paged);
            assert_eq!(
                layout.tools,
                Tools {
                    metadata: true,
                    ocr: local,
                    ..Default::default()
                }
            );
        }
    }
}
