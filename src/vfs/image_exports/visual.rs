//! Local pixel snapshots for visual tools. Only the helper sees untrusted
//! image bytes. The parent decodes its newly rendered and bounded sRGB PNG.
use super::{reader, source_bytes, supported, worker, Directory, Options, Stamp};
use crate::{
    i18n::text,
    operations::{Cancellation, Progress, TransferError},
};
use image::{ImageFormat, ImageReader, Rgba, RgbaImage};
use std::{
    io::Cursor,
    path::{Path, PathBuf},
};

pub(crate) mod similar;
#[cfg(test)]
mod tests;

const SIDE: u32 = 4096;
const PIXELS: u32 = 16 * 1024 * 1024;

pub(crate) struct Picture {
    pub(crate) image: RgbaImage,
    folder: Directory,
    name: String,
    stamp: Stamp,
}

impl Picture {
    pub(crate) fn verify(&self) -> Result<(), TransferError> {
        let directory = self.folder.reopen()?;
        if reader(&directory, &self.name)?.1 != self.stamp {
            return Err(changed());
        }
        Ok(())
    }
}

fn changed() -> TransferError {
    text!("Изображение или папка изменились. Обновите сравнение.").into()
}
fn unsupported() -> TransferError {
    text!("Нужны обычные локальные изображения без ссылок.").into()
}
fn large() -> TransferError {
    text!("Для сравнения нужна общая область не более 4096 пикселей по каждой стороне.").into()
}

pub(crate) fn load(
    path: &Path,
    edge: u32,
    progress: &mut Progress,
) -> Result<Picture, TransferError> {
    load_checked(path, edge, progress, None)
}

fn load_checked(
    path: &Path,
    edge: u32,
    progress: &mut Progress,
    expected: Option<&similar::Version>,
) -> Result<Picture, TransferError> {
    progress.check_cancelled()?;
    progress.item(path);
    if !supported(path) || edge > SIDE {
        return Err(unsupported());
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(unsupported)?;
    let parent = path.parent().ok_or_else(unsupported)?;
    let (folder, dir) = Directory::read(parent)?;
    let (_, stamp) = reader(&dir, name)?;
    if let Some(expected) = expected {
        expected.verify_opened(&folder, stamp)?;
    }
    let cancel = progress.cancellation();
    let data = source_bytes(&dir, name, stamp, &cancel)?;
    let (info, rendered) = worker::encode(
        &data,
        Options {
            edge,
            ..Default::default()
        },
        &cancel,
    )?;
    drop(data);
    let [width, height] = info.size;
    if width.max(height) > SIDE || width * height > PIXELS {
        return Err(large());
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(width);
    limits.max_image_height = Some(height);
    limits.max_alloc = Some(u64::from(width) * u64::from(height) * 8 + 1024 * 1024);
    let mut png = ImageReader::with_format(Cursor::new(rendered), ImageFormat::Png);
    png.limits(limits);
    let image = png.decode().map_err(|_| unsupported())?.into_rgba8();
    if image.dimensions() != (width, height) {
        return Err(unsupported());
    }
    cancel.check()?;
    let result = Picture {
        image,
        folder,
        name: name.to_owned(),
        stamp,
    };
    result.verify()?;
    Ok(result)
}

pub(crate) struct Pair {
    pub(crate) images: [RgbaImage; 3],
    pub(crate) changed: usize,
    pub(crate) total: usize,
}

const FIRST: Rgba<u8> = Rgba([36, 176, 238, 255]);
const SECOND: Rgba<u8> = Rgba([242, 174, 38, 255]);
const COLOR: Rgba<u8> = Rgba([255, 56, 116, 255]);
const ALPHA: Rgba<u8> = Rgba([176, 104, 255, 255]);

fn differences(
    first: &RgbaImage,
    second: &RgbaImage,
    cancel: &Cancellation,
) -> Result<(RgbaImage, usize, usize), TransferError> {
    let width = first.width().max(second.width());
    let height = first.height().max(second.height());
    if width.max(height) > SIDE || width * height > PIXELS {
        return Err(large());
    }
    let mut changed = 0;
    let mut total = 0;
    let mut output = RgbaImage::new(width, height);
    for (y, row) in output.rows_mut().enumerate() {
        cancel.check()?;
        for (x, pixel) in row.enumerate() {
            let at = |img: &RgbaImage| img.get_pixel_checked(x as u32, y as u32).copied();
            let (a, b) = (at(first), at(second));
            *pixel = match (a, b) {
                (None, None) => continue,
                (Some(_), None) => FIRST,
                (None, Some(_)) => SECOND,
                (Some(a), Some(b)) if a[3] != b[3] => ALPHA,
                (Some(a), Some(b)) if a[3] != 0 && a != b => COLOR,
                (Some(a), Some(_)) => {
                    // Only rendered color counts. Hidden RGB beneath zero
                    // alpha is not observable in either source.
                    let luma = (u16::from(a[0]) + 2 * u16::from(a[1]) + u16::from(a[2])) / 12;
                    total += 1;
                    *pixel = Rgba([luma as u8, luma as u8, luma as u8, a[3]]);
                    continue;
                }
            };
            changed += 1;
            total += 1;
        }
    }
    cancel.check()?;
    Ok((output, changed, total))
}

pub(crate) fn compare(paths: [PathBuf; 2], progress: &mut Progress) -> Result<Pair, TransferError> {
    let [first, second] = &paths;
    let a = load(first, 0, progress)?;
    let b = load(second, 0, progress)?;
    compare_loaded(a, b, progress)
}

fn compare_loaded(a: Picture, b: Picture, progress: &mut Progress) -> Result<Pair, TransferError> {
    let (diff, changed, total) = differences(&a.image, &b.image, &progress.cancellation())?;
    a.verify()?;
    b.verify()?;
    progress.check_cancelled()?;
    Ok(Pair {
        images: [a.image, b.image, diff],
        changed,
        total,
    })
}
