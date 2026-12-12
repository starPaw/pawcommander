use super::*;
use std::fs;

#[test]
fn detects_single_channel_change_alpha_and_hidden_rgb() {
    let mut first = RgbaImage::from_pixel(4, 1, Rgba([80, 30, 10, 170]));
    first.get_pixel_mut(2, 0)[3] = 0;
    let mut second = first.clone();
    second.get_pixel_mut(0, 0)[0] += 1;
    second.get_pixel_mut(1, 0)[3] -= 1;
    second.get_pixel_mut(2, 0)[0] += 13;
    let (map, changed, total) = differences(&first, &second, &Cancellation::default()).unwrap();
    assert_eq!((changed, total), (2, 4));
    assert_eq!(*map.get_pixel(0, 0), COLOR);
    assert_eq!(*map.get_pixel(1, 0), ALPHA);
    assert_eq!(map.get_pixel(2, 0)[3], 0);
    assert_eq!(map.get_pixel(3, 0)[3], 170);
}

#[test]
fn unequal_extents_are_not_stretched_or_counted_twice() {
    let a = RgbaImage::new(4, 2);
    let b = RgbaImage::new(2, 3);
    let (map, changed, total) = differences(&a, &b, &Cancellation::default()).unwrap();
    assert_eq!(map.dimensions(), (4, 3));
    assert_eq!((changed, total), (6, 10));
    assert_eq!(*map.get_pixel(3, 1), FIRST);
    assert_eq!(*map.get_pixel(1, 2), SECOND);
    assert_eq!(*map.get_pixel(3, 2), Rgba([0, 0, 0, 0]));
}

#[test]
fn cancellation_and_limits_abort_before_publication() {
    let a = RgbaImage::new(48, 32);
    let cancel = Cancellation::default();
    cancel.request();
    assert!(matches!(
        differences(&a, &a, &cancel),
        Err(TransferError::Cancelled)
    ));
    let too_wide = RgbaImage::new(SIDE + 1, 1);
    assert!(differences(&a, &too_wide, &Cancellation::default()).is_err());
}

#[test]
fn local_pair_is_rechecked_and_the_originals_are_preserved() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().canonicalize().unwrap();
    let first = folder.join("a.png");
    let second = folder.join("b.png");
    let mut a = RgbaImage::from_pixel(64, 32, Rgba([11, 99, 211, 255]));
    a.save(&first).unwrap();
    let original = fs::read(&first).unwrap();
    fs::copy(&first, &second).unwrap();
    let paths = [first.clone(), second.clone()];
    let mut progress = Progress::default();
    assert_eq!(compare(paths.clone(), &mut progress).unwrap().changed, 0);
    a.get_pixel_mut(0, 0)[0] = 211;
    a.save(&second).unwrap();
    let result = compare(paths, &mut progress).unwrap();
    assert_eq!(result.changed, 1);
    assert_eq!(fs::read(&first).unwrap(), original);
    let held = load(&second, 32, &mut progress).unwrap();
    assert_eq!(held.image.dimensions(), (32, 16));
    fs::rename(&second, folder.join("kept.png")).unwrap();
    fs::copy(&first, &second).unwrap();
    assert!(held.verify().is_err());
    let alias = folder.join("link.png");
    std::os::unix::fs::symlink(&second, &alias).unwrap();
    assert!(load(&alias, 0, &mut progress).is_err());
}
