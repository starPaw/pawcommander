use super::{blob_size, check, Error, Record, Scope, MAX_COPY, MAX_DIFF};
use git2::{DiffOptions, Patch, Repository};
use std::io;
use std::path::Path;

const MAX_LINES: usize = 1_500;
const MAX_RENDER: usize = 128 * 1024;
const MAX_COLUMNS: usize = 1_200;

pub(crate) enum Body {
    Text { lines: Vec<String>, partial: bool },
    Same,
    Binary,
    Large,
}

pub(crate) struct Preview {
    pub(crate) body: Body,
    pub(crate) old_size: usize,
    pub(crate) size: usize,
    pub(crate) name: Option<String>,
}

fn available(
    folder: &Path,
    file: &str,
    row: &Record,
    stop: &dyn Fn() -> bool,
) -> Result<Option<String>, Error> {
    // Use the current file name, never a path that came from an old tree.
    let path = Path::new(file);
    let stem: String = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file")
        .chars()
        .filter(|ch| ch.is_alphanumeric() || matches!(*ch, '-' | '_' | ' '))
        .take(40)
        .collect();
    let stem = if stem.trim().is_empty() {
        "file"
    } else {
        stem.trim()
    };
    let extension = path
        .extension()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty() && s.len() <= 16 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
        .map(|s| format!(".{s}"))
        .unwrap_or_default();
    let id = row.id.to_string();
    for index in 1..=256 {
        check(stop)?;
        let suffix = if index == 1 {
            String::new()
        } else {
            format!("-{index}")
        };
        let candidate = format!("{stem}-{}{suffix}{extension}", &id[..10]);
        match folder.join(&candidate).symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Some(candidate)),
            Ok(_) => continue,
            Err(_) => return Ok(None),
        }
    }
    Ok(None)
}

pub(crate) fn preview(
    scope: &Scope,
    row: &Record,
    stop: &dyn Fn() -> bool,
) -> Result<Preview, Error> {
    check(stop)?;
    let repo = scope.repository()?;
    let mut view = compare_blobs(
        &repo,
        [
            row.previous.as_ref().map(|old| old.blob),
            Some(row.current.blob),
        ],
        stop,
    )?;
    if view.size <= MAX_COPY {
        view.name = available(&scope.folder, &scope.filename, row, stop)?;
    }
    Ok(view)
}

/// Compare stored bytes without creating an extraction target or consulting
/// the working tree. A missing side contributes an empty buffer.
pub(crate) fn compare_blobs(
    repo: &Repository,
    [old, new]: [Option<git2::Oid>; 2],
    stop: &dyn Fn() -> bool,
) -> Result<Preview, Error> {
    check(stop)?;
    let old_size = old.map(|id| blob_size(repo, id)).transpose()?.unwrap_or(0);
    let size = new.map(|id| blob_size(repo, id)).transpose()?.unwrap_or(0);
    let body = if new == old {
        Body::Same
    } else if size.max(old_size) > MAX_DIFF {
        Body::Large
    } else {
        changes(repo, old, new, stop)?
    };
    Ok(Preview {
        size,
        old_size,
        body,
        name: None,
    })
}

fn changes(
    repo: &Repository,
    old: Option<git2::Oid>,
    new: Option<git2::Oid>,
    stop: &dyn Fn() -> bool,
) -> Result<Body, Error> {
    let new = new.map(|id| repo.find_blob(id)).transpose()?;
    let old = old.map(|id| repo.find_blob(id)).transpose()?;
    let before = old.as_ref().map(|b| b.content()).unwrap_or_default();
    let after = new.as_ref().map(|b| b.content()).unwrap_or_default();
    check(stop)?;
    for side in [before, after] {
        if side.contains(&0) || std::str::from_utf8(side).is_err() {
            return Ok(Body::Binary);
        }
        if side.len() > MAX_DIFF || side.iter().filter(|&&b| b == b'\n').count() > 20_000 {
            return Ok(Body::Large);
        }
    }
    let mut options = DiffOptions::new();
    options.context_lines(3).force_text(true);
    let patch = Patch::from_buffers(before, None, after, None, Some(&mut options))?;
    let mut lines = Vec::new();
    let mut bytes = 0;
    let mut partial = false;
    'hunks: for i in 0..patch.num_hunks() {
        check(stop)?;
        let (hunk, count) = patch.hunk(i)?;
        if lines.len() >= MAX_LINES {
            partial = true;
            break;
        }
        let header = format!(
            "@@ -{},{} +{},{} @@",
            hunk.old_start(),
            hunk.old_lines(),
            hunk.new_start(),
            hunk.new_lines()
        );
        bytes += header.len();
        lines.push(header);
        for j in 0..count {
            let line = patch.line_in_hunk(i, j)?;
            let raw = String::from_utf8_lossy(line.content());
            let mut shown = String::from(line.origin());
            for ch in raw.trim_end_matches(['\r', '\n']).chars() {
                if shown.len() >= MAX_COLUMNS {
                    partial = true;
                    shown.push('…');
                    break;
                }
                if ch == '\t' {
                    shown.push_str("    ");
                } else if ch.is_control()
                    || matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                {
                    shown.push('�');
                } else {
                    shown.push(ch);
                }
            }
            bytes += shown.len();
            if lines.len() >= MAX_LINES || bytes > MAX_RENDER {
                partial = true;
                break 'hunks;
            }
            lines.push(shown);
        }
    }
    Ok(Body::Text { lines, partial })
}
