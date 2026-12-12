use super::files::Outcome;
use crate::{
    i18n::text,
    macos_file_url,
    operations::{Cancellation, TransferError},
};
use objc2::rc::{autoreleasepool, Retained};
use objc2_app_kit::NSView;
use objc2_foundation::{MainThreadMarker, NSArray, NSObject, NSString, NSURL};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::path::{Path, PathBuf};

unsafe extern "C" {
    fn paw_share_begin(
        view: &NSView,
        urls: &NSArray<NSURL>,
        summary: &NSString,
        unavailable: &NSString,
        cancel: &NSString,
    ) -> *mut NSObject;
    fn paw_share_status(session: &NSObject) -> i32;
    fn paw_share_release_ui(session: &NSObject);
}

pub(super) type Items = Vec<Retained<NSURL>>;

pub(super) fn prepare(
    folder: &Path,
    paths: &[PathBuf],
    cancel: &Cancellation,
) -> Result<Items, TransferError> {
    autoreleasepool(|_| {
        super::files::prepare(folder, paths, cancel, |path, is_dir| {
            macos_file_url::from_path(path, is_dir).ok()
        })
    })
}

pub(super) struct Menu {
    session: Retained<NSObject>,
    _main: MainThreadMarker,
}

impl Menu {
    pub(super) fn open(frame: &eframe::Frame, urls: &[Retained<NSURL>]) -> Result<Self, Outcome> {
        let main = MainThreadMarker::new().ok_or(Outcome::Unavailable)?;
        let handle = frame.window_handle().map_err(|_| Outcome::Unavailable)?;
        let RawWindowHandle::AppKit(raw) = handle.as_raw() else {
            return Err(Outcome::Unavailable);
        };
        // SAFETY: AppKit's main thread holds a live borrowed frame. The bridge
        // copies the arguments and keeps only a weak reference to its view.
        let view = unsafe { &*raw.ns_view.cast::<NSView>().as_ptr() };
        let summary = crate::tr_format!("Selected: {}", urls.len());
        let object = unsafe {
            paw_share_begin(
                view,
                &NSArray::from_retained_slice(urls),
                &NSString::from_str(&summary),
                &NSString::from_str(text!("AirDrop недоступен")),
                &NSString::from_str(text!("Отмена")),
            )
        };
        // SAFETY: paw_share_begin returns nil or one retained reference.
        let session = unsafe { Retained::from_raw(object) }.ok_or(Outcome::Unavailable)?;
        Ok(Self {
            session,
            _main: main,
        })
    }

    pub(super) fn poll(&self) -> Outcome {
        // SAFETY: self owns the bridge on its creating main thread.
        Outcome::from_native(unsafe { paw_share_status(&self.session) })
    }
}

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: called once on the main thread before releasing our retain.
        unsafe {
            paw_share_release_ui(&self.session);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sharing_prepares_local_urls_but_does_not_invoke_a_service() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("test # %");
        let folder = temp.path().join("folder");
        std::fs::write(&file, b"one").unwrap();
        std::fs::create_dir(&folder).unwrap();
        let files = prepare(
            temp.path(),
            &[file.clone(), folder.clone()],
            &Cancellation::default(),
        )
        .unwrap();
        assert_eq!(macos_file_url::to_path(&files[0]), Some(file));
        assert_eq!(macos_file_url::to_path(&files[1]), Some(folder));
        assert!(!files[0].hasDirectoryPath());
        assert!(files[1].hasDirectoryPath());
    }
}
