pub(crate) mod metrics;
pub(crate) mod updates;

use eframe::egui;
use objc2_foundation::NSURL;
use std::{fs::Metadata, path::Path};

const ICON_EDGE: usize = 128;

pub(crate) fn is_bundle(path: &Path, metadata: &Metadata) -> bool {
    metadata.is_dir()
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("app"))
}

pub(crate) fn icon(path: &Path) -> Option<egui::ColorImage> {
    let url = crate::macos_file_url::from_path(path, true).ok()?;
    let mut pixels = vec![0; ICON_EDGE * ICON_EDGE * 4];
    // SAFETY: The URL and writable RGBA buffer stay live for the call.
    let drawn = unsafe { paw_app_icon(&url, pixels.as_mut_ptr(), ICON_EDGE) };
    drawn.then(|| egui::ColorImage::from_rgba_premultiplied([ICON_EDGE; 2], &pixels))
}

unsafe extern "C" {
    fn paw_app_icon(url: &NSURL, pixels: *mut u8, edge: usize) -> bool;
}
