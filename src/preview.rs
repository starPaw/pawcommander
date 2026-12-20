#[cfg(test)]
use crate::test_ui::ContextExt as _;
mod code;
pub(crate) mod encoding;
#[cfg(target_os = "macos")]
pub(crate) mod helper;
mod hex;
mod image_view;
mod large_text;
mod markup;
#[cfg(target_os = "macos")]
mod media;
#[cfg(target_os = "macos")]
mod metadata;
#[cfg(target_os = "macos")]
pub(crate) use metadata::import_fields;
#[cfg(target_os = "macos")]
pub(crate) mod ocr;
#[cfg(target_os = "macos")]
mod pdf;
#[cfg(target_os = "macos")]
pub(crate) mod pdf_builder;
mod read_worker;
mod results;
mod source;
#[cfg(target_os = "macos")]
pub(crate) mod summary;
mod table;

use self::encoding::Codec;
use self::source::Target;
use crate::file_error::{
    AccessAction, AccessError, ImagePreviewError, MutationError, PreviewError, PreviewWorkerError,
    PreviewWorkerKind, TextDecodeError,
};
#[cfg(target_os = "macos")]
use crate::file_error::{PdfAction, PdfError, PdfProblem};
use crate::i18n::{file_error, text};
use crate::operations::{Cancellation, TransferError};
use crate::vfs::{self, Location};
use std::{
    fs::{self, File},
    io::Cursor,
    path::Path,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::SystemTime,
};

use crate::{
    icons::{self, Icon},
    theme::Palette,
};
use chrono::{DateTime, Local};
use eframe::egui::{self, RichText};
#[cfg(test)]
pub(crate) use hex::check_sftp_hex;
#[cfg(test)]
pub(crate) use large_text::check_sftp_large_text;
#[cfg(target_os = "macos")]
pub(crate) use media::{run_media_worker, MEDIA_WORKER_ARG};
#[cfg(target_os = "macos")]
pub(crate) use pdf::{run_pdf_worker, PDF_WORKER_ARG};
#[cfg(all(test, target_os = "macos"))]
pub(crate) use tests::{check_sftp_image_metadata, photo_fixture};

const DEFAULT_TEXT_SIZE: u8 = 14;
const TEXT_LIMIT: usize = 32 * 1024;
const IMAGE_LIMIT: u64 = 20 * 1024 * 1024;
const IMAGE_EDGE_LIMIT: u32 = 8192;

struct Request {
    generation: u64,
    target: Target,
    context: egui::Context,
    viewport: egui::ViewportId,
    cancel: Cancellation,
    encoding: Option<Codec>,
}

struct Response {
    generation: u64,
    result: Result<Loaded, TransferError>,
}

struct Loaded {
    kind: String,
    size: Option<u64>,
    modified: String,
    is_dir: bool,
    content: Content,
}

enum Content {
    Directory,
    Text {
        encoding: Codec,
        body: String,
        truncated: bool,
        code: code::Code,
        markup: Option<markup::Document>,
    },
    Image {
        image: Option<egui::ColorImage>,
        original_size: [u32; 2],
        #[cfg(target_os = "macos")]
        exif: Option<Box<metadata::Exif>>,
    },
    #[cfg(target_os = "macos")]
    Pdf(Box<pdf::Document>),
    #[cfg(target_os = "macos")]
    Media(Box<media::Player>),
    Table(Box<table::Document>),
    LargeText(Box<large_text::Document>),
    TextError(Codec, TransferError),
    Unavailable(TransferError),
}

impl Content {
    fn encoding(&self) -> Option<Codec> {
        match self {
            Self::Text { encoding, .. } | Self::TextError(encoding, _) => Some(*encoding),
            Self::Table(document) => Some(document.encoding()),
            Self::LargeText(document) => Some(document.encoding()),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Default))]
pub(crate) struct Fingerprint {
    size: u64,
    modified: Option<SystemTime>,
    // APFS edits and replacements can preserve the byte count and mtime.
    #[cfg(target_os = "macos")]
    local_file: Option<crate::fs_ops::LocalFileIdentity>,
}

impl From<&vfs::FileEntry> for Fingerprint {
    fn from(entry: &vfs::FileEntry) -> Self {
        Self {
            size: entry.size,
            modified: entry.modified,
            #[cfg(target_os = "macos")]
            local_file: entry.metadata.local_file,
        }
    }
}

/// A read-only preview with one background reader and a bounded image decoder.
pub struct Preview {
    reader: Option<PreviewReader>,
    result_check: Option<Box<results::Check>>,
    quick_look: bool,
    target: Option<Target>,
    generation: u64,
    result: Option<Result<Loaded, TransferError>>,
    texture: Option<egui::TextureHandle>,
    image_view: image_view::ImageView,
    #[cfg(target_os = "macos")]
    show_metadata: bool,
    compact_tools_open: bool,
    text_size: u8,
    text: TextView,
    encoding: Option<Codec>,
    dirty: bool,
    hex_mode: bool,
    hex: Option<Result<Box<hex::Document>, TransferError>>,
    #[cfg(target_os = "macos")]
    ocr: Option<Box<ocr::Panel>>,
    #[cfg(target_os = "macos")]
    summary: Option<Box<summary::Panel>>,
    fingerprint: Option<Fingerprint>,
    cancel: Cancellation,
}

#[derive(Clone, Copy)]
enum PreviewMode {
    Details,
    QuickLook { texture_limit: usize },
}

impl PreviewMode {
    fn quick_look(self) -> bool {
        matches!(self, Self::QuickLook { .. })
    }

    fn image_size(self, source: [u32; 2]) -> [u32; 2] {
        // An RGBA texture occupies at most 32 MiB, even on a large display.
        const MAX_PIXELS: f64 = 8_388_608.0;
        let edge = match self {
            Self::Details => 1200,
            Self::QuickLook { texture_limit } => texture_limit.clamp(1, 4096) as u32,
        };
        let [w, h] = source.map(f64::from);
        let scale = (f64::from(edge) / w.max(h))
            .min((MAX_PIXELS / (w * h)).sqrt())
            .min(1.0);
        [w, h].map(|v| ((v * scale) as u32).max(1))
    }
}

struct PreviewReader {
    requests: Sender<Request>,
    responses: Receiver<Response>,
}

impl PreviewReader {
    fn start(mode: PreviewMode) -> std::io::Result<Self> {
        let (requests, receiver) = mpsc::channel::<Request>();
        let (sender, responses) = mpsc::channel();
        thread::Builder::new()
            .name("pawcommander-preview".into())
            .spawn(move || {
                while let Ok(mut request) = receiver.recv() {
                    // Fast navigation should not queue a read for every visited item.
                    while let Ok(newer) = receiver.try_recv() {
                        request = newer;
                    }
                    if request.cancel.is_requested() {
                        continue;
                    }
                    let result =
                        load_location(&request.target, &request.cancel, mode, request.encoding);
                    if request.cancel.is_requested() {
                        continue;
                    }
                    if sender
                        .send(Response {
                            generation: request.generation,
                            result,
                        })
                        .is_err()
                    {
                        break;
                    }
                    request.context.request_repaint_of(request.viewport);
                }
            })?;
        Ok(Self {
            requests,
            responses,
        })
    }
}

#[derive(Default)]
struct TextView {
    find: code::Find,
    source: bool,
    revision: u64,
}

impl Preview {
    pub fn new() -> Self {
        Self::with_quick_look(false)
    }

    pub(crate) fn new_quick_look() -> Self {
        Self::with_quick_look(true)
    }

