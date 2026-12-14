use super::*;
use crate::{
    result_history::Outcome,
    vfs::protection::{Gate, Root},
};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use std::{fs, io::Cursor, os::unix::fs::symlink, thread, time::Duration};

fn fixture(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
    let image = RgbaImage::from_fn(width, height, |x, y| {
        if x < width / 2 {
            Rgba([218, 27, 19, 255])
        } else {
            Rgba([4, y as u8, x as u8, if y < height / 2 { 0 } else { 128 }])
        }
    });
    let mut buffer = Cursor::new(Vec::new());
    let mut output = DynamicImage::ImageRgba8(image);
    if format == ImageFormat::Jpeg {
        output = DynamicImage::ImageRgb8(output.to_rgb8());
    }
    output.write_to(&mut buffer, format).unwrap();
    buffer.into_inner()
}

fn run(bytes: &[u8], options: Options) -> (Info, Vec<u8>) {
    worker::encode(bytes, options, &Cancellation::default()).unwrap()
}

#[test]
fn png_keeps_alpha_and_longest_edge_never_enlarges() {
    let png = fixture(128, 80, ImageFormat::Png);
    for (edge, size) in [(0, [128, 80]), (64, [64, 40]), (8192, [128, 80])] {
        let (info, bytes) = run(
            &png,
            Options {
                edge,
                ..Default::default()
            },
        );
        assert_eq!(info.size, size);
        assert!(info.transparent);
        let bitmap = image::load_from_memory(&bytes).unwrap().to_rgba8();
        let x = bitmap.width() - 6;
        assert_eq!(bitmap.get_pixel(x, 5).0[3], 0);
        assert_eq!(bitmap.get_pixel(x, bitmap.height() - 6).0[3], 128);
        assert_eq!(bitmap.get_pixel(3, 3).0[3], 255);
    }
}

#[test]
fn jpeg_flattens_over_white_and_quality_changes_encoded_output() {
    let png = fixture(144, 80, ImageFormat::Png);
    let options = Options {
        format: Format::Jpeg,
        quality: 94,
        edge: 0,
    };
    let (info, bytes) = run(&png, options);
    assert!(info.transparent);
    let bitmap = image::load_from_memory(&bytes).unwrap().to_rgb8();
    assert!(bitmap.get_pixel(124, 4).0.iter().all(|c| *c > 238));
    assert_ne!(
        bytes,
        run(
            &png,
            Options {
                quality: 18,
                ..options
            }
        )
        .1
    );
}

#[test]
fn jpeg_orientation_is_applied_before_resizing_and_never_duplicated() {
    let mut jpeg = fixture(128, 80, ImageFormat::Jpeg);
    let exif =
        b"\xff\xe1\0\x22Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    jpeg.splice(2..2, exif.iter().copied());
    let (info, encoded) = run(
        &jpeg,
        Options {
            edge: 64,
            ..Default::default()
        },
    );
    assert_eq!(info.original, [128, 80]);
    assert_eq!(info.orientation, 6);
    assert_eq!(info.size, [40, 64]);
    let bitmap = image::load_from_memory(&encoded).unwrap().to_rgb8();
    assert!(bitmap.get_pixel(3, 3).0[0] > 180);
    assert!(bitmap.get_pixel(3, 60).0[0] < 50);
    let (again, _) = run(&encoded, Options::default());
    assert_eq!(again.orientation, 1);
    assert_eq!(again.size, [40, 64]);
}

#[test]
fn rejects_broken_oversized_animated_and_invalid_settings() {
    use image::{codecs::gif::GifEncoder, Frame};
    let mut animated = Vec::new();
    {
        let mut writer = GifEncoder::new(&mut animated);
        for value in [255, 0] {
            writer
                .encode_frame(Frame::new(RgbaImage::from_pixel(
                    8,
                    8,
                    Rgba([value, 0, 0, 255]),
                )))
                .unwrap();
        }
    }
    for bytes in [
        animated,
        b"not a picture".to_vec(),
        fixture(8193, 2, ImageFormat::Png),
    ] {
        assert!(worker::encode(&bytes, Options::default(), &Cancellation::default()).is_err());
    }
    let png = fixture(12, 12, ImageFormat::Png);
    for options in [
        Options {
            quality: 0,
            ..Default::default()
        },
        Options {
            edge: 8193,
            ..Default::default()
        },
    ] {
        assert!(worker::encode(&png, options, &Cancellation::default()).is_err());
    }
}

struct Sample {
    _temp: tempfile::TempDir,
    folder: PathBuf,
    out: PathBuf,
    files: Vec<Location>,
    png: Vec<u8>,
}
impl Sample {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().canonicalize().unwrap();
        let out = folder.join("output");
        fs::create_dir(&out).unwrap();
        let png = fixture(72, 36, ImageFormat::Png);
        let files = ["one.png", "two.png"]
            .into_iter()
            .map(|name| {
                let path = folder.join(name);
                fs::write(&path, &png).unwrap();
                Location::Local(path)
            })
            .collect();
        Self {
            _temp: temp,
            folder,
            out,
            files,
            png,
        }
    }
    fn plan(&self, options: Options) -> Result<Plan, TransferError> {
        estimate(
            self.files.clone(),
            self.out.clone(),
            options,
            &mut Progress::default(),
        )
    }
    fn untouched(&self) {
        for file in &self.files {
            assert_eq!(fs::read(file.path()).unwrap(), self.png);
        }
    }
}

