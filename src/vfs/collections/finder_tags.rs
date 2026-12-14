//! Finder tag edits for one local inode. Collection tags are separate, plain
//! names. This module has no side effects on the catalog or Finder preferences.
use super::{normalize_tags, Member};
use crate::{
    file_error::{AccessAction, AccessError},
    i18n::text,
    name_match::normalize,
    operations::{Progress, TransferError},
    result_history::Outcome,
    vfs::{protection::Change, Location},
};
use objc2::{rc::autoreleasepool, runtime::AnyObject};
use objc2_foundation::{
    NSArray, NSData, NSPropertyListFormat, NSPropertyListReadOptions, NSPropertyListSerialization,
    NSString,
};
use std::{
    ffi::CStr,
    fs::{self, File, Metadata, OpenOptions},
    io,
    mem::MaybeUninit,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(test)]
mod tests;

const ATTRIBUTE: &CStr = c"com.apple.metadata:_kMDItemUserTags";
const MAX_BYTES: usize = 64 * 1024;
const MAX_TAGS: usize = 256;

fn malformed() -> TransferError {
    text!("Формат тегов Finder не поддерживается или список слишком велик. Данные не изменены.")
        .into()
}

fn changed() -> TransferError {
    text!("Файл или его теги изменились. Откройте редактор тегов заново.").into()
}

fn unsupported() -> TransferError {
    text!("Выберите локальный файл или папку без символических и жёстких ссылок.").into()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Tag {
    pub(crate) name: String,
    pub(crate) color: u8,
    // Preserve the difference between an unsuffixed tag and an explicit zero.
    suffix: bool,
}

impl Tag {
    fn parse(raw: &str) -> Result<Self, TransferError> {
        let (name, color, suffix) = match raw.rsplit_once('\n') {
            Some((name, s)) if matches!(s.as_bytes(), [b'0'..=b'7']) => {
                (name, s.as_bytes()[0] - b'0', true)
            }
            None => (raw, 0, false),
            _ => return Err(malformed()),
        };
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(malformed());
        }
        Ok(Self {
            name: name.to_owned(),
            color,
            suffix,
        })
    }

    fn raw(&self) -> String {
        if self.suffix {
            format!("{}\n{}", self.name, self.color)
        } else {
            self.name.clone()
        }
    }
}

fn decode(bytes: &[u8]) -> Result<Vec<Tag>, TransferError> {
    if bytes.is_empty() || bytes.len() > MAX_BYTES {
        return Err(malformed());
    }
    autoreleasepool(|_| {
        let data = NSData::with_bytes(bytes);
        // SAFETY: Foundation accepts a null, unused format out-parameter.
        let plist = unsafe {
            NSPropertyListSerialization::propertyListWithData_options_format_error(
                &data,
                NSPropertyListReadOptions::Immutable,
                std::ptr::null_mut(),
            )
        }
        .map_err(|_| malformed())?;
        let values = plist
            .downcast::<NSArray<AnyObject>>()
            .map_err(|_| malformed())?;
        if values.len() > MAX_TAGS {
            return Err(malformed());
        }
        let mut tags = Vec::with_capacity(values.len());
        let mut size = 0;
        for value in values.iter() {
            let string = value.downcast::<NSString>().map_err(|_| malformed())?;
            let raw = string.to_string();
            size += raw.len();
            if size > MAX_BYTES || !string.isEqualToString(&NSString::from_str(&raw)) {
                return Err(malformed());
            }
            tags.push(Tag::parse(&raw)?);
        }
        Ok(tags)
    })
}

fn encode(tags: &[Tag]) -> Result<Vec<u8>, TransferError> {
    if tags.len() > MAX_TAGS {
        return Err(malformed());
    }
    let bytes = autoreleasepool(|_| {
        let strings = tags
            .iter()
            .map(|t| NSString::from_str(&t.raw()))
            .collect::<Vec<_>>();
        let array = NSArray::from_retained_slice(&strings);
        // SAFETY: This immutable array contains only strings, a valid plist.
        unsafe {
            NSPropertyListSerialization::dataWithPropertyList_format_options_error(
                &array,
                NSPropertyListFormat::BinaryFormat_v1_0,
                0,
            )
        }
        .map(|data| data.to_vec())
        .map_err(|_| malformed())
    })?;
    if decode(&bytes)? != tags {
        return Err(malformed());
    }
    Ok(bytes)
}

pub(crate) fn contains(tags: &[Tag], name: &str) -> bool {
    let key = normalize(name);
    tags.iter().any(|tag| normalize(&tag.name) == key)
}