    fn with_quick_look(quick_look: bool) -> Self {
        Self {
            reader: None,
            result_check: None,
            quick_look,
            target: None,
            generation: 0,
            result: None,
            texture: None,
            image_view: image_view::ImageView::default(),
            #[cfg(target_os = "macos")]
            show_metadata: false,
            compact_tools_open: false,
            text_size: DEFAULT_TEXT_SIZE,
            text: TextView::default(),
            encoding: None,
            dirty: false,
            hex_mode: false,
            hex: None,
            #[cfg(target_os = "macos")]
            ocr: None,
            #[cfg(target_os = "macos")]
            summary: None,
            fingerprint: None,
            cancel: Cancellation::default(),
        }
    }

    /// Call after an operation that changes the selected file without changing its path.
    pub fn refresh(&mut self) {
        self.dirty = true;
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        path: Option<&Location>,
        fingerprint: Option<Fingerprint>,
    ) {
        self.update(ui.ctx(), path, fingerprint);
        let muted = Palette::from_ctx(ui.ctx()).muted;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(crate::i18n::text!("СВЕДЕНИЯ"))
                    .size(11.0)
                    .strong()
                    .color(muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .add_enabled_ui(path.is_some(), |ui| {
                        icons::compact_button(
                            ui,
                            Icon::Refresh,
                            crate::i18n::text!("Обновить предпросмотр"),
                            false,
                        )
                    })
                    .inner
                    .clicked()
                {
                    self.target = path.cloned().map(Target::from);
                    self.refresh();
                    ui.ctx().request_repaint();
                }
            });
        });
        ui.add_space(12.0);
        if let Some(path) = path {
            self.upload_texture(ui.ctx());
            self.show_details(ui, path);
        } else {
            ui.add_space(45.0);
            draw_icon(ui, false, "");
            ui.add_space(18.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(crate::i18n::text!("Ничего не выбрано")).strong());
                ui.add_space(6.0);
                ui.label(
                    RichText::new(crate::i18n::text!(
                        "Выберите файл или папку,\nчтобы увидеть подробности.",
                    ))
                    .color(muted),
                );
            });
        }
    }

    pub fn show_quick_look(
        &mut self,
        ui: &mut egui::Ui,
        path: &Location,
        fingerprint: Fingerprint,
    ) {
        let changed_path = self.target.as_ref().map(|target| &target.location) != Some(path);
        let compact = ui.available_width() < 680.0 && ui.available_height() < 340.0;
        let changed_encoding = ui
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
                if compact && self.has_quick_look_tools(path) {
                    ui.separator();
                    ui.toggle_value(&mut self.compact_tools_open, text!("Инструменты"));
                    if !self.compact_tools_open {
                        return false;
                    }
                }
                self.quick_look_tools(ui, path)
            })
            .inner;
        ui.separator();
        if changed_encoding {
            return;
        }
        // Paged readers have their own navigation and search rows. In a short
        // window let those rows scroll out of the way to reach the document.
        if ui.available_height() < 245.0 && self.paged_view() {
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
        let typing = self.text_input(ui.ctx());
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
                if let Content::Pdf(document) = &mut loaded.content
                    && let Some(panel) = &mut self.ocr
                {
                    let page = panel.show(ui, local, fingerprint);
                    document.set_ocr(panel.open(), page);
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
                    ui.push_id(("pdf-preview", self.generation), |ui| document.show(ui));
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
                        self.image_view.show(ui, texture, *original_size, typing);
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

    pub fn text_input(&self, ctx: &egui::Context) -> bool {
        #[cfg(target_os = "macos")]
        if self.summary.is_some() {
            return false;
        }
        #[cfg(target_os = "macos")]
        if self.ocr.as_ref().is_some_and(|panel| panel.text_input(ctx)) {
            return true;
        }
        if let Some(Ok(document)) = &self.hex {
            return document.text_input(ctx);
        }
        if let Some(Ok(loaded)) = &self.result {
            match &loaded.content {
                Content::Table(table) => return table.text_input(ctx),
                Content::LargeText(document) => return document.text_input(ctx),
                #[cfg(target_os = "macos")]
                Content::Pdf(document) => return document.text_input(ctx),
                _ => {}
            }
        }
        self.text.find.text_input(ctx)
    }

    pub fn seek_focused(&self, ctx: &egui::Context) -> bool {
        #[cfg(target_os = "macos")]
        if let Some(Ok(Loaded {
            content: Content::Media(player),
            ..
        })) = &self.result
        {
            return player.seek_focused(ctx);
        }
        #[cfg(not(target_os = "macos"))]
        let _ = ctx;
        false
    }

    pub fn clear(&mut self, ctx: &egui::Context) {
        self.hex_mode = false;
        self.compact_tools_open = false;
        self.text_size = DEFAULT_TEXT_SIZE;
        #[cfg(target_os = "macos")]
        {
            self.show_metadata = false;
        }
        self.result_check = None;
        self.update(ctx, None, None);
    }

    fn update(
        &mut self,
        ctx: &egui::Context,
        path: Option<&Location>,
        fingerprint: Option<Fingerprint>,
    ) {
        self.poll_reader();
        let changed_path = self.target.as_ref().map(|target| &target.location) != path;
        if changed_path {
            self.encoding = None;
            self.target = path.cloned().map(Target::from);
        }
        if changed_path || self.fingerprint != fingerprint || self.dirty {
            self.cancel.request();
            self.cancel = Cancellation::default();
            self.fingerprint = fingerprint;
            self.dirty = false;
            self.generation = self.generation.wrapping_add(1);
            self.result = None;
            self.hex = None;
            self.text.find.clear(ctx);
            #[cfg(target_os = "macos")]
            {
                self.ocr = None;
                self.summary = None;
            }
            self.text = TextView::default();
            self.image_view = image_view::ImageView::default();
            self.texture = None;
            if let Some(target) = &self.target {
                let path = &target.location;
                if path.is_archive() {
                    self.result = Some(Err(MutationError::ReadOnlyArchive(path.clone()).into()));
                } else if self.hex_mode {
                    self.hex = Some(hex::Document::start(target.clone(), ctx).map(Box::new));
                } else {
                    let request = Request {
                        generation: self.generation,
                        target: target.clone(),
                        context: ctx.clone(),
                        viewport: ctx.viewport_id(),
                        cancel: self.cancel.clone(),
                        encoding: self.encoding,
                    };
                    if let Err(error) = self.request_read(request) {
                        self.result = Some(Err(error));
                    }
                }
            }
        }
    }

    fn request_read(&mut self, request: Request) -> Result<(), TransferError> {
        if self.reader.is_none() {
            let mode = if self.quick_look {
                PreviewMode::QuickLook {
                    texture_limit: request.context.input(|i| i.max_texture_side),
                }
            } else {
                PreviewMode::Details
            };
            self.reader = Some(PreviewReader::start(mode).map_err(|source| {
                PreviewWorkerError::Start(source)
                    .at(&request.target.location, PreviewWorkerKind::File)
            })?);
        }
        let reader = self.reader.as_ref().expect("started preview reader");
        if let Err(mpsc::SendError(request)) = reader.requests.send(request) {
            self.reader = None;
            return Err(PreviewWorkerError::Disconnected
                .at(&request.target.location, PreviewWorkerKind::File)
                .into());
        }
        Ok(())
    }

    fn poll_reader(&mut self) {
        let Some(reader) = &self.reader else {
            return;
        };
        loop {
            match reader.responses.try_recv() {
                Ok(response) => {
                    if response.generation == self.generation && !self.cancel.is_requested() {
                        self.result = Some(response.result);
                        self.texture = None;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        self.reader = None;
        if self.result.is_none()
            && !self.hex_mode
            && !self.cancel.is_requested()
            && let Some(target) = &self.target
        {
            self.result = Some(Err(PreviewWorkerError::Disconnected
                .at(&target.location, PreviewWorkerKind::File)
                .into()));
        }
    }

    fn paged_view(&self) -> bool {
        let Some(Ok(loaded)) = &self.result else {
            return matches!(self.hex, Some(Ok(_)));
        };
        #[cfg(target_os = "macos")]
        if matches!(loaded.content, Content::Pdf(_)) {
            return true;
        }
        matches!(loaded.content, Content::Table(_) | Content::LargeText(_))
    }

    fn has_quick_look_tools(&self, path: &Location) -> bool {
        let Some(Ok(loaded)) = &self.result else {
            return matches!(self.hex, Some(Ok(_)));
        };
        #[cfg(not(target_os = "macos"))]
        let _ = path;
        match loaded.content {
            #[cfg(target_os = "macos")]
            Content::Image { .. } => true,
            #[cfg(target_os = "macos")]
            Content::Pdf(_) => path.local().is_some(),
            _ => loaded.content.encoding().is_some(),
        }
    }

    fn quick_look_tools(&mut self, ui: &mut egui::Ui, path: &Location) -> bool {
        if matches!(self.hex, Some(Ok(_))) {
            ui.separator();
            text_size_controls(ui, &mut self.text_size);
            return false;
        }
        if self.encoding_picker(ui) {
            return true;
        }
        let Some(Ok(loaded)) = &self.result else {
            return false;
        };
        let readable = matches!(loaded.content, Content::Text { .. } | Content::LargeText(_));
        if readable || matches!(loaded.content, Content::Table(_)) {
            ui.separator();
            text_size_controls(ui, &mut self.text_size);
        }
        #[cfg(target_os = "macos")]
        {
            let image = matches!(loaded.content, Content::Image { .. });
            let pdf = matches!(loaded.content, Content::Pdf(_));
            if image || pdf {
                ui.separator();
            }
            if image {
                ui.toggle_value(&mut self.show_metadata, text!("Метаданные"));
            }
            if path.local().is_some() && self.summary.is_none() {
                if (readable || pdf) && ui.button(text!("Локальное резюме")).clicked()
                {
                    self.ocr = None;
                    self.summary = Some(Box::new(summary::Panel::check(ui.ctx())));
                } else if image || pdf {
                    self.ocr
                        .get_or_insert_with(Default::default)
                        .open_button(ui);
                }
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = path;
        false
    }

    fn encoding_picker(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(actual) = self
            .result
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .and_then(|loaded| loaded.content.encoding())
        else {
            return false;
        };
        let before = self.encoding;
        let caption = before.map_or_else(
            || crate::tr_format!("Auto ({})", actual.name()),
            |codec| codec.name().to_owned(),
        );
        let picker = |ui: &mut egui::Ui| {
            let label = ui.label(crate::i18n::text!("Кодировка"));
            egui::ComboBox::from_id_salt("preview-text-encoding")
                .selected_text(caption)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.encoding, None, crate::i18n::text!("Авто"));
                    for encoding in Codec::ALL {
                        ui.selectable_value(&mut self.encoding, Some(encoding), encoding.name());
                    }
                })
                .response
                .labelled_by(label.id);
        };
        if self.quick_look {
            ui.separator();
            picker(ui);
        } else {
            ui.horizontal_wrapped(picker);
        }
        if self.encoding != before {
            self.refresh();
            ui.ctx().request_repaint();
            return true;
        }
        false
    }

    fn upload_texture(&mut self, ctx: &egui::Context) {
        // Upload once; subsequent frames reuse the texture.
        if self.texture.is_none()
            && let Some(Ok(Loaded {
                content: Content::Image { image, .. },
                ..
            })) = &mut self.result
            && let Some(image) = image.take()
        {
            self.texture = Some(ctx.load_texture(
                format!("file-preview-{}", self.generation),
                image,
                egui::TextureOptions::LINEAR,
            ));
        }
    }

    fn show_details(&mut self, ui: &mut egui::Ui, path: &Location) {
        let muted = Palette::from_ctx(ui.ctx()).muted;
        egui::ScrollArea::vertical()
            .id_salt(("file-preview-details", self.generation, self.text.revision))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                match (&mut self.result, &self.texture) {
                    #[cfg(target_os = "macos")]
                    (
                        Some(Ok(Loaded {
                            content: Content::Pdf(document),
                            ..
                        })),
                        _,
                    ) => {
                        ui.push_id(("pdf-details", self.generation), |ui| {
                            document.thumbnail(ui)
                        });
                    }
                    (Some(Ok(_)), Some(texture)) => draw_image(ui, texture, 220.0),
                    (Some(Ok(loaded)), _) => draw_icon(ui, loaded.is_dir, &path.name()),
                    _ => draw_icon(ui, false, &path.name()),
                }
                ui.add_space(18.0);
                let name = path.name();
                ui.label(RichText::new(name).size(19.0).strong());
                ui.add_space(4.0);

                match &self.result {
                    None => draw_loading(ui),
                    Some(Err(error)) => {
                        ui.colored_label(ui.visuals().error_fg_color, file_error(error));
                    }
                    Some(Ok(loaded)) => {
                        ui.colored_label(muted, &loaded.kind);
                        ui.add_space(18.0);
                        ui.separator();
                        ui.add_space(10.0);
                        if let Some(size) = loaded.size {
                            detail(ui, crate::i18n::text!("Размер"), &format_size(size));
                        }
                        detail(ui, crate::i18n::text!("Изменён"), &loaded.modified);
                        if let Content::Image { original_size, .. } = &loaded.content {
                            detail(
                                ui,
                                crate::i18n::text!("Разрешение"),
                                &format!("{} × {}", original_size[0], original_size[1]),
                            );
                        }
                    }
                }
                detail(ui, crate::i18n::text!("Расположение"), &path.display());
                if self.encoding_picker(ui) {
                    return;
                }

                if let Some(Ok(loaded)) = &self.result {
                    match &loaded.content {
                        Content::Text {
                            body,
                            truncated,
                            code,
                            markup,
                            ..
                        } => {
                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new(crate::i18n::text!("ПРЕДПРОСМОТР"))
                                    .size(11.0)
                                    .strong()
                                    .color(muted),
                            );
                            ui.add_space(8.0);
                            ui.push_id(self.generation, |ui| {
                                draw_text(
                                    ui,
                                    body,
                                    *truncated,
                                    code,
                                    markup.as_ref(),
                                    &mut self.text,
                                    11.0,
                                )
                            });
                        }
                        Content::Unavailable(error) => {
                            ui.add_space(12.0);
                            ui.colored_label(muted, file_error(error));
                        }
                        Content::TextError(_, error) => {
                            ui.add_space(12.0);
                            ui.colored_label(ui.visuals().error_fg_color, file_error(error));
                        }
                        #[cfg(target_os = "macos")]
                        Content::Image { exif, .. } => {
                            metadata::section(ui, true, |ui| {
                                metadata::exif_fields(ui, exif.as_deref())
                            });
                        }
                        #[cfg(target_os = "macos")]
                        Content::Media(_) => {
                            ui.add_space(12.0);
                            ui.colored_label(
                                muted,
                                crate::i18n::text!(
                                    "Откройте быстрый просмотр, чтобы воспроизвести файл.",
                                ),
                            );
                        }
                        _ => {}
                    }
                }
            });
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.cancel.request();
    }
}

impl Default for Preview {
    fn default() -> Self {
        Self::new()
    }
}

fn tool_clicked(response: egui::Response, label: &str, shortcut: &str) -> bool {
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_label(label));
    if shortcut.is_empty() {
        response.on_hover_text(label).clicked()
    } else {
        response
            .on_hover_text(format!("{label}  {shortcut}"))
            .clicked()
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

fn draw_loading(ui: &mut egui::Ui) {
    let muted = Palette::from_ctx(ui.ctx()).muted;
    ui.horizontal(|ui| {
        ui.spinner();
        ui.colored_label(muted, crate::i18n::text!("Загрузка сведений…"));
    });
}

fn draw_image(ui: &mut egui::Ui, texture: &egui::TextureHandle, max_height: f32) {
    ui.vertical_centered(|ui| {
        ui.add(
            egui::Image::new((texture.id(), texture.size_vec2()))
                .max_width(ui.available_width())
                .max_height(max_height)
                .shrink_to_fit()
                .corner_radius(8),
        );
    });
}

fn draw_text(
    ui: &mut egui::Ui,
    body: &str,
    truncated: bool,
    code: &code::Code,
    markup: Option<&markup::Document>,
    view: &mut TextView,
    font_size: f32,
) {
    if truncated {
        draw_text_limit(ui);
    }
    if let Some(document) = markup {
        let old_source = view.source;
        source_controls(ui, &mut view.source);
        if old_source != view.source {
            view.find.clear(ui.ctx());
            view.revision = view.revision.wrapping_add(1);
        }
        if !view.source {
            ui.push_id(view.revision, |ui| document.show(ui, font_size));
            return;
        }
    }
    ui.push_id(view.revision, |ui| {
        view.find.show(ui, body, code, font_size)
    });
}

fn source_controls(ui: &mut egui::Ui, source: &mut bool) {
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(source, false, crate::i18n::text!("Форматированный"));
        ui.selectable_value(source, true, crate::i18n::text!("Исходный текст"));
    });
}

