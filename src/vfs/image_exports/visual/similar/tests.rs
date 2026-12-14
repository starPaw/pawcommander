use super::*;
use crate::operations::Cancellation;
use image::{
    imageops::{crop_imm, resize, FilterType},
    Rgba,
};
use std::fs;

fn scene() -> RgbaImage {
    RgbaImage::from_fn(160, 120, |x, y| {
        let color = if (x as i32 - 102).pow(2) + (y as i32 - 36).pow(2) < 16 * 16 {
            [255, 216, 39]
        } else if y > 76 + x % 11 {
            [18, 110, (x % 144) as u8]
        } else if x > 33 && x < 74 && y > 31 {
            [211, 53, 38]
        } else if x > 84 && y > 58 {
            [42, 52, 101]
        } else {
            [(x + 14) as u8, (y + 59) as u8, 207]
        };
        Rgba([color[0], color[1], color[2], 255])
    })
}

fn check(left: &RgbaImage, right: &RgbaImage) -> Option<Score> {
    let cancel = Cancellation::default();
    let a = Table::build(left, &cancel).unwrap();
    let b = Table::build(right, &cancel).unwrap();
    a.compare(&b, &cancel).unwrap()
}

#[test]
fn detects_reduced_and_jpeg_compressed_photos() {
    let source = scene();
    let small = resize(&source, 80, 60, FilterType::Triangle);
    let resized = check(&source, &small).unwrap();
    assert!(
        (95..100).contains(&resized.percent) && !resized.cropped,
        "{resized:?}"
    );
    let mut bytes = Vec::new();
    let rgb = image::DynamicImage::ImageRgba8(source.clone()).to_rgb8();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 37)
        .encode_image(&rgb)
        .unwrap();
    let jpeg = image::load_from_memory(&bytes).unwrap().to_rgba8();
    let score = check(&source, &jpeg).unwrap();
    assert!(
        (90..100).contains(&score.percent) && !score.cropped,
        "{score:?}"
    );
}

#[test]
fn recognizes_an_off_center_crop_in_both_directions_even_after_resizing() {
    let source = scene();
    let crop = crop_imm(&source, 29, 18, 96, 79).to_image();
    let reduced = resize(&crop, 72, 59, FilterType::Triangle);
    for value in [crop, reduced] {
        let forward = check(&source, &value).unwrap();
        assert!(forward.cropped && forward.percent >= 84, "{forward:?}");
        assert_eq!(check(&value, &source), Some(forward));
    }
}

#[test]
fn rejects_unrelated_images_uniform_color_and_tiny_patches() {
    let source = scene();
    let different = RgbaImage::from_fn(160, 120, |x, y| {
        if (x / 13 + y / 17) % 2 == 0 {
            Rgba([15, 17, 17, 255])
        } else {
            Rgba([227, 34, 120, 255])
        }
    });
    assert_eq!(check(&source, &different), None);
    let red = RgbaImage::from_pixel(120, 80, Rgba([255, 0, 0, 255]));
    let blue = RgbaImage::from_pixel(120, 80, Rgba([0, 0, 255, 255]));
    assert_eq!(check(&red, &blue), None);
    assert_eq!(check(&red, &source), None);
    assert!(Table::build(&RgbaImage::new(8, 12), &Cancellation::default()).is_err());
    let patch = crop_imm(&source, 0, 0, 16, 16).to_image();
    assert_eq!(check(&source, &patch), None);
}

#[test]
fn cancellation_during_window_search_aborts_without_partial_matches() {
    let source = scene();
    let crop = crop_imm(&source, 29, 18, 96, 79).to_image();
    let cancel = Cancellation::default();
    let a = Table::build(&source, &cancel).unwrap();
    let b = Table::build(&crop, &cancel).unwrap();
    let mut calls = 0;
    cancel.set_checkpoint(move || {
        calls += 1;
        calls > 5
    });
    assert!(matches!(
        a.compare(&b, &cancel),
        Err(TransferError::Cancelled)
    ));
}

