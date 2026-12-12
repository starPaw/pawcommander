use super::Phase;
use crate::{i18n::text, vfs::file_templates};
use eframe::egui;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{
    NSBitmapImageFileType, NSBitmapImageRep, NSPasteboard, NSPasteboardItem,
    NSPasteboardTypeFileURL, NSPasteboardTypePNG, NSPasteboardTypeString, NSPasteboardTypeTIFF,
};
use objc2_foundation::{NSData, NSDictionary, NSString};
use std::sync::Arc;

// A 5K screenshot can arrive as an uncompressed TIFF. Apply a smaller limit to
// the PNG retained by a dialog or a pending job.
const INPUT_LIMIT: usize = 128 * 1024 * 1024;
const PNG_LIMIT: usize = 32 * 1024 * 1024;
const PIXEL_LIMIT: isize = 32_000_000;
const EDGE_LIMIT: isize = 16_384;

pub(super) struct Snapshot {
    pub(super) bytes: Arc<[u8]>,
    pub(super) dimensions: Option<[isize; 2]>,
}

impl Snapshot {
    pub(super) fn extension(&self) -> &'static str {
        if self.dimensions.is_some() {
            "png"
        } else {
            "txt"
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ReadError {
    Changed,
    Unsupported,
    TooMuchText,
    InvalidImage,
    ImageTooLarge,
}

impl ReadError {
    pub(super) fn message(&self) -> &'static str {
        match self {
            Self::Changed => text!("Системный буфер изменился. Повторите вставку."),
            Self::Unsupported => text!("Скопируйте текст или одно изображение. Для файлов используйте обычную вставку."),
            Self::TooMuchText => text!("Размер текста в UTF-8 превышает 4 МиБ."),
            Self::InvalidImage => text!("Не удалось преобразовать изображение из буфера обмена в PNG."),
            Self::ImageTooLarge => text!("Слишком большое изображение. Допускается до 128 МиБ на входе, 16 384 пикселей по стороне, 32 Мп и 32 МиБ для PNG."),
        }
    }
}

pub(super) fn capture(ctx: &egui::Context) -> Phase<Result<Snapshot, ReadError>> {
    // Bind the read to the user's explicit command even if the worker starts later.
    let revision = NSPasteboard::generalPasteboard().changeCount();
    Phase::start(ctx, move |progress| {
        progress.check_cancelled()?;
        let result = autoreleasepool(|_| read(&NSPasteboard::generalPasteboard(), revision));
        progress.check_cancelled()?;
        Ok(result)
    })
}

pub(super) fn read(board: &NSPasteboard, revision: isize) -> Result<Snapshot, ReadError> {
    if board.changeCount() != revision {
        return Err(ReadError::Changed);
    }
    let item = board
        .pasteboardItems()
        .filter(|items| items.len() == 1)
        .and_then(|items| items.firstObject());
    let result = item
        .as_deref()
        .ok_or(ReadError::Unsupported)
        .and_then(read_item);
    if board.changeCount() != revision {
        return Err(ReadError::Changed);
    }
    result
}

pub(super) fn read_item(item: &NSPasteboardItem) -> Result<Snapshot, ReadError> {
    let types = item.types();
    // Finder may offer a file URL, a display name and an icon for one file.
    // Treating the display name or icon as the payload would silently lose data.
    if types.containsObject(unsafe { NSPasteboardTypeFileURL }) {
        return Err(ReadError::Unsupported);
    }
    let jpeg = NSString::from_str("public.jpeg");
    for kind in [
        unsafe { NSPasteboardTypePNG },
        unsafe { NSPasteboardTypeTIFF },
        &jpeg,
    ] {
        if types.containsObject(kind) {
            let data = item.dataForType(kind).ok_or(ReadError::InvalidImage)?;
            return png(&data);
        }
    }
    let value = item
        .stringForType(unsafe { NSPasteboardTypeString })
        .filter(|value| !value.is_empty())
        .ok_or(ReadError::Unsupported)?;
    if value.len() > file_templates::MAX_BYTES {
        return Err(ReadError::TooMuchText);
    }
    Ok(Snapshot {
        bytes: value.to_string().into_bytes().into(),
        dimensions: None,
    })
}

fn png(data: &NSData) -> Result<Snapshot, ReadError> {
    if data.len() > INPUT_LIMIT {
        return Err(ReadError::ImageTooLarge);
    }
    let bitmap = NSBitmapImageRep::imageRepWithData(data).ok_or(ReadError::InvalidImage)?;
    let (width, height) = (bitmap.pixelsWide(), bitmap.pixelsHigh());
    if width <= 0 || height <= 0 {
        return Err(ReadError::InvalidImage);
    }
    if width > EDGE_LIMIT || height > EDGE_LIMIT || width * height > PIXEL_LIMIT {
        return Err(ReadError::ImageTooLarge);
    }
    // SAFETY: An empty dictionary supplies no untyped image properties.
    let encoded = unsafe {
        bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())
    }
    .filter(|data| !data.is_empty())
    .ok_or(ReadError::InvalidImage)?;
    if encoded.len() > PNG_LIMIT {
        return Err(ReadError::ImageTooLarge);
    }
    Ok(Snapshot {
        bytes: encoded.to_vec().into(),
        dimensions: Some([width, height]),
    })
}