fn draw_text_limit(ui: &mut egui::Ui) {
    ui.colored_label(
        Palette::from_ctx(ui.ctx()).muted,
        crate::i18n::text!("Показано начало файла: до 32 КиБ, 1000 строк и 8 КиБ на строку."),
    );
}

fn detail(ui: &mut egui::Ui, label: &str, value: &str) {
    let muted = Palette::from_ctx(ui.ctx()).muted;
    let label = ui.label(RichText::new(label).size(11.0).color(muted));
    ui.add(egui::Label::new(value).wrap().selectable(true))
        .labelled_by(label.id);
    ui.add_space(10.0);
}

fn draw_icon(ui: &mut egui::Ui, is_dir: bool, name: &str) {
    let colors = Palette::from_ctx(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), 168.0),
        egui::Sense::hover(),
    );
    ui.painter().rect(
        rect,
        12,
        colors.raised,
        egui::Stroke::new(1.0, colors.line),
        egui::StrokeKind::Inside,
    );
    if name.is_empty() {
        icons::logo(96.0).paint_at(
            ui,
            egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(96.0)),
        );
        return;
    }
    let icon = icons::file_icon(name, is_dir);
    icons::paint(
        ui,
        egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(108.0)),
        icon,
        icons::tint(icon, colors),
    );
}

