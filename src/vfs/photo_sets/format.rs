//! Group by the exact basename, folding only ASCII extensions. A secondary
//! portable name check in the planner rejects case and Unicode aliases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Part {
    Raw,
    Jpeg,
    Xmp,
}

fn image(extension: &str) -> Option<Part> {
    match extension.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Some(Part::Jpeg),
        "3fr" | "arw" | "cr2" | "cr3" | "crw" | "dcr" | "dng" | "erf" | "fff" | "iiq" | "kdc"
        | "mef" | "mos" | "mrw" | "nef" | "nrw" | "orf" | "pef" | "raf" | "raw" | "rw2" | "rwl"
        | "sr2" | "srf" | "srw" | "x3f" => Some(Part::Raw),
        _ => None,
    }
}

pub(super) fn split(name: &str) -> Option<(&str, &str, Part)> {
    if name.starts_with('.') || name.contains('/') {
        return None;
    }
    let (base, ext) = name.rsplit_once('.')?;
    let (stem, part) = if ext.eq_ignore_ascii_case("xmp") {
        let stem = base
            .rsplit_once('.')
            .filter(|(_, kind)| image(kind).is_some())
            .map_or(base, |(stem, _)| stem);
        (stem, Part::Xmp)
    } else {
        (base, image(ext)?)
    };
    (!stem.is_empty()).then_some((stem, &name[stem.len()..], part))
}

pub(super) fn coherent<'a>(members: impl Iterator<Item = (&'a str, Part)>) -> bool {
    let mut raw = None;
    let mut jpeg = None;
    let mut sidecars = Vec::new();
    for (suffix, kind) in members {
        match kind {
            Part::Raw => {
                if raw.replace(suffix).is_some() {
                    return false;
                }
            }
            Part::Jpeg => {
                if jpeg.replace(suffix).is_some() {
                    return false;
                }
            }
            Part::Xmp => sidecars.push(suffix),
        }
    }
    if raw.is_none() && jpeg.is_none() {
        return false;
    }
    let mut unique = std::collections::BTreeSet::new();
    for suffix in sidecars {
        let Some((image, _)) = suffix.rsplit_once('.') else {
            return false;
        };
        if !unique.insert(image.to_ascii_lowercase())
            || !image.is_empty()
                && ![raw, jpeg]
                    .into_iter()
                    .flatten()
                    .any(|name| name.eq_ignore_ascii_case(image))
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn photo_sets_preserve_original_extensions_and_double_sidecars() {
        for name in [
            "DSC.001.NEF",
            "DSC.001.nef.xMp",
            "DSC.001.JpEg",
            "DSC.001.XMP",
        ] {
            let (stem, suffix, _) = split(name).unwrap();
            assert_eq!(stem, "DSC.001");
            assert_eq!(
                format!("Съёмка 1{suffix}"),
                name.replace("DSC.001", "Съёмка 1")
            );
        }
        for name in [
            ".DSC.cr3",
            "._DSC.jpg",
            "DSC.txt",
            "camera/DSC.dng",
            "x.jpg.tmp",
            "x.heic",
        ] {
            assert!(split(name).is_none());
        }
    }

    #[test]
    fn photo_sets_do_not_guess_between_duplicate_pairs_or_orphans() {
        let valid = |names: &[&str]| {
            coherent(names.iter().map(|name| {
                let (_, suffix, part) = split(name).unwrap();
                (suffix, part)
            }))
        };
        assert!(valid(&["A.CR3", "A.jpeg", "A.cr3.xmp", "A.xmp"]));
        assert!(valid(&["A.JPG"]));
        assert!(valid(&["A.RW2"]));
        assert!(!valid(&["A.CR3", "A.DNG", "A.jpg"]));
        assert!(!valid(&["A.jpg", "A.jpeg"]));
        assert!(!valid(&["A.xmp"]));
        assert!(!valid(&["A.jpg", "A.cr3.xmp"]));
        assert!(!valid(&["A.cr3", "A.xmp", "A.XMP"]));
    }
}
