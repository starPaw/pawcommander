use super::super::{estimate, worker, Format, Options};
use super::*;
use crate::{operations::Progress, vfs::Location};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use std::{
    fs,
    io::{Cursor, Write},
};

fn options() -> Options {
    Options {
        format: Format::CleanPng,
        ..Default::default()
    }
}

fn image(format: ImageFormat) -> Vec<u8> {
    let mut image =
        DynamicImage::ImageRgba8(RgbaImage::from_pixel(32, 16, Rgba([40, 90, 120, 128])));
    if format == ImageFormat::Jpeg {
        image = DynamicImage::ImageRgb8(image.to_rgb8());
    }
    let mut output = Cursor::new(Vec::new());
    image.write_to(&mut output, format).unwrap();
    output.into_inner()
}

fn chunk(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    let mut crc = flate2::Crc::new();
    crc.update(&out[4..]);
    out.extend_from_slice(&crc.sum().to_be_bytes());
    out
}

fn personal_png() -> Vec<u8> {
    let mut source = image(ImageFormat::Png);
    source.splice(33..33, chunk(b"tEXt", b"Author\0Fixture-Identity"));
    source.splice(33..33, chunk(b"iTXt", b"Comment\0\0\0\0\0Fixture-Identity"));
    source
}

fn tagged_jpeg() -> Vec<u8> {
    // Little-endian TIFF. The first directory carries the camera make,
    // orientation and a pointer to a GPS subdirectory.
    let mut tiff = b"II*\0\x08\0\0\0\x03\0".to_vec();
    let mut entry = |id: u16, kind: u16, count: u32, value: u32| {
        tiff.extend_from_slice(&id.to_le_bytes());
        tiff.extend_from_slice(&kind.to_le_bytes());
        tiff.extend_from_slice(&count.to_le_bytes());
        tiff.extend_from_slice(&value.to_le_bytes());
    };
    entry(0x010f, 2, 10, 50);
    entry(0x0112, 3, 1, 6);
    entry(0x8825, 4, 1, 60);
    tiff.extend_from_slice(&[0; 4]);
    tiff.extend_from_slice(b"TestMaker\0");
    assert_eq!(tiff.len(), 60);
    tiff.extend_from_slice(b"\x02\0\x01\0\x02\0\x02\0\0\0N\0\0\0");
    tiff.extend_from_slice(b"\x02\0\x05\0\x03\0\0\0\x5a\0\0\0\0\0\0\0");
    assert_eq!(tiff.len(), 90);
    for value in [7u32, 1, 8, 1, 9, 1] {
        tiff.extend_from_slice(&value.to_le_bytes());
    }
    let mut app = vec![0xff, 0xe1];
    app.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
    app.extend_from_slice(b"Exif\0\0");
    app.extend_from_slice(&tiff);
    let mut jpeg = image(ImageFormat::Jpeg);
    jpeg.splice(2..2, app);
    jpeg
}

fn set_private_tag(file: &File) {
    // SAFETY: Only a synthetic, held file receives the test attribute.
    let result = unsafe {
        libc::fsetxattr(
            file.as_raw_fd(),
            c"com.pawcommander.test".as_ptr(),
            b"secret".as_ptr().cast(),
            6,
            0,
            0,
        )
    };
    assert_eq!(result, 0);
}

#[test]
fn rejects_metadata_trailing_payload_bad_crc_and_unsupported_critical_chunks() {
    let original = personal_png();
    assert!(!valid(&original, [32, 16]));
    let clean = strip(&original, [32, 16]).unwrap();
    assert!(valid(&clean, [32, 16]));
    assert_eq!(groups(&clean, true), Some(0));
    assert!(!valid(&clean, [16, 32]));
    for kind in [b"eXIf", b"iTXt", b"iCCP", b"zTXt", b"tIME", b"rNDm"] {
        let mut bytes = clean.clone();
        bytes.splice(33..33, chunk(kind, b"opaque metadata"));
        assert!(!valid(&bytes, [32, 16]));
        assert_eq!(strip(&bytes, [32, 16]).unwrap(), clean);
    }
    let mut unknown = clean.clone();
    unknown.splice(33..33, chunk(b"ZZZZ", b"private"));
    assert!(strip(&unknown, [32, 16]).is_none());
    let mut extra = clean.clone();
    extra.push(0);
    assert!(!valid(&extra, [32, 16]));
    let mut bad = clean;
    bad[32] ^= 1;
    assert!(!valid(&bad, [32, 16]));
    for end in 0..bad.len() {
        assert!(!valid(&bad[..end], [32, 16]));
    }
}