#[test]
fn folder_search_is_local_shallow_sorted_and_rechecks_selected_match() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().canonicalize().unwrap();
    let file = folder.join("source.png");
    let source = scene();
    source.save(&file).unwrap();
    fs::copy(&file, folder.join("exact.png")).unwrap();
    fs::hard_link(&file, folder.join("same-inode.png")).unwrap();
    fs::copy(&file, folder.join(".hidden.png")).unwrap();
    fs::create_dir(folder.join("nested")).unwrap();
    fs::copy(&file, folder.join("nested/child.png")).unwrap();
    crop_imm(&source, 29, 18, 96, 79)
        .to_image()
        .save(folder.join("crop.png"))
        .unwrap();
    fs::write(folder.join("broken.jpg"), b"bad").unwrap();
    std::os::unix::fs::symlink(&file, folder.join("alias.png")).unwrap();
    let mut p = Progress::default();
    let report = find(file.clone(), folder.clone(), false, &mut p).unwrap();
    assert_eq!(report.scanned, 2);
    assert_eq!(report.warnings.len(), 2);
    assert_eq!(report.hits.len(), 2);
    assert_eq!(report.hits[0].path(), folder.join("exact.png"));
    assert_eq!(report.hits[0].score.percent, 100);
    assert!(report.hits[1].score.cropped);
    let checked = report.review(&report.hits[1]);
    let pair = report.review(&report.hits[1]).check(&mut p).unwrap();
    assert_eq!(pair.paths(), [file.clone(), folder.join("crop.png")]);
    assert!(pair.compare(&mut p).unwrap().changed > 0);
    fs::rename(folder.join("crop.png"), folder.join("retained.png")).unwrap();
    fs::copy(&file, folder.join("crop.png")).unwrap();
    assert!(checked.check(&mut p).is_err());
    assert!(pair.compare(&mut p).is_err());
    assert_eq!(
        fs::read(file).unwrap(),
        fs::read(folder.join("exact.png")).unwrap()
    );
}

#[test]
fn full_comparison_refuses_a_replaced_version_even_after_successful_review() {
    for replace_first in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().canonicalize().unwrap();
        let reference = folder.join("a.png");
        let candidate = folder.join("b.png");
        scene().save(&reference).unwrap();
        fs::copy(&reference, &candidate).unwrap();
        let mut progress = Progress::default();
        let report = find(reference.clone(), folder.clone(), false, &mut progress).unwrap();
        let reviewed = report.review(&report.hits[0]).check(&mut progress).unwrap();
        let path = if replace_first {
            &reference
        } else {
            &candidate
        };
        let previous = folder.join("retained.png");
        fs::rename(path, &previous).unwrap();
        // Preserve the exact contents and filename, but change the inode.
        fs::copy(&previous, path).unwrap();
        assert!(reviewed.compare(&mut progress).is_err());
        assert_eq!(
            super::super::compare([reference, candidate], &mut progress)
                .unwrap()
                .changed,
            0
        );
    }
}

#[test]
fn excluded_entries_do_not_consume_the_candidate_budget() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().canonicalize().unwrap();
    let reference = folder.join("source.png");
    scene().save(&reference).unwrap();
    for index in 0..=MAX_IMAGES {
        fs::hard_link(&reference, folder.join(format!("same-{index}.png"))).unwrap();
    }
    fs::create_dir(folder.join("folder.jpg")).unwrap();
    std::os::unix::fs::symlink(&reference, folder.join("alias.png")).unwrap();
    let candidate = folder.join("z-copy.png");
    fs::copy(&reference, &candidate).unwrap();
    let report = find(reference, folder, false, &mut Progress::default()).unwrap();
    assert_eq!(report.scanned, 1);
    assert_eq!(report.hits.len(), 1);
    assert_eq!(report.hits[0].path(), candidate);
    assert_eq!(report.warnings.len(), 2);
}

#[test]
fn alternating_stripes_and_plain_gray_do_not_match_even_if_grid_means_agree() {
    let stripes = RgbaImage::from_fn(100, 100, |x, _| {
        let level = if x % 2 == 0 { 0 } else { 255 };
        Rgba([level, level, level, 255])
    });
    let gray = RgbaImage::from_pixel(100, 100, Rgba([128, 128, 128, 255]));
    assert_eq!(check(&stripes, &gray), None);
    assert_eq!(check(&gray, &stripes), None);
    assert_eq!(check(&stripes, &stripes).unwrap().percent, 100);
}