fn load_location(
    target: &Target,
    cancel: &Cancellation,
    mode: PreviewMode,
    encoding: Option<Codec>,
) -> Result<Loaded, TransferError> {
    cancel.check()?;
    let location = &target.location;
    if location.local().is_some() {
        #[cfg(target_os = "macos")]
        target.capture_mount()?;
        return target.checked(load_local(target, cancel, mode, encoding));
    }
    let separator = mode
        .quick_look()
        .then(|| table::Separator::from_path(location.path()))
        .flatten();
    let limit = if separator.is_some() {
        3
    } else if image_path_format(location.path()).is_some() {
        IMAGE_LIMIT as usize
    } else {
        TEXT_LIMIT
    };
    #[cfg(target_os = "macos")]
    let limit = if media::supported(location.path()) {
        0
    } else if pdf::is_pdf(location.path()) {
        pdf::FILE_LIMIT
    } else {
        limit
    };
    let (stat, bytes) = vfs::preview_data(location, limit, cancel)?;
    let content = if stat.is_dir() {
        Content::Directory
    } else if let Some(separator) = separator {
        Content::Table(Box::new(table::Document::new(
            target.clone(),
            separator,
            Codec::choose(encoding, &bytes),
        )))
    } else {
        let length = stat.size.unwrap_or(bytes.len() as u64);
        remote_file_preview(target, bytes, length, cancel, mode, encoding)
            .unwrap_or_else(Content::Unavailable)
    };
    Ok(Loaded {
        kind: if stat.is_dir() {
            crate::i18n::text!("Папка SFTP")
        } else {
            crate::i18n::text!("Файл SFTP")
        }
        .into(),
        size: if stat.is_dir() { None } else { stat.size },
        modified: stat
            .mtime
            .and_then(|t| std::time::UNIX_EPOCH.checked_add(std::time::Duration::from_secs(t)))
            .map(|t| {
                crate::i18n::display::date(
                    DateTime::<Local>::from(t),
                    crate::i18n::display::DateStyle::Minutes,
                )
            })
            .unwrap_or_else(|| crate::i18n::text!("Недоступно").into()),
        is_dir: stat.is_dir(),
        content,
    })
}

fn remote_file_preview(
    target: &Target,
    bytes: Vec<u8>,
    length: u64,
    cancel: &Cancellation,
    mode: PreviewMode,
    encoding: Option<Codec>,
) -> Result<Content, TransferError> {
    let location = &target.location;
    #[cfg(target_os = "macos")]
    if media::supported(location.path()) {
        return Ok(Content::Media(Box::new(media::Player::new(target.clone()))));
    }
    #[cfg(target_os = "macos")]
    if pdf::is_pdf(location.path()) {
        return pdf_content(location, bytes, length, cancel);
    }
    if image_path_format(location.path()).is_none() {
        return Ok(text_content(target, bytes, mode.quick_look(), encoding));
    }
    if length > IMAGE_LIMIT {
        return Err(image_too_large(location));
    }
    image_content(location, &bytes, cancel, mode)
}

fn load_local(
    target: &Target,
    cancel: &Cancellation,
    mode: PreviewMode,
    encoding: Option<Codec>,
) -> Result<Loaded, TransferError> {
    let location = &target.location;
    let path = location.path();
    let link_metadata = fs::symlink_metadata(path)
        .map_err(|error| AccessError::new(location, AccessAction::ReadMetadata, error))?;
    let is_link = link_metadata.file_type().is_symlink();
    let metadata = fs::metadata(path)
        .map_err(|error| AccessError::new(location, AccessAction::ReadMetadata, error))?;
    let is_dir = metadata.is_dir();
    let kind = if is_link {
        if is_dir {
            crate::i18n::text!("Ссылка на папку")
        } else {
            crate::i18n::text!("Ссылка на файл")
        }
    } else if is_dir {
        crate::i18n::text!("Папка")
    } else if metadata.is_file() {
        crate::i18n::text!("Файл")
    } else {
        crate::i18n::text!("Специальный файл")
    };
    let modified = metadata
        .modified()
        .map(|time| {
            crate::i18n::display::date(
                DateTime::<Local>::from(time),
                crate::i18n::display::DateStyle::Minutes,
            )
        })
        .unwrap_or_else(|_| crate::i18n::text!("Недоступно").into());
    let content = if is_dir {
        Content::Directory
    } else if !metadata.is_file() {
        // Do not open sockets, devices or named pipes: a read may never finish.
        Content::Unavailable(PreviewError::UnsupportedFile(location.clone()).into())
    } else if mode.quick_look()
        && let Some(separator) = table::Separator::from_path(path)
    {
        match read_bounded(target, 3, cancel) {
            Ok(prefix) => Content::Table(Box::new(table::Document::new(
                target.clone(),
                separator,
                Codec::choose(encoding, &prefix),
            ))),
            Err(error) => Content::Unavailable(error),
        }
    } else {
        load_content(target, metadata.len(), cancel, mode, encoding)
            .unwrap_or_else(Content::Unavailable)
    };
    #[cfg(target_os = "macos")]
    let content = match content {
        Content::Unavailable(error) if source::is_smb_mount_error(&error) => return Err(error),
        content => content,
    };
    Ok(Loaded {
        kind: kind.into(),
        size: metadata.is_file().then_some(metadata.len()),
        modified,
        is_dir,
        content,
    })
}