#[test]
fn gps_camera_and_orientation_are_read_without_storing_field_values() {
    let input = tagged_jpeg();
    let groups_in = groups(&input, false).unwrap();
    assert_eq!(groups_in & (GPS | PHOTO), GPS | PHOTO);
    let (info, bytes) = worker::encode(&input, options(), &Cancellation::default()).unwrap();
    assert_eq!(info.size, [16, 32]);
    assert!(info.categories().contains("GPS"));
    assert!(!info.categories().contains("TestMaker"));
    assert_eq!(groups(&bytes, true), Some(0));
    assert!(valid(&bytes, [16, 32]));
    assert!(!bytes.windows(9).any(|w| w == b"TestMaker"));
}

#[test]
fn output_is_checked_again_after_writing_and_rejects_extended_attributes() {
    let clean = strip(&personal_png(), [32, 16]).unwrap();
    let cancel = Cancellation::default();
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&clean).unwrap();
    check_file(&mut file, &clean, [32, 16], &cancel).unwrap();
    set_private_tag(&file);
    assert!(check_file(&mut file, &clean, [32, 16], &cancel).is_err());
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&personal_png()).unwrap();
    assert!(check_file(&mut file, &personal_png(), [32, 16], &cancel).is_err());
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(&clean).unwrap();
    file.rewind().unwrap();
    file.write_all(b"oops").unwrap();
    assert!(check_file(&mut file, &clean, [32, 16], &cancel).is_err());
}

#[test]
fn saves_verified_png_copies_without_changing_original_files_or_tags() {
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().canonicalize().unwrap();
    let first = folder.join("private.png");
    let second = folder.join("camera.jpg");
    fs::write(&first, personal_png()).unwrap();
    fs::write(&second, tagged_jpeg()).unwrap();
    set_private_tag(&File::open(&first).unwrap());
    let paths = vec![
        Location::Local(first.clone()),
        Location::Local(second.clone()),
    ];
    let mut progress = Progress::default();
    let plan = estimate(paths.clone(), folder.clone(), options(), &mut progress).unwrap();
    plan.execute(&mut progress).unwrap();
    let png = fs::read(folder.join("private.png.clean.png")).unwrap();
    assert!(valid(&png, [32, 16]));
    assert_eq!(
        image::load_from_memory(&png)
            .unwrap()
            .to_rgba8()
            .get_pixel(2, 2)
            .0[3],
        128
    );
    assert!(valid(
        &fs::read(folder.join("camera.jpg.clean.png")).unwrap(),
        [16, 32]
    ));
    assert_eq!(fs::read(&first).unwrap(), personal_png());
    assert_eq!(fs::read(&second).unwrap(), tagged_jpeg());
    let original = File::open(&first).unwrap();
    // SAFETY: Query only the attribute on our held original.
    assert_eq!(
        unsafe {
            libc::fgetxattr(
                original.as_raw_fd(),
                c"com.pawcommander.test".as_ptr(),
                std::ptr::null_mut(),
                0,
                0,
                0,
            )
        },
        6
    );
    assert!(estimate(paths, folder, options(), &mut progress).is_err());
}

#[test]
fn clean_mode_does_not_allow_unreviewed_dimension_changes() {
    let settings = Options {
        edge: 100,
        ..options()
    };
    assert!(worker::encode(&personal_png(), settings, &Cancellation::default()).is_err());
}
