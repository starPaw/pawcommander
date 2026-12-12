use super::*;
use crate::{operations::Progress, vfs::file_templates::CreatedFile};
use image::ImageEncoder;
use objc2::rc::{autoreleasepool, Retained};
use objc2_app_kit::{
    NSBitmapImageRep, NSPasteboard, NSPasteboardItem, NSPasteboardTypeFileURL, NSPasteboardTypePNG,
    NSPasteboardTypeString, NSPasteboardTypeTIFF,
};
use objc2_foundation::{NSData, NSString};

fn text_item(value: &str) -> Retained<NSPasteboardItem> {
    let item = NSPasteboardItem::new();
    assert!(item.setString_forType(&NSString::from_str(value), unsafe {
        NSPasteboardTypeString
    }));
    item
}

fn fixture_png() -> Retained<NSData> {
    let mut image = Vec::new();
    image::codecs::png::PngEncoder::new(&mut image)
        .write_image(
            &[255, 0, 0, 255, 0, 0, 255, 255],
            2,
            1,
            image::ExtendedColorType::Rgba8,
        )
        .unwrap();
    NSData::with_bytes(&image)
}

#[test]
fn text_snapshot_keeps_utf8_and_line_endings_after_conflict_and_clipboard_change() {
    autoreleasepool(|_| {
        let value = "# Poznámky\r\nСнимок 🐈\n";
        let item = text_item(value);
        let snapshot = snapshot::read_item(&item).unwrap();
        assert_eq!(snapshot.extension(), "txt");
        assert!(
            item.setString_forType(&NSString::from_str("changed"), unsafe {
                NSPasteboardTypeString
            })
        );
        let root = tempfile::tempdir().unwrap();
        let directory = Location::Local(root.path().to_path_buf());
        let job = |name: &str| NewFile {
            directory: directory.clone(),
            name: name.into(),
            source: Source::Clipboard(Arc::clone(&snapshot.bytes)),
        };
        let occupied = root.path().join("notes.md");
        std::fs::write(&occupied, "original").unwrap();
        assert!(job("notes.md").create(&mut Progress::default()).is_err());
        assert_eq!(std::fs::read(&occupied).unwrap(), b"original");
        assert!(job("../escape.md")
            .create(&mut Progress::default())
            .is_err());
        let saved = job("fresh.md").create(&mut Progress::default()).unwrap();
        assert_eq!(
            std::fs::read(saved.target.path()).unwrap(),
            value.as_bytes()
        );
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 2);
    });
}

#[test]
fn png_and_tiff_items_create_png_without_confusing_the_image_with_its_caption() {
    autoreleasepool(|_| {
        let source = fixture_png();
        let bitmap = NSBitmapImageRep::imageRepWithData(&source).unwrap();
        let tiff = bitmap.TIFFRepresentation().unwrap();
        for (kind, data) in [
            (unsafe { NSPasteboardTypePNG }, &source),
            (unsafe { NSPasteboardTypeTIFF }, &tiff),
        ] {
            let item = text_item("caption");
            assert!(item.setData_forType(data, kind));
            let snapshot = snapshot::read_item(&item).unwrap();
            assert_eq!(snapshot.dimensions, Some([2, 1]));
            assert_eq!(snapshot.extension(), "png");
            let decoded =
                image::load_from_memory_with_format(&snapshot.bytes, image::ImageFormat::Png)
                    .unwrap();
            let pixels = decoded.to_rgba8();
            assert_eq!(pixels.dimensions(), (2, 1));
            assert!(pixels[(0, 0)][0] > 200 && pixels[(1, 0)][2] > 200);
        }
    });
}

#[test]
fn rejects_empty_oversized_and_file_url_items_instead_of_pasting_the_display_name() {
    autoreleasepool(|_| {
        assert!(matches!(
            snapshot::read_item(&text_item("")),
            Err(ReadError::Unsupported)
        ));
        let item = text_item("example.txt");
        assert!(
            item.setString_forType(&NSString::from_str("file:///example.txt"), unsafe {
                NSPasteboardTypeFileURL
            })
        );
        assert!(matches!(
            snapshot::read_item(&item),
            Err(ReadError::Unsupported)
        ));
        let too_large = "ё".repeat(file_templates::MAX_BYTES / 2 + 1);
        assert!(matches!(
            snapshot::read_item(&text_item(&too_large)),
            Err(ReadError::TooMuchText)
        ));
    });
}

#[test]
fn extension_changes_preserve_dotted_unicode_names_and_reject_empty_stems() {
    let mut name = "отчёт.1.TXT".to_owned();
    set_extension(&mut name, ".md");
    assert_eq!(name, "отчёт.1.md");
    set_extension(&mut name, ".txt");
    assert_eq!(name, "отчёт.1.txt");
    assert!(!has_extension(".md", ".md"));
    assert!(!has_extension("žluť", ".txt"));
    assert!(has_extension("фото.PNG", ".png"));
}

#[test]
fn confirmation_reveals_only_acknowledged_files_and_keeps_the_draft_on_failure() {
    let directory = Location::Local("/fixture/paste".into());
    let filename = "existing.txt".to_owned();
    let target = directory.join(&filename);
    let (reply, result) = mpsc::channel();
    let mut dialog = PasteFileDialog {
        directory,
        filename,
        capture: Phase::Finished(Ok(Snapshot {
            bytes: Arc::from(&b"draft"[..]),
            dimensions: None,
        })),
        focus_name: false,
        creating: Some(result),
        notice: None,
    };
    assert!(dialog.result().is_none());
    reply.send(Arc::new(Err("name occupied".into()))).unwrap();
    assert!(dialog.result().is_none());
    assert!(dialog.creating.is_none() && dialog.focus_name);
    assert_eq!(dialog.filename, "existing.txt");
    assert!(
        matches!(dialog.notice, Some((ref message, true)) if message.contains("name occupied"))
    );
    assert!(
        matches!(dialog.capture, Phase::Finished(Ok(ref snapshot)) if &*snapshot.bytes == b"draft")
    );
    let (reply, result) = mpsc::channel();
    dialog.creating = Some(result);
    reply
        .send(Arc::new(Ok(CreatedFile {
            target: target.clone(),
            cleanup_warning: None,
        })))
        .unwrap();
    assert_eq!(dialog.result(), Some(target));
}

#[test]
#[ignore = "requires a macOS pasteboard server, uses only a new private pasteboard"]
fn private_pasteboard_never_changes_on_read_and_rejects_stale_revisions() {
    autoreleasepool(|_| {
        let board = NSPasteboard::pasteboardWithUniqueName();
        board.clearContents();
        assert!(
            board.setString_forType(&NSString::from_str("initial"), unsafe {
                NSPasteboardTypeString
            })
        );
        let revision = board.changeCount();
        let saved = snapshot::read(&board, revision).unwrap();
        assert_eq!(board.changeCount(), revision);
        board.clearContents();
        assert!(board.setData_forType(Some(&fixture_png()), unsafe { NSPasteboardTypePNG }));
        assert!(matches!(
            snapshot::read(&board, revision),
            Err(ReadError::Changed)
        ));
        let revision = board.changeCount();
        let png = snapshot::read(&board, revision).unwrap();
        assert_eq!(board.changeCount(), revision);
        assert_eq!(png.dimensions, Some([2, 1]));
        assert_eq!(&*saved.bytes, b"initial");
        // SAFETY: releaseGlobally (oneway void) relinquishes only this unique test board.
        unsafe {
            let _: () = objc2::msg_send![&*board, releaseGlobally];
        }
    });
}
