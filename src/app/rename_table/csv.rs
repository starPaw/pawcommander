//! Strict two-column UTF-8 input. Do not recover from malformed records:
//! shifting one field to another row can give a different file a valid name.
use icu_normalizer::ComposingNormalizerBorrowed;
use std::{
    collections::{HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

const MAX_FILE: usize = 4 * 1024 * 1024;
const MAX_FIELD: usize = 4096;

#[derive(Debug)]
pub(super) enum Error {
    Io(io::Error),
    NotRegular,
    Changed,
    Size,
    Encoding,
    Format(usize),
    Unknown(usize),
    Ambiguous(usize),
    Repeat(usize),
    Empty,
    Cancelled,
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

fn identity(info: &fs::Metadata) -> (u64, u64, u64, i64, i64) {
    (
        info.dev(),
        info.ino(),
        info.len(),
        info.ctime(),
        info.ctime_nsec(),
    )
}

pub(super) fn read<'a>(
    path: &Path,
    sources: impl IntoIterator<Item = Option<&'a str>>,
    header: bool,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<(usize, String)>, Error> {
    if cancelled() {
        return Err(Error::Cancelled);
    }
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() {
        return Err(Error::NotRegular);
    }
    if before.len() > MAX_FILE as u64 {
        return Err(Error::Size);
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)?;
    if identity(&file.metadata()?) != identity(&before) {
        return Err(Error::Changed);
    }
    let mut bytes = Vec::with_capacity(before.len() as usize);
    let mut buf = [0; 32 * 1024];
    loop {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        if bytes.len() + n > MAX_FILE {
            return Err(Error::Size);
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    if bytes.len() as u64 != before.len()
        || identity(&before) != identity(&file.metadata()?)
        || identity(&before) != identity(&fs::symlink_metadata(path)?)
    {
        return Err(Error::Changed);
    }
    let input = std::str::from_utf8(&bytes).map_err(|_| Error::Encoding)?;
    parse(input, sources, header, cancelled)
}

fn parse<'a>(
    input: &str,
    sources: impl IntoIterator<Item = Option<&'a str>>,
    header: bool,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<(usize, String)>, Error> {
    let nfc = ComposingNormalizerBorrowed::new_nfc();
    let mut lookup = HashMap::new();
    for (index, source) in sources.into_iter().enumerate() {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let name = source.ok_or(Error::Encoding)?;
        lookup
            .entry(nfc.normalize(name).into_owned())
            .and_modify(|found| *found = None)
            .or_insert(Some(index));
    }
    let mut edits = Vec::new();
    let mut seen = HashSet::new();
    let mut skip = header;
    for (index, line) in input
        .strip_prefix('\u{feff}')
        .unwrap_or(input)
        .lines()
        .enumerate()
    {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        if line.is_empty() {
            continue;
        }
        let number = index + 1;
        let (from, to) = pair(line).ok_or(Error::Format(number))?;
        if skip {
            skip = false;
            continue;
        }
        let old = nfc.normalize(&from);
        let source = lookup
            .get(old.as_ref())
            .ok_or(Error::Unknown(number))?
            .ok_or(Error::Ambiguous(number))?;
        if !seen.insert(source) {
            return Err(Error::Repeat(number));
        }
        edits.push((source, to));
    }
    if edits.is_empty() {
        return Err(Error::Empty);
    }
    Ok(edits)
}

fn pair(line: &str) -> Option<(String, String)> {
    if line.len() > MAX_FIELD * 4 + 5 || line.contains(['\r', '\0']) {
        return None;
    }
    let (old, rest) = field(line)?;
    let (new, rest) = field(rest.strip_prefix(',')?)?;
    (rest.is_empty()
        && !old.is_empty()
        && !new.is_empty()
        && old.len() <= MAX_FIELD
        && new.len() <= MAX_FIELD)
        .then_some((old, new))
}

fn field(mut input: &str) -> Option<(String, &str)> {
    if let Some(quoted) = input.strip_prefix('"') {
        input = quoted;
        let mut value = String::new();
        loop {
            let (part, rest) = input.split_once('"')?;
            value.push_str(part);
            let Some(more) = rest.strip_prefix('"') else {
                return Some((value, rest));
            };
            value.push('"');
            input = more;
        }
    }
    let (value, rest) = input.split_at(input.find(',').unwrap_or(input.len()));
    (!value.contains('"')).then(|| (value.to_owned(), rest))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, os::unix::fs::symlink};

    #[test]
    fn reversed_csv_preserves_quoted_unicode_spaces_and_literal_templates() {
        let edits = parse(
            "\u{feff}old,new\r\n\"řeč,č.1\",\" цитата \"\"á\"\", {n} \"\r\n\r\n猫,kočka\r\n",
            [Some("猫"), Some("other"), Some("řeč,č.1")],
            true,
            || false,
        )
        .unwrap();
        assert_eq!(
            edits,
            [(2, " цитата \"á\", {n} ".into()), (0, "kočka".into())]
        );
    }

    #[test]
    fn malformed_records_are_not_repaired_or_partially_returned() {
        for invalid in [
            "a",
            "a,",
            "a,b,c",
            "a,\"b",
            "a,x\"y",
            "a,\"b\"x",
            ",b",
            "a,\"\"",
            "a,\"b\nc\"",
            "a,b\0",
        ] {
            let csv = format!("b,one\n{invalid}");
            assert!(
                matches!(
                    parse(&csv, [Some("a"), Some("b")], false, || false),
                    Err(Error::Format(2))
                ),
                "{invalid:?}"
            );
        }
        let long = format!("a,{}", "x".repeat(MAX_FIELD + 1));
        assert!(matches!(
            parse(&long, [Some("a")], false, || false),
            Err(Error::Format(1))
        ));
    }

    #[test]
    fn canonical_unicode_matches_without_guessing_case_or_ambiguous_names() {
        let names = [Some("e\u{301}")];
        assert_eq!(
            parse("é,a", names, false, || false).unwrap(),
            [(0, "a".to_owned())]
        );
        assert!(matches!(
            parse("É,x", names, false, || false),
            Err(Error::Unknown(1))
        ));
        assert!(matches!(
            parse("é,x\ne\u{301},y", names, false, || false),
            Err(Error::Repeat(2))
        ));
        assert!(matches!(
            parse("é,x", [Some("é"), Some("e\u{301}")], false, || false),
            Err(Error::Ambiguous(1))
        ));
        assert!(matches!(
            parse("old,new", [Some("old")], true, || false),
            Err(Error::Empty)
        ));
        assert_eq!(
            parse("old,new", [Some("old")], false, || false).unwrap(),
            [(0, "new".to_owned())]
        );
    }

    #[test]
    fn rejects_special_files_symlinks_invalid_utf8_and_large_inputs() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("input.csv");
        let link = temp.path().join("link.csv");
        let names = [Some("src")];
        fs::write(&file, b"src,name\n").unwrap();
        symlink(&file, &link).unwrap();
        assert_eq!(
            read(&file, names, false, || false).unwrap(),
            [(0, "name".into())]
        );
        for path in [temp.path(), &link] {
            assert!(matches!(
                read(path, names, false, || false),
                Err(Error::NotRegular)
            ));
        }
        assert!(matches!(
            read(&file, names, false, || true),
            Err(Error::Cancelled)
        ));
        fs::write(&file, b"src,\xff").unwrap();
        assert!(matches!(
            read(&file, names, false, || false),
            Err(Error::Encoding)
        ));
        let mut output = fs::File::create(&file).unwrap();
        output.set_len(MAX_FILE as u64 + 1).unwrap();
        output.flush().unwrap();
        assert!(matches!(
            read(&file, names, false, || false),
            Err(Error::Size)
        ));
        assert!(matches!(
            read(&temp.path().join("missing.csv"), names, false, || false),
            Err(Error::Io(_))
        ));
    }
}