pub(crate) fn image_path_format(path: &Path) -> Option<image::ImageFormat> {
    use image::ImageFormat;
    let extension = path.extension()?;
    [
        ("png", ImageFormat::Png),
        ("jpg", ImageFormat::Jpeg),
        ("jpeg", ImageFormat::Jpeg),
        ("gif", ImageFormat::Gif),
        ("webp", ImageFormat::WebP),
    ]
    .into_iter()
    .find_map(|(name, format)| extension.eq_ignore_ascii_case(name).then_some(format))
}

fn load_content(
    target: &Target,
    length: u64,
    cancel: &Cancellation,
    mode: PreviewMode,
    encoding: Option<Codec>,
) -> Result<Content, TransferError> {
    cancel.check()?;
    let path = target.location.path();
    #[cfg(target_os = "macos")]
    if media::supported(path) {
        return Ok(Content::Media(Box::new(media::Player::new(target.clone()))));
    }
    #[cfg(target_os = "macos")]
    if pdf::is_pdf(path) {
        if length > pdf::FILE_LIMIT as u64 {
            return Err(pdf_too_large(&target.location));
        }
        let bytes = read_bounded(target, pdf::FILE_LIMIT, cancel)?;
        return pdf_content(&target.location, bytes, length, cancel);
    }
    if image_path_format(path).is_some() {
        if length > IMAGE_LIMIT {
            return Err(image_too_large(&target.location));
        }
        let bytes = read_bounded(target, IMAGE_LIMIT as usize, cancel)?;
        return image_content(&target.location, &bytes, cancel, mode);
    }
    Ok(text_content(
        target,
        read_bounded(target, TEXT_LIMIT, cancel)?,
        mode.quick_look(),
        encoding,
    ))
}

fn image_too_large(location: &Location) -> TransferError {
    ImagePreviewError::FileLimit { limit: IMAGE_LIMIT }
        .at(location)
        .into()
}

fn image_content(
    location: &Location,
    bytes: &[u8],
    cancel: &Cancellation,
    mode: PreviewMode,
) -> Result<Content, TransferError> {
    cancel.check()?;
    if bytes.len() > IMAGE_LIMIT as usize {
        return Err(image_too_large(location));
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| ImagePreviewError::Detect(e).at(location))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(IMAGE_EDGE_LIMIT);
    limits.max_image_height = Some(IMAGE_EDGE_LIMIT);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let decoded = reader.decode();
    cancel.check()?;
    let decoded = decoded.map_err(|e| ImagePreviewError::Decode(e).at(location))?;
    let original_size = [decoded.width(), decoded.height()];
    let size = mode.image_size(original_size);
    let decoded = if size == original_size {
        decoded
    } else {
        decoded.thumbnail_exact(size[0], size[1])
    };
    let pixels = decoded.into_rgba8();
    cancel.check()?;
    let image = egui::ColorImage::from_rgba_unmultiplied(size.map(|v| v as usize), &pixels);
    cancel.check()?;
    Ok(Content::Image {
        image: Some(image),
        original_size,
        #[cfg(target_os = "macos")]
        exif: metadata::Exif::read(bytes),
    })
}

fn text_content(
    target: &Target,
    mut bytes: Vec<u8>,
    quick_look: bool,
    encoding: Option<Codec>,
) -> Content {
    let location = &target.location;
    let truncated = bytes.len() > TEXT_LIMIT;
    bytes.truncate(TEXT_LIMIT);
    let encoding = Codec::choose(encoding, &bytes);
    let failed = |error: TextDecodeError| {
        Content::TextError(encoding, error.at(location, encoding.name(), None).into())
    };
    let mut body = match encoding.checked_prefix(&bytes, truncated) {
        Ok(body) => body,
        Err(error) => return failed(error),
    };
    if let Some(character) = invalid_preview_text_char(&body) {
        return failed(TextDecodeError::ForbiddenCharacter(character));
    }
    let truncated = code::bound(&mut body) || truncated;
    let markup = markup::parse(location.path(), &body);
    if quick_look && truncated {
        return Content::LargeText(Box::new(large_text::Document::new(
            target.clone(),
            markup,
            encoding,
        )));
    }
    let code = code::Code::new(location.path(), &body);
    Content::Text {
        encoding,
        body,
        truncated,
        code,
        markup,
    }
}

#[cfg(target_os = "macos")]
fn pdf_content(
    location: &Location,
    bytes: Vec<u8>,
    length: u64,
    cancel: &Cancellation,
) -> Result<Content, TransferError> {
    if length > pdf::FILE_LIMIT as u64 || bytes.len() > pdf::FILE_LIMIT {
        return Err(pdf_too_large(location));
    }
    pdf::Document::open(location, bytes, cancel).map(|document| Content::Pdf(Box::new(document)))
}

#[cfg(target_os = "macos")]
fn pdf_too_large(location: &Location) -> TransferError {
    PdfError::Rejected {
        action: PdfAction::Open,
        problem: PdfProblem::TooLarge,
    }
    .at(location)
    .into()
}

fn open_regular(path: &Path) -> Result<File, TransferError> {
    let location = Location::Local(path.into());
    let mut options = fs::OpenOptions::new();
    options.read(true);
    // The name can change after the metadata lookup. Opening a FIFO must not
    // wait for a writer while the preview verifies the opened file type.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options
        .open(path)
        .map_err(|error| AccessError::new(&location, AccessAction::OpenFile, error))?;
    if !file
        .metadata()
        .map_err(|error| AccessError::new(&location, AccessAction::ReadOpenMetadata, error))?
        .is_file()
    {
        return Err(PreviewError::UnsupportedFile(location).into());
    }
    Ok(file)
}

fn read_bounded(
    target: &Target,
    limit: usize,
    cancel: &Cancellation,
) -> Result<Vec<u8>, TransferError> {
    cancel.check()?;
    source::Source::open(target)?.read_up_to(limit.saturating_add(1), cancel)
}

fn invalid_preview_text_char(text: &str) -> Option<char> {
    text.chars()
        .find(|ch| (ch.is_control() || *ch == '\u{fffe}') && !matches!(*ch, '\n' | '\r' | '\t'))
}

pub(crate) fn decode_comparison_text(bytes: &[u8], truncated: bool) -> Option<String> {
    Codec::choose(None, bytes)
        .prefix(bytes, truncated)
        .filter(|value| invalid_preview_text_char(value).is_none())
}