#[test]
fn preview_has_no_side_effects_and_batch_publishes_exact_sizes_for_every_format() {
    for format in [Format::Png, Format::Tiff, Format::Jpeg] {
        let sample = Sample::new();
        let options = Options {
            format,
            ..Default::default()
        };
        let plan = sample.plan(options).unwrap();
        assert_eq!(fs::read_dir(&sample.out).unwrap().count(), 0);
        let expected = plan
            .items
            .iter()
            .map(|i| (i.target.clone(), i.info.bytes))
            .collect::<Vec<_>>();
        let mut progress = Progress::default();
        plan.execute(&mut progress).unwrap();
        for (path, size) in expected {
            let bytes = fs::read(path).unwrap();
            assert!(format.header(&bytes));
            assert_eq!(bytes.len(), size);
        }
        for file in &sample.files {
            assert_eq!(
                progress.results.root_outcome(file),
                Some(Outcome::Completed)
            );
        }
        assert!(sample.plan(options).is_err());
        sample.untouched();
    }
}

#[test]
fn replacement_of_source_or_output_directory_refuses_entire_batch() {
    for replace_folder in [false, true] {
        let sample = Sample::new();
        let plan = sample.plan(Options::default()).unwrap();
        if replace_folder {
            fs::rename(&sample.out, sample.folder.join("old")).unwrap();
            fs::create_dir(&sample.out).unwrap();
        } else {
            fs::rename(sample.files[1].path(), sample.folder.join("original")).unwrap();
            fs::write(sample.files[1].path(), &sample.png).unwrap();
        }
        assert!(plan.execute(&mut Progress::default()).is_err());
        assert_eq!(fs::read_dir(&sample.out).unwrap().count(), 0);
        sample.untouched();
    }
}

#[test]
fn source_links_destination_links_and_duplicate_names_are_rejected() {
    let sample = Sample::new();
    let alias = sample.folder.join("alias.png");
    symlink(sample.files[0].path(), &alias).unwrap();
    for inputs in [
        vec![Location::Local(alias)],
        vec![sample.files[0].clone(); 2],
        vec![sample.files[0].clone(); MAX_FILES + 1],
    ] {
        assert!(estimate(
            inputs,
            sample.out.clone(),
            Options::default(),
            &mut Progress::default()
        )
        .is_err());
    }
    let plan = sample.plan(Options::default()).unwrap();
    symlink(sample.files[0].path(), &plan.items[0].target).unwrap();
    assert!(plan.execute(&mut Progress::default()).is_err());
    assert!(sample.plan(Options::default()).is_err());
    sample.untouched();
}

#[test]
fn protected_folder_prompts_once_then_rechecks_conflicts() {
    for answer in [false, true] {
        let sample = Sample::new();
        let plan = sample.plan(Options::default()).unwrap();
        let mut progress = Progress::default();
        let root = Root::capture(Location::Local(sample.out.clone()), &mut progress).unwrap();
        let gate = Gate::attach(&mut progress, &[root], false, || {});
        let target = plan.items[1].target.clone();
        let path = target.clone();
        let respond = thread::spawn(move || {
            let request = gate.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(request.hits.len(), 2);
            if answer {
                fs::write(path, b"keep").unwrap();
            }
            request.reply.send(answer).unwrap();
        });
        let result = plan.execute(&mut progress);
        respond.join().unwrap();
        assert!(result.is_err());
        assert_eq!(matches!(result, Err(TransferError::Cancelled)), !answer);
        assert_eq!(
            fs::read_dir(&sample.out).unwrap().count(),
            usize::from(answer)
        );
        if answer {
            assert_eq!(fs::read(target).unwrap(), b"keep");
        }
        sample.untouched();
    }
}

#[test]
fn cancellation_during_estimation_and_after_first_publication_keeps_originals() {
    let sample = Sample::new();
    let mut progress = Progress::default();
    progress.cancellation().request();
    assert!(matches!(
        estimate(
            sample.files.clone(),
            sample.out.clone(),
            Options::default(),
            &mut progress
        ),
        Err(TransferError::Cancelled)
    ));
    let plan = sample.plan(Options::default()).unwrap();
    let target = plan.items[0].target.clone();
    let mut progress = Progress::default();
    let observed = target.clone();
    progress
        .cancellation()
        .set_checkpoint(move || observed.is_file());
    assert!(matches!(
        plan.execute(&mut progress),
        Err(TransferError::Cancelled)
    ));
    assert!(target.is_file());
    assert_eq!(fs::read_dir(&sample.out).unwrap().count(), 1);
    sample.untouched();
}

#[test]
fn cancellation_during_staging_leaves_no_copy_or_temporary_payload() {
    let sample = Sample::new();
    let plan = sample.plan(Options::default()).unwrap();
    let out = sample.out.clone();
    let mut progress = Progress::default();
    progress
        .cancellation()
        .set_checkpoint(move || fs::read_dir(&out).unwrap().next().is_some());
    assert!(matches!(
        plan.execute(&mut progress),
        Err(TransferError::Cancelled)
    ));
    assert_eq!(fs::read_dir(&sample.out).unwrap().count(), 0);
    sample.untouched();
}