pub(crate) fn edit(
    tags: &mut Vec<Tag>,
    index: Option<usize>,
    name: &str,
    color: u8,
) -> Result<(), TransferError> {
    if color > 7
        || name.trim().is_empty()
        || name.chars().count() > 255
        || name.chars().any(char::is_control)
    {
        return Err(text!("Введите название тега без управляющих символов, до 255 знаков.").into());
    }
    let key = normalize(name);
    if tags
        .iter()
        .enumerate()
        .any(|(i, tag)| Some(i) != index && normalize(&tag.name) == key)
    {
        return Err(text!("Тег Finder с таким именем уже есть. Его цвет сохранён.").into());
    }
    if let Some(index) = index {
        let tag = tags.get_mut(index).ok_or_else(changed)?;
        tag.name = name.to_owned();
        tag.suffix |= color != 0;
        tag.color = color;
    } else {
        if tags.len() >= MAX_TAGS {
            return Err(malformed());
        }
        tags.push(Tag {
            name: name.to_owned(),
            color,
            suffix: color != 0,
        });
    }
    Ok(())
}

pub(crate) fn merge_names(
    existing: &[String],
    selected: &[String],
) -> Result<Vec<String>, TransferError> {
    // Never normalize away, split or silently replace pre-existing collection names.
    let mut names = existing.to_vec();
    for name in selected {
        if name.is_empty() || name.trim() != name || name.contains(',') {
            return Err(text!(
                "Для коллекции нужны имена до 48 знаков без запятых и пробелов по краям."
            )
            .into());
        }
        if !names.iter().any(|old| normalize(old) == normalize(name)) {
            names.push(name.clone());
        }
    }
    if normalize_tags(names.iter().map(String::as_str))? != names {
        return Err(changed());
    }
    Ok(names)
}

pub(crate) fn same_member(expected: &Member, current: &Member) -> bool {
    expected.reference.same_item(&current.reference)
        && expected.last_path() == current.last_path()
        && expected.tags == current.tags
}

#[derive(Debug, Eq, PartialEq)]
struct Stamp {
    dev: u64,
    ino: u64,
    changed: (i64, i64),
    modified: (i64, i64),
    size: u64,
    mode: u32,
    links: u64,
}

impl Stamp {
    fn read(meta: &Metadata) -> Self {
        Self {
            dev: meta.dev(),
            ino: meta.ino(),
            changed: (meta.ctime(), meta.ctime_nsec()),
            modified: (meta.mtime(), meta.mtime_nsec()),
            size: meta.size(),
            mode: meta.mode(),
            links: meta.nlink(),
        }
    }
    fn same_object(&self, other: &Self) -> bool {
        self.dev == other.dev && self.ino == other.ino
    }
}

fn access(path: &Path, action: AccessAction, cause: io::Error) -> TransferError {
    AccessError::new(&Location::Local(path.to_owned()), action, cause).into()
}

fn open(path: &Path) -> Result<File, TransferError> {
    if !path.is_absolute() {
        return Err(unsupported());
    }
    let meta =
        fs::symlink_metadata(path).map_err(|e| access(path, AccessAction::ReadMetadata, e))?;
    if !(meta.is_dir() || (meta.is_file() && meta.nlink() == 1)) {
        return Err(unsupported());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW_ANY)
        .open(path)
        .map_err(|e| access(path, AccessAction::OpenFile, e))?;
    let mut mount = MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: The file stays open and mount is valid output storage.
    if unsafe { libc::fstatfs(file.as_raw_fd(), mount.as_mut_ptr()) } != 0 {
        return Err(access(
            path,
            AccessAction::ReadMetadata,
            io::Error::last_os_error(),
        ));
    }
    // SAFETY: fstatfs initialized mount on success.
    if unsafe { mount.assume_init() }.f_flags & libc::MNT_LOCAL as u32 == 0 {
        return Err(unsupported());
    }
    if Stamp::read(&meta) != Stamp::read(&file.metadata()?) {
        return Err(changed());
    }
    Ok(file)
}

fn read_attr(file: &File, path: &Path) -> Result<Option<Vec<u8>>, TransferError> {
    let mut bytes = vec![0u8; MAX_BYTES];
    // SAFETY: File, NUL-terminated key and writable buffer live through the call.
    let count = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            ATTRIBUTE.as_ptr(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
            0,
            0,
        )
    };
    if count < 0 {
        let cause = io::Error::last_os_error();
        return match cause.raw_os_error() {
            Some(libc::ENOATTR) => Ok(None),
            Some(libc::ERANGE) => Err(malformed()),
            _ => Err(access(path, AccessAction::ReadMetadata, cause)),
        };
    }
    if count as usize > bytes.len() {
        return Err(malformed());
    }
    bytes.truncate(count as usize);
    Ok(Some(bytes))
}

