use super::{Folder, Part, Set, Tree};
use crate::operations::{Progress, TransferError};
use crate::vfs::{guarded_directory::stale, photo_sets::valid_stem};
use chrono::{Local, NaiveDateTime, TimeZone};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

const MAX_HEADER: u64 = 8 * 1024 * 1024;

#[derive(Default)]
pub(super) struct Fields {
    date: Option<String>,
    camera: Option<String>,
}

impl Fields {
    fn first(&mut self, values: (Option<String>, Option<String>)) {
        if self.date.is_none() {
            self.date = values
                .0
                .and_then(|value| {
                    NaiveDateTime::parse_from_str(value.trim(), "%Y:%m:%d %H:%M:%S").ok()
                })
                .map(|date| date.date().to_string());
        }
        if self.camera.is_none() {
            self.camera = values.1.map(|name| name.trim().to_owned()).filter(|name| {
                valid_stem(name)
                    && name.len() <= 128
                    && !name.contains(['\\', '/'])
                    && !name
                        .chars()
                        .any(|ch| matches!(ch,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
            });
        }
    }
    pub(super) fn path(&self, event: &str, modified: i64) -> Result<PathBuf, TransferError> {
        let date = self
            .date
            .clone()
            .or_else(|| {
                Local
                    .timestamp_opt(modified, 0)
                    .single()
                    .map(|date| date.date_naive().to_string())
            })
            .ok_or_else(|| {
                TransferError::from(
                    crate::i18n::text!("Не удалось определить дату снимка.").to_owned(),
                )
            })?;
        Ok(Path::new(event)
            .join(date)
            .join(self.camera.as_deref().unwrap_or("Unknown camera")))
    }
}

pub(super) struct Details {
    pub(super) path: PathBuf,
    pub(super) file_date: bool,
    pub(super) unknown_camera: bool,
}

pub(super) fn describe(
    folder: &Folder,
    tree: &Tree,
    path: &Path,
    set: &Set,
    event: &str,
    progress: &mut Progress,
) -> Result<Details, TransferError> {
    let mut fields = Fields::default();
    let cancel = progress.cancellation().pausable_scan();
    for role in [Part::Jpeg, Part::Raw] {
        let Some(member) = set.members.iter().find(|m| m.part == role) else {
            continue;
        };
        let mut file = folder
            .scope
            .require_file(Path::new(&member.name), &cancel)?;
        let (_, size, stream) = file.stream();
        let mut bytes = vec![0u8; size.min(MAX_HEADER) as usize];
        for chunk in bytes.chunks_mut(64 * 1024) {
            progress.checkpoint()?;
            stream.read_exact(chunk)?;
        }
        file.verify(&cancel)?;
        let values = crate::preview::import_fields(&bytes);
        fields.first(values);
        if fields.date.is_some() && fields.camera.is_some() {
            break;
        }
    }
    let modified = tree
        .modified(&path.join(&set.members[0].name))
        .ok_or_else(|| stale(folder.path()))?;
    Ok(Details {
        path: fields.path(event, modified)?,
        file_date: fields.date.is_none(),
        unknown_camera: fields.camera.is_none(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn card_import_uses_exif_shooting_day_ignores_path_components_and_prefers_first_known_fields() {
        let mut fields = Fields::default();
        fields.first((
            Some("2024:02:29 23:59:59".into()),
            Some("../../owned".into()),
        ));
        assert_eq!(
            fields.path("Camp", 0).unwrap(),
            Path::new("Camp/2024-02-29/Unknown camera")
        );
        fields.first((
            Some("2024:03:01 00:01:01".into()),
            Some(" Alpha Camera ".into()),
        ));
        assert_eq!(
            fields.path("Camp", 0).unwrap(),
            Path::new("Camp/2024-02-29/Alpha Camera")
        );
        let mut bad = Fields::default();
        bad.first((Some("2023:02:29 03:04:05".into()), Some("..".into())));
        assert!(bad.date.is_none() && bad.camera.is_none());
    }
}
