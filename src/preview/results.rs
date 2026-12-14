//! A result row only has a path. Check its current type and version on a
//! worker before handing it to the same reader as a normal directory entry.
use super::{read_worker, Fingerprint, Preview};
use crate::{
    file_error::{AccessAction, AccessError, PreviewWorkerKind},
    i18n::{file_error, text},
    operations::{Cancellation, TransferError},
    vfs::{search::SftpSearchConnection, Location},
};
use eframe::egui;
use std::time::{Duration, UNIX_EPOCH};

type Version = Option<Fingerprint>;

pub(super) struct Check {
    worker: read_worker::Worker<Location, Version>,
    path: Location,
    state: State,
}

enum State {
    Reading(read_worker::Pending<Version>),
    Ready(Result<Version, TransferError>),
}

fn inspect(path: &Location, cancel: &Cancellation) -> Result<Version, TransferError> {
    cancel.check()?;
    if let Some(local) = path.local() {
        #[cfg(target_os = "macos")]
        crate::smb::check_location(path)?;
        let error = |e| AccessError::new(path, AccessAction::CheckSearchResult, e);
        let meta = local.symlink_metadata().map_err(error)?;
        if !meta.is_file() {
            return Ok(None);
        }
        // Windows canonical paths use a verbatim prefix even for ordinary files.
        #[cfg(unix)]
        if local.canonicalize().map_err(error)? != local {
            return Ok(None);
        }
        Ok(Some(Fingerprint {
            size: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(target_os = "macos")]
            local_file: crate::fs_ops::LocalFileIdentity::from_metadata(&meta),
        }))
    } else {
        let session = SftpSearchConnection::open(path)?;
        cancel.check()?;
        Ok(session
            .regular_at_canonical_path(path)?
            .map(|stat| Fingerprint {
                size: stat.size.unwrap_or_default(),
                modified: stat
                    .mtime
                    .and_then(|t| UNIX_EPOCH.checked_add(Duration::from_secs(t))),
                #[cfg(target_os = "macos")]
                local_file: None,
            }))
    }
}

impl Check {
    fn start(ctx: &egui::Context, path: &Location) -> Result<Self, TransferError> {
        let worker = read_worker::Worker::start(
            "paw-result-metadata",
            path.clone(),
            PreviewWorkerKind::File,
            ctx,
            inspect,
        )?;
        let state = State::Reading(worker.load(path.clone())?);
        Ok(Self {
            worker,
            path: path.clone(),
            state,
        })
    }

    fn poll(&mut self, path: &Location) -> &State {
        if self.path != *path {
            self.path = path.clone();
            self.state = match self.worker.load(path.clone()) {
                Ok(pending) => State::Reading(pending),
                Err(error) => State::Ready(Err(error)),
            };
        }
        if let State::Reading(pending) = &self.state
            && let Some(result) = pending.poll()
        {
            self.state = State::Ready(result);
        }
        &self.state
    }
}

impl Preview {
    pub(crate) fn show_result(&mut self, ui: &mut egui::Ui, path: &Location) {
        if self
            .target
            .as_ref()
            .is_some_and(|target| target.location != *path)
        {
            // End playback and discard the previous document even if the new check fails.
            self.update(ui.ctx(), None, None);
        }
        let label = path.display();
        ui.add(egui::Label::new(egui::RichText::new(&label).small()).truncate())
            .on_hover_text(label);
        if self.result_check.is_none() {
            match Check::start(ui.ctx(), path) {
                Ok(check) => self.result_check = Some(Box::new(check)),
                Err(error) => {
                    ui.colored_label(ui.visuals().error_fg_color, file_error(&error));
                    return;
                }
            }
        }
        let check = self.result_check.as_mut().expect("started metadata check");
        match check.poll(path) {
            State::Reading(_) => {
                ui.spinner();
            }
            State::Ready(Ok(Some(fingerprint))) => {
                let fingerprint = *fingerprint;
                self.show_quick_look(ui, path, fingerprint);
            }
            State::Ready(Ok(None)) => {
                ui.label(text!(
                    "Для быстрого просмотра выберите обычный файл без ссылок."
                ));
            }
            State::Ready(Err(error)) => {
                ui.colored_label(ui.visuals().error_fg_color, file_error(error));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn result_version_requires_a_current_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let file = root.join("note.txt");
        std::fs::write(&file, b"hello").unwrap();
        let inspect_file = |path| inspect(&Location::Local(path), &Cancellation::default());
        assert_eq!(inspect_file(file.clone()).unwrap().unwrap().size, 5);
        assert!(inspect_file(root.clone()).unwrap().is_none());
        #[cfg(unix)]
        {
            let link = root.join("link");
            std::os::unix::fs::symlink(&file, &link).unwrap();
            assert!(inspect_file(link).unwrap().is_none());
        }
        std::fs::remove_file(&file).unwrap();
        assert!(inspect_file(file).is_err());
    }
}