fn format_size(bytes: u64) -> String {
    let units: [&str; 5] = [
        crate::i18n::text!("Б"),
        crate::i18n::text!("КиБ"),
        crate::i18n::text!("МиБ"),
        crate::i18n::text!("ГиБ"),
        crate::i18n::text!("ТиБ"),
    ];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let exact = format!("{} {}", crate::i18n::display::integer(bytes), units[0]);
    if unit == 0 {
        exact
    } else {
        format!(
            "{} {} ({exact})",
            crate::i18n::display::decimal(value, 1),
            units[unit]
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn load_test_file(path: &Path) -> Loaded {
        let target = Location::Local(path.into()).into();
        load_location(
            &target,
            &Cancellation::default(),
            PreviewMode::Details,
            None,
        )
        .unwrap()
    }

    #[test]
    fn markup_load_uses_the_bounded_prefix_without_modifying_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("document.MARKDOWN");
        let original = format!("# Заголовок\n\n{}", "я".repeat(TEXT_LIMIT));
        fs::write(&path, &original).unwrap();
        let loaded = load_test_file(&path);
        assert!(matches!(
            loaded.content,
            Content::Text {
                truncated: true,
                markup: Some(_),
                ..
            }
        ));
        assert_eq!(fs::read_to_string(path).unwrap(), original);
    }

    #[test]
    fn preview_recovers_after_the_active_reader_disconnects() {
        use crate::file_error::Failure;

        let dir = tempfile::tempdir().unwrap();
        let path = Location::Local(dir.path().join("selected.txt"));
        fs::write(path.path(), "Ready after refresh").unwrap();
        let previous = Location::Local(dir.path().join("previous.txt"));
        let ctx = egui::Context::default();
        let (requests, reader) = mpsc::channel();
        let (reply, responses) = mpsc::channel();
        let mut preview = Preview::new();
        assert!(preview.reader.is_none());
        preview.reader = Some(PreviewReader {
            requests,
            responses,
        });
        preview.update(&ctx, Some(&previous), None);
        let previous_job = reader.try_recv().unwrap();
        preview.update(&ctx, Some(&path), None);
        let current_job = reader.try_recv().unwrap();
        assert_eq!(current_job.target.location, path);
        assert!(previous_job.cancel.is_requested());
        reply
            .send(Response {
                generation: previous_job.generation,
                result: Err(PreviewWorkerError::Disconnected
                    .at(&previous, PreviewWorkerKind::File)
                    .into()),
            })
            .unwrap();
        drop(reply);
        drop(reader);

        preview.update(&ctx, Some(&path), None);
        let Some(Err(TransferError::Failed(Failure::Preview(error)))) = &preview.result else {
            panic!("expected a failure for the current selection");
        };
        assert!(matches!(
            error.as_ref(),
            PreviewError::Worker {
                location,
                kind: PreviewWorkerKind::File,
                cause: PreviewWorkerError::Disconnected,
            } if location == &path
        ));
        assert!(preview.reader.is_none());

        preview.refresh();
        for _ in 0..200 {
            preview.update(&ctx, Some(&path), None);
            if matches!(
                &preview.result,
                Some(Ok(Loaded { content: Content::Text { body, .. }, .. }))
                    if body == "Ready after refresh"
            ) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(4));
        }
        panic!("the preview reader did not restart on refresh");
    }

    #[test]
    fn changed_selected_file_reloads_preview_without_changing_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("file.txt");
        fs::write(&path, "old").unwrap();
        let location: Location = path.clone().into();
        let ctx = egui::Context::default();
        let mut preview = Preview::new();
        let render = |preview: &mut Preview, size| {
            let _ = ctx.run_test_ui(egui::RawInput::default(), |root_ui| {
                egui::CentralPanel::default().show(root_ui, |ui| {
                    preview.show(
                        ui,
                        Some(&location),
                        Some(Fingerprint {
                            size,
                            ..Fingerprint::default()
                        }),
                    );
                });
            });
        };
        render(&mut preview, 3);
        fs::write(&path, "new content").unwrap();
        render(&mut preview, 11);
        for _ in 0..100 {
            render(&mut preview, 11);
            if matches!(&preview.result, Some(Ok(Loaded { content: Content::Text { body, .. }, .. })) if body == "new content")
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("preview did not reload changed file");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn local_edit_with_same_size_and_mtime_refreshes_both_previews() {
        let dir = tempfile::tempdir().unwrap();
        let folder: Location = dir.path().to_owned().into();
        let location = folder.join("file.txt");
        for quick_look in [false, true] {
            fs::write(location.path(), "old").unwrap();
            let ctx = egui::Context::default();
            let mut preview = if quick_look {
                Preview::new_quick_look()
            } else {
                Preview::new()
            };
            let mut show = |fingerprint, expected: &str| {
                for _ in 0..200 {
                    let _ = ctx.run_test_ui(egui::RawInput::default(), |root_ui| {
                        egui::CentralPanel::default().show(root_ui, |ui| {
                            if quick_look {
                                preview.show_quick_look(ui, &location, fingerprint);
                            } else {
                                preview.show(ui, Some(&location), Some(fingerprint));
                            }
                        });
                    });
                    if matches!(&preview.result, Some(Ok(Loaded { content: Content::Text { body, .. }, .. })) if body == expected)
                    {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                panic!("missing preview text {expected:?} (Quick Look: {quick_look})");
            };
            let entry = || {
                vfs::read_directory(&folder, &|| false)
                    .unwrap()
                    .pop()
                    .unwrap()
            };
            let original = entry();
            show(Fingerprint::from(&original), "old");

            let mut file = File::create(location.path()).unwrap();
            std::io::Write::write_all(&mut file, b"new").unwrap();
            file.set_times(fs::FileTimes::new().set_modified(original.modified.unwrap()))
                .unwrap();
            drop(file);
            let changed = entry();
            assert_eq!(changed.size, original.size);
            assert_eq!(changed.modified, original.modified);
            show(Fingerprint::from(&changed), "new");
        }
    }

    #[test]
    fn truncated_multibyte_character_is_not_reported_as_binary() {
        assert_eq!(Codec::Utf8.prefix(&[b'a', 0xd0], true).unwrap(), "a");
        assert!(Codec::Utf8.prefix(&[b'a', 0xd0], false).is_none());
        assert!(Codec::Utf8.prefix(&[b'a', 0xff], true).is_none());
        assert_eq!(invalid_preview_text_char("binary\0data"), Some('\0'));
    }

    #[test]
    fn quick_look_encoding_menu_recovers_legacy_text_and_resets_on_file_change() {
        use crate::file_error::Failure;

        let directory = tempfile::tempdir().unwrap();
        let legacy = directory.path().join("legacy.txt");
        let next = directory.path().join("next.txt");
        let original = b"\xcf\xf0\xe8\xe2\xe5\xf2";
        fs::write(&legacy, original).unwrap();
        fs::write(&next, "A new UTF-8 file").unwrap();
        let legacy_location = Location::Local(legacy.clone());
        let next_location = Location::Local(next);
        let ctx = egui::Context::default();
        let mut preview = Preview::new_quick_look();
        let draw = |preview: &mut Preview, location: &Location, events| {
            ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 540.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| preview.show_quick_look(ui, location, Fingerprint::default()),
            )
        };
        let settle = |preview: &mut Preview, location: &Location| {
            for _ in 0..200 {
                let output = draw(preview, location, vec![]);
                if preview.result.is_some() && !preview.dirty {
                    return output;
                }
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
            panic!("preview did not load the selected encoding");
        };
        fn label(output: egui::FullOutput, matches: impl Fn(&str) -> bool) -> egui::Pos2 {
            output
                .shapes
                .into_iter()
                .find_map(|clipped| match clipped.shape {
                    egui::Shape::Text(text) if matches(&text.galley.job.text) => {
                        Some(text.pos + text.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .expect("encoding menu label")
        }
        let click = |preview: &mut Preview, pos| {
            draw(
                preview,
                &legacy_location,
                vec![egui::Event::PointerMoved(pos)],
            );
            for pressed in [true, false] {
                draw(
                    preview,
                    &legacy_location,
                    vec![egui::Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
            }
        };
        let initial = settle(&mut preview, &legacy_location);
        assert!(matches!(
            &preview.result,
            Some(Ok(Loaded {
                content: Content::TextError(Codec::Utf8, TransferError::Failed(Failure::Preview(error))),
                ..
            })) if matches!(
                error.as_ref(),
                PreviewError::Text {
                    location,
                    encoding: "UTF-8",
                    record: None,
                    cause: TextDecodeError::Utf8 { byte: Some(0), .. },
                } if location == &legacy_location
            )
        ));
        click(
            &mut preview,
            label(initial, |text| text.ends_with(" (UTF-8)")),
        );
        let popup = draw(&mut preview, &legacy_location, vec![]);
        click(
            &mut preview,
            label(popup, |text| text == Codec::Windows1251.name()),
        );
        settle(&mut preview, &legacy_location);
        assert!(matches!(
            &preview.result,
            Some(Ok(Loaded { content: Content::Text { encoding: Codec::Windows1251, body, .. }, .. }))
            if body == "Привет"
        ));
        preview.refresh();
        settle(&mut preview, &legacy_location);
        assert_eq!(preview.encoding, Some(Codec::Windows1251));
        settle(&mut preview, &next_location);
        assert_eq!(preview.encoding, None);
        assert_eq!(fs::read(legacy).unwrap(), original);
    }

    #[test]
    fn quick_look_hex_mode_displays_binary_bytes_and_jumps_to_a_search_hit() {
        let directory = tempfile::tempdir().unwrap();
        let first = directory.path().join("binary.bin");
        let next = directory.path().join("next.bin");
        let hit = 64 * 1024 - 2;
        let mut bytes = vec![0; 128 * 1024 + 5];
        bytes[..3].copy_from_slice(b"\0A\xff");
        bytes[hit..hit + 4].copy_from_slice(b"\xde\xad\xbe\xef");
        fs::write(&first, &bytes).unwrap();
        fs::write(&next, b"\xffZ").unwrap();
        let mut preview = Preview::new_quick_look();
        let location = Location::Local(first.clone());
        let other = Location::Local(next);
        let ctx = egui::Context::default();
        let draw = |preview: &mut Preview, path: &Location, events| {
            ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 520.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| preview.show_quick_look(ui, path, Fingerprint::default()),
            )
            .shapes
            .into_iter()
            .filter_map(|clipped| {
                if let egui::Shape::Text(text) = clipped.shape {
                    Some((
                        text.galley.job.text.clone(),
                        text.pos + text.galley.size() * 0.5,
                    ))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
        };
        let click = |preview: &mut Preview, pos| {
            draw(preview, &location, vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                draw(
                    preview,
                    &location,
                    vec![egui::Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
            }
        };
        let wait = |preview: &mut Preview, path: &Location, phrase: &str| {
            for _ in 0..200 {
                let labels = draw(preview, path, vec![]);
                if labels.iter().any(|(text, _)| text.contains(phrase)) {
                    return labels;
                }
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
            panic!("hex view never displayed {phrase}");
        };
        let key = |key, modifiers| {
            [true, false]
                .map(|pressed| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                })
                .to_vec()
        };

        let labels = draw(&mut preview, &location, vec![]);
        let toggle = labels.iter().find(|(text, _)| text == "Hex").unwrap().1;
        click(&mut preview, toggle);
        let labels = wait(&mut preview, &location, "0000000000000000  00 41 FF");
        assert!(labels.iter().any(|(text, _)| text.contains("|.A.")));
        let query = labels
            .iter()
            .find(|(text, _)| text.ends_with("(DE AD)"))
            .unwrap()
            .1;
        click(&mut preview, query);
        assert!(preview.text_input(&ctx));
        draw(
            &mut preview,
            &location,
            vec![egui::Event::Text("de ad be ef".into())],
        );
        draw(
            &mut preview,
            &location,
            key(egui::Key::Enter, egui::Modifiers::NONE),
        );
        wait(&mut preview, &location, "0xFFFE");
        let labels = wait(&mut preview, &location, "0000000000010000  BE EF");
        assert!(labels
            .iter()
            .any(|(text, _)| text.starts_with("000000000000FFF0")));

        let offset = labels.iter().find(|(text, _)| text == "FFFE").unwrap().1;
        click(&mut preview, offset);
        assert!(preview.text_input(&ctx));
        let mut events = key(egui::Key::A, egui::Modifiers::COMMAND);
        events.push(egui::Event::Text("10001".into()));
        draw(&mut preview, &location, events);
        draw(
            &mut preview,
            &location,
            key(egui::Key::Enter, egui::Modifiers::NONE),
        );
        let labels = wait(&mut preview, &location, "0x10000–0x10FFF");
        assert!(labels.iter().any(|(text, _)| text == "10001"));

        wait(&mut preview, &other, "0000000000000000  FF 5A");
        assert!(preview.hex_mode);
        preview.clear(&ctx);
        assert!(!preview.hex_mode);
        assert!(preview.hex.is_none());
        assert_eq!(fs::read(first).unwrap(), bytes);
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn photo_fixture() -> Vec<u8> {
        use image::{codecs::jpeg::JpegEncoder, ExtendedColorType, ImageEncoder};

        fn entry(tiff: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: u32) {
            tiff.extend(tag.to_le_bytes());
            tiff.extend(kind.to_le_bytes());
            tiff.extend(count.to_le_bytes());
            tiff.extend(value.to_le_bytes());
        }

        let make = b"Paw Labs\0";
        let model = b"PC-70\0";
        let date = b"2026:01:02 03:04:05\0";
        let make_offset = 8 + 2 + 3 * 12 + 4;
        let model_offset = (make_offset + make.len()).next_multiple_of(2);
        let exif_offset = model_offset + model.len();
        let date_offset = exif_offset + 2 + 2 * 12 + 4;

        let mut tiff = b"II\x2a\0\x08\0\0\0".to_vec();
        tiff.extend(3u16.to_le_bytes());
        entry(&mut tiff, 0x010f, 2, make.len() as u32, make_offset as u32);
        entry(
            &mut tiff,
            0x0110,
            2,
            model.len() as u32,
            model_offset as u32,
        );
        entry(&mut tiff, 0x8769, 4, 1, exif_offset as u32);
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(make);
        tiff.resize(model_offset, 0);
        tiff.extend(model);
        tiff.extend(2u16.to_le_bytes());
        entry(&mut tiff, 0x8827, 3, 1, 400);
        entry(&mut tiff, 0x9003, 2, date.len() as u32, date_offset as u32);
        tiff.extend(0u32.to_le_bytes());
        tiff.extend(date);

        let mut bytes = Vec::new();
        let mut jpeg = JpegEncoder::new(&mut bytes);
        jpeg.set_exif_metadata(tiff).unwrap();
        jpeg.encode(&[80; 31 * 19 * 3], 31, 19, ExtendedColorType::Rgb8)
            .unwrap();
        bytes
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn check_sftp_image_metadata(location: &Location) {
        let fixture = photo_fixture();
        fs::write(location.path(), &fixture).unwrap();
        let loaded = load_location(
            &location.clone().into(),
            &Cancellation::default(),
            PreviewMode::QuickLook {
                texture_limit: 4096,
            },
            None,
        )
        .unwrap();
        assert!(matches!(
            loaded.content,
            Content::Image {
                original_size: [31, 19],
                exif: Some(_),
                ..
            }
        ));
        assert_eq!(fs::read(location.path()).unwrap(), fixture);
        fs::remove_file(location.path()).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn quick_look_displays_exif_dimensions_and_unavailable_fields() {
        let directory = tempfile::tempdir().unwrap();
        let photo = directory.path().join("photo.jpg");
        let plain = directory.path().join("plain.png");
        let fixture = photo_fixture();
        fs::write(&photo, &fixture).unwrap();
        image::RgbImage::from_pixel(16, 9, image::Rgb([53, 64, 75]))
            .save(&plain)
            .unwrap();
        let photo_location = Location::Local(photo.clone());
        let plain_location = Location::Local(plain);
        let ctx = egui::Context::default();
        let mut preview = Preview::new_quick_look();
        let draw = |preview: &mut Preview, path: &Location, events| {
            ctx.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(760.0, 540.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.style_mut().animation_time = 0.0;
                    preview.show_quick_look(ui, path, Fingerprint::default());
                },
            )
            .shapes
            .into_iter()
            .filter_map(|clipped| match clipped.shape {
                egui::Shape::Text(label) => Some((
                    label.galley.job.text.clone(),
                    label.pos + label.galley.size() * 0.5,
                )),
                _ => None,
            })
            .collect::<Vec<_>>()
        };
        let wait = |preview: &mut Preview, path: &Location, value: &str| {
            for _ in 0..200 {
                let labels = draw(preview, path, vec![]);
                if labels.iter().any(|(label, _)| label == value) {
                    return labels;
                }
                std::thread::sleep(std::time::Duration::from_millis(4));
            }
            panic!("Quick Look did not show {value}");
        };

        let section = crate::i18n::text!("Метаданные");
        let labels = wait(&mut preview, &photo_location, section);
        let pos = labels.iter().find(|(label, _)| label == section).unwrap().1;
        draw(
            &mut preview,
            &photo_location,
            vec![egui::Event::PointerMoved(pos)],
        );
        for pressed in [true, false] {
            draw(
                &mut preview,
                &photo_location,
                vec![egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: egui::Modifiers::NONE,
                }],
            );
        }
        let labels = wait(&mut preview, &photo_location, "400");
        for expected in [
            "31 × 19",
            "Paw Labs PC-70",
            "2026:01:02 03:04:05",
            crate::i18n::text!("Недоступно"),
        ] {
            assert!(
                labels.iter().any(|(label, _)| label == expected),
                "expected {expected} among {labels:?}"
            );
        }

        let labels = wait(&mut preview, &plain_location, "16 × 9");
        assert!(labels.iter().any(|(label, _)| label == "EXIF"));
        assert!(labels
            .iter()
            .any(|(label, _)| label == crate::i18n::text!("Недоступно")));
        assert!(labels.iter().all(|(label, _)| label != "Paw Labs PC-70"));
        let compact = ctx.run_test_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(360.0, 240.0),
                )),
                ..Default::default()
            },
            |ui| {
                ui.add_space(48.0); // Quick Look header
                preview.show_quick_look(ui, &plain_location, Fingerprint::default());
            },
        );
        assert!(compact
            .shapes
            .iter()
            .any(|shape| matches!(&shape.shape, egui::Shape::Text(label)
                if label.galley.job.text == text!("Инструменты")
            )));
        assert!(compact.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(label)
            if label.galley.job.text == "1:1" && label.pos.y + label.galley.size().y <= 240.0
        )), "metadata must leave room for zoom in a short window");
        assert_eq!(fs::read(photo).unwrap(), fixture);
    }

    #[test]
    fn text_read_is_bounded_and_preserves_utf8() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("large.txt");
        fs::write(&path, "я".repeat(TEXT_LIMIT)).unwrap();
        let loaded = load_test_file(&path);
        match loaded.content {
            Content::Text {
                body, truncated, ..
            } => {
                assert!(truncated);
                assert_eq!(body.len(), code::LINE_BYTES);
                assert_eq!(body.chars().count(), code::LINE_BYTES / 2);
            }
            _ => panic!("Expected a text preview"),
        }
    }

    #[test]
    fn quick_look_keeps_image_detail_within_the_renderer_and_memory_limits() {
        let mode = PreviewMode::QuickLook {
            texture_limit: 8192,
        };
        assert_eq!(mode.image_size([24, 30]), [24, 30]);
        assert_eq!(mode.image_size([3200, 1600]), [3200, 1600]);
        assert_eq!(mode.image_size([8192, 1]), [4096, 1]);
        assert_eq!(PreviewMode::Details.image_size([3200, 1600]), [1200, 600]);
        let compact = PreviewMode::QuickLook {
            texture_limit: 2048,
        };
        assert_eq!(compact.image_size([1600, 3200]), [1024, 2048]);
        for size in [[3000, 2811], [4096, 4096], [8192, 4096]] {
            let [w, h] = mode.image_size(size);
            assert!(w * h <= 8_388_608);
        }
    }

    #[test]
    fn rejects_image_with_excessive_dimensions() {
        use crate::file_error::Failure;
        use image::{error::LimitErrorKind, ImageError};

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("wide.png");
        image::RgbaImage::new(IMAGE_EDGE_LIMIT + 1, 1)
            .save(&path)
            .unwrap();
        let loaded = load_test_file(&path);
        let Content::Unavailable(TransferError::Failed(Failure::Preview(error))) = loaded.content
        else {
            panic!("expected a typed image limit failure");
        };
        assert!(matches!(
            error.as_ref(),
            PreviewError::Image {
                location,
                cause: ImagePreviewError::Decode(ImageError::Limits(source)),
            } if location.path() == path && source.kind() == LimitErrorKind::DimensionError
        ));
    }

    #[test]
    fn sftp_image_preview_retains_the_source_and_cancels_after_decode() {
        use crate::{file_error::Failure, vfs::Endpoint};
        use std::error::Error;

        let location = Location::Sftp {
            endpoint: Endpoint {
                host: "example.test".into(),
                port: 22,
                user: "fixture".into(),
                key: None,
                jump: None,
            },
            path: "/photos/битый.png".into(),
        };
        let target = Target::from(location.clone());
        // The PNG signature is recognized, but there is no image header.
        let broken = b"\x89PNG\r\n\x1a\n";
        let Err(error) = remote_file_preview(
            &target,
            broken.to_vec(),
            broken.len() as u64,
            &Cancellation::default(),
            PreviewMode::QuickLook {
                texture_limit: 4096,
            },
            None,
        ) else {
            panic!("expected a decoder failure");
        };
        let TransferError::Failed(Failure::Preview(preview)) = &error else {
            panic!("expected a typed preview failure");
        };
        assert!(matches!(
            preview.as_ref(),
            PreviewError::Image { location: origin, cause: ImagePreviewError::Decode(_) }
                if origin == &location
        ));
        let source = preview.source().unwrap().source().unwrap();
        assert!(source.is::<image::ImageError>());
        let message = file_error(&error);
        assert!(message.contains(&location.display()) && message.contains(&source.to_string()));

        let mut checks = 0;
        let cancel = Cancellation::at_checkpoint(move || {
            checks += 1;
            checks == 2
        });
        assert!(matches!(
            image_content(&location, broken, &cancel, PreviewMode::Details),
            Err(TransferError::Cancelled)
        ));
    }

    #[test]
    fn directory_does_not_get_a_recursive_size_or_text_preview() {
        let directory = tempfile::tempdir().unwrap();
        let loaded = load_test_file(directory.path());
        assert!(loaded.is_dir);
        assert!(loaded.size.is_none());
        assert!(matches!(loaded.content, Content::Directory));
    }
}
