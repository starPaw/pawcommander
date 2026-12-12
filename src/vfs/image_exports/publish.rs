use super::{
    absent, reader, source_bytes, stale, worker, File, Item, Location, Plan, Progress, Stamp,
    TransferError,
};
use crate::{
    i18n::text,
    result_history::Outcome,
    vfs::{protection::Change, with_open_file_staging, FILE_STAGING_PAYLOAD},
};
use rustix::fs::{openat, renameat_with, Mode, OFlags, RenameFlags};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Seek, Write};
use std::os::unix::fs::MetadataExt;

impl Plan {
    pub(crate) fn execute(self, progress: &mut Progress) -> Result<String, TransferError> {
        progress
            .results
            .plan_selected_items_with_targets(self.items.iter().map(|item| {
                (
                    Location::Local(item.source.clone()),
                    Some(Location::Local(item.target.clone()).display()),
                )
            }));
        let cancel = progress.cancellation();
        self.preflight(&cancel)?;
        progress.authorize(
            self.items
                .iter()
                .map(|item| Change::ImageCopy(Location::Local(item.target.clone()))),
        )?;
        let (source, folder) = self.preflight(&cancel)?;
        for item in &self.items {
            progress.checkpoint()?;
            let origin = Location::Local(item.source.clone());
            let target = Location::Local(item.target.clone());
            progress.item(&item.source);
            progress.results.begin(&origin);
            let mut verified = false;
            let result = self.publish(item, &source, &folder, progress, &mut verified);
            if verified {
                progress
                    .activity
                    .record(crate::app::activity::Kind::Created, &target);
            }
            let outcome = match &result {
                Ok(()) => Outcome::Completed,
                Err(_) if verified => Outcome::CompletedWithWarning,
                Err(TransferError::Cancelled) => Outcome::Cancelled,
                Err(TransferError::PublicationUnconfirmed(_)) => Outcome::PublicationUnconfirmed,
                Err(TransferError::Failed(_)) => Outcome::Failed,
            };
            progress.results.record(
                &origin,
                Some(target.display()),
                outcome,
                result.as_ref().err().map(crate::i18n::file_error),
            );
            result?;
        }
        Ok(format!(
            "{} · {}",
            if self.options.format == super::Format::CleanPng {
                text!("Проверено копий без метаданных")
            } else {
                text!("Создано копий изображений")
            },
            crate::i18n::display::integer(self.items.len())
        ))
    }

    fn publish(
        &self,
        item: &Item,
        source: &File,
        folder: &File,
        progress: &mut Progress,
        verified: &mut bool,
    ) -> Result<(), TransferError> {
        let target = Location::Local(item.target.clone());
        let cancel = progress.cancellation();
        self.root.verify()?;
        self.destination.verify()?;
        absent(folder, &item.output, &item.target)?;
        let data = source_bytes(source, &item.name, item.before, &cancel)?;
        if <[u8; 32]>::from(Sha256::digest(&data)) != item.source_digest {
            return Err(stale());
        }
        let (info, encoded) = worker::encode(&data, self.options, &cancel)?;
        drop(data);
        if info != item.info || <[u8; 32]>::from(Sha256::digest(&encoded)) != item.output_digest {
            return Err(stale());
        }
        let parent = rustix::io::dup(folder).map_err(io::Error::from)?;
        self.destination.verify()?;
        progress.item(&item.target);
        with_open_file_staging(target.path(), Some(&cancel), &parent, |stage, dir, _| {
            crate::vfs::transfer::check_copy_space(info.bytes as u64, &target, stage)?;
            let payload = FILE_STAGING_PAYLOAD;
            let mut file = File::from(
                openat(
                    dir,
                    payload,
                    OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::RDWR
                        | OFlags::CLOEXEC,
                    Mode::from_raw_mode(0o600),
                )
                .map_err(io::Error::from)?,
            );
            for chunk in encoded.chunks(64 * 1024) {
                cancel.check()?;
                file.write_all(chunk)?;
            }
            file.sync_all()?;
            let ready = Stamp::file(&file)?;
            if self.options.format == super::Format::CleanPng {
                super::privacy::check_file(&mut file, &encoded, info.size, &cancel)?;
            } else {
                file.rewind()?;
                let mut buffer = [0; 64 * 1024];
                for chunk in encoded.chunks(64 * 1024) {
                    cancel.check()?;
                    let read = &mut buffer[..chunk.len()];
                    file.read_exact(read)?;
                    if read != chunk {
                        return Err(stale());
                    }
                }
            }
            if Stamp::file(&file)? != ready {
                return Err(stale());
            }
            self.root.verify()?;
            self.destination.verify()?;
            absent(folder, &item.output, &item.target)?;
            if ready.size != info.bytes as u64
                || ready != stage_stamp(dir, payload)?
                || reader(source, &item.name)?.1 != item.before
            {
                return Err(stale());
            }
            cancel.check()?;
            renameat_with(
                dir,
                payload,
                folder,
                item.output.as_str(),
                RenameFlags::NOREPLACE,
            )
            .map_err(io::Error::from)?;
            if self.destination.verify().is_err()
                || !stage_stamp(folder, &item.output)
                    .is_ok_and(|s| s.id == ready.id && s.size == ready.size)
            {
                return Err(TransferError::from(text!(
                    "Не удалось подтвердить создание копии. Проверьте папку назначения."
                ))
                .with_unconfirmed_publication());
            }
            *verified = true;
            Ok(())
        })
    }
}

fn stage_stamp(folder: &File, name: &str) -> Result<Stamp, TransferError> {
    let file = File::from(
        openat(
            folder,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(io::Error::from)?,
    );
    let stamp = Stamp::file(&file)?;
    if file.metadata()?.nlink() != 1 {
        return Err(stale());
    }
    Ok(stamp)
}