/// Retain the original descriptor across preview and confirmation. A pathname
/// replacement cannot recycle this open inode or redirect an xattr write.
pub(crate) struct Snapshot {
    pub(crate) path: PathBuf,
    pub(crate) tags: Vec<Tag>,
    file: File,
    stamp: Stamp,
    raw: Option<Vec<u8>>,
}

impl Snapshot {
    pub(crate) fn read(
        path: PathBuf,
        member: Option<&Member>,
        progress: &mut Progress,
    ) -> Result<Self, TransferError> {
        progress.check_cancelled()?;
        let file = open(&path)?;
        let stamp = Stamp::read(&file.metadata()?);
        if let Some(member) = member {
            let captured = super::reference::Reference::capture(&path)?;
            if member.last_path().as_ref() != Some(&path) || !captured.same_item(&member.reference)
            {
                return Err(changed());
            }
        }
        let raw = read_attr(&file, &path)?;
        let tags = raw.as_deref().map(decode).transpose()?.unwrap_or_default();
        let snapshot = Self {
            path,
            tags,
            file,
            stamp,
            raw,
        };
        snapshot.verify(progress)?;
        Ok(snapshot)
    }

    pub(crate) fn verify(&self, progress: &mut Progress) -> Result<(), TransferError> {
        progress.check_cancelled()?;
        let current = open(&self.path)?;
        if Stamp::read(&current.metadata()?) != self.stamp
            || read_attr(&self.file, &self.path)? != self.raw
        {
            return Err(changed());
        }
        progress.check_cancelled()?;
        Ok(())
    }
}

pub(crate) struct Plan {
    pub(crate) snapshot: Arc<Snapshot>,
    pub(crate) tags: Vec<Tag>,
}

impl Plan {
    pub(crate) fn apply(self, progress: &mut Progress) -> Result<(), TransferError> {
        let path = Location::Local(self.snapshot.path.clone());
        progress.results.plan_selected_items([path.clone()]);
        progress.results.begin(&path);
        let result = self.write(&path, progress);
        let outcome = match &result {
            Ok(()) => Outcome::Completed,
            Err(TransferError::Cancelled) => {
                progress.results.cancelled = true;
                Outcome::Cancelled
            }
            Err(_) => Outcome::Failed,
        };
        progress
            .results
            .record_with_error(&path, outcome, result.as_ref().err());
        result
    }

    fn write(&self, path: &Location, progress: &mut Progress) -> Result<(), TransferError> {
        let original = &self.snapshot;
        original.verify(progress)?;
        if self.tags == original.tags {
            return Ok(());
        }
        let output = (!self.tags.is_empty())
            .then(|| encode(&self.tags))
            .transpose()?;
        progress.authorize([Change::FinderTags(path.clone())])?;
        // Serialize cooperating writers. Finder need not honor flock, so compare
        // the *exact bytes* again under the lock, immediately before the syscall.
        let guard = open(&original.path)?;
        guard
            .try_lock()
            .map_err(|_| text!("Объект занят. Повторите изменение тегов позже."))?;
        original.verify(progress)?;
        let descriptor = original.file.as_raw_fd();
        let status = if let Some(bytes) = &output {
            let flags = if original.raw.is_some() {
                libc::XATTR_REPLACE
            } else {
                libc::XATTR_CREATE
            };
            // SAFETY: The selected descriptor, key and encoded plist stay live.
            unsafe {
                libc::fsetxattr(
                    descriptor,
                    ATTRIBUTE.as_ptr(),
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    0,
                    flags,
                )
            }
        } else {
            // SAFETY: Only our key on the retained descriptor is removed.
            unsafe { libc::fremovexattr(descriptor, ATTRIBUTE.as_ptr(), 0) }
        };
        if status != 0 {
            return Err(access(
                &original.path,
                AccessAction::WriteMetadata,
                io::Error::last_os_error(),
            ));
        }
        // Never roll back over someone else's concurrent update. A late stop
        // cannot undo a successful syscall, so report its actual result.
        let confirmed = || -> Result<bool, TransferError> {
            let current = open(&original.path)?;
            Ok(original
                .stamp
                .same_object(&Stamp::read(&current.metadata()?))
                && read_attr(&original.file, &original.path)? == output)
        };
        if !matches!(confirmed(), Ok(true)) {
            return Err(text!(
                "Запись тегов выполнена, но результат не подтверждён. Проверьте объект в Finder."
            )
            .into());
        }
        progress
            .activity
            .record(crate::app::activity::Kind::FinderTagsChanged, path);
        Ok(())
    }
}
