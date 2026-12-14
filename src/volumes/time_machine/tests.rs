use super::*;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
};

const FIRST: &str = "2024-02-29-120000";
const LAST: &str = "2024-03-31-201500";

struct Fixture {
    _tmp: tempfile::TempDir,
    machine: PathBuf,
    out: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        let machine = base.join("Disk/Backups.backupdb/Test Mac");
        let out = base.join("output");
        fs::create_dir(&out).unwrap();
        let value = Self {
            _tmp: tmp,
            machine,
            out,
        };
        for (stamp, content) in [(FIRST, "past"), (LAST, "present")] {
            let path = value.path(stamp);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        value
    }
    fn path(&self, date: &str) -> PathBuf {
        self.machine.join(date).join("Data/Notes/článek.txt")
    }
    fn plan(&self) -> Plan {
        let mut h = history(&self.path(LAST), &Progress::default()).unwrap();
        prepare(h.versions.remove(1), self.out.clone(), &Progress::default()).unwrap()
    }
    fn assert_clean(&self) {
        assert!(!fs::read_dir(&self.out).unwrap().any(|e| e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".paw-tm-")));
    }
}

#[test]
fn accepts_documented_hfs_and_repeated_apfs_layouts_only() {
    let apfs=Path::new("/Volumes/.timemachine/BackupID/2024-02-29-120000.backup/2024-02-29-120000.backup/Data/Docs/file");
    let parsed = Layout::parse(apfs).unwrap();
    assert_eq!(parsed.scheme, Scheme::Apfs);
    assert_eq!(parsed.location(parsed.stamp).join(parsed.item), apfs);
    assert!(backup_path(Path::new(
        "/Volumes/Archive/Backups.backupdb/Test Mac/2024-02-29-120000/Mac HD/file"
    )));
    for path in [
        "/Users/test/file",
        "relative/file",
        "/fake/Backups.backupdb/Test Mac/Latest/Data/file",
        "/fake/Backups.backupdb/Test Mac/2024-02-30-120000/Data/file",
        "/fake/Backups.backupdb/Test Mac/2024-02-29-120000/Data",
        "/fake/Backups.backupdb/Test Mac/2024-02-29-120000/Data/../file",
        "/fake/Backups.backupdb/Test Mac/2024-02-29-120000/Data//file",
        "/Volumes/.timemachine/ID/2024-02-29-120000.backup/2024-03-01-120000.backup/Data/file",
        "/Volumes/.timemachine/ID/2024-02-29-120000.local/2024-02-29-120000.local/Data/file",
    ] {
        assert!(!backup_path(Path::new(path)), "{path}");
    }
}

#[test]
fn apfs_catalog_filters_only_already_mounted_readonly_local_snapshots_for_one_store() {
    let path=Path::new("/Volumes/.timemachine/Selected/2024-02-29-120000.backup/2024-02-29-120000.backup/Data/file");
    let layout = Layout::parse(path).unwrap();
    let mount = |disk: &str, flags: u32, fs: &str| {
        // SAFETY: statfs contains only integer values and fixed arrays.
        let mut record: libc::statfs = unsafe { std::mem::zeroed() };
        record.f_flags = flags;
        let name = format!("/Volumes/.timemachine/{disk}/2024-02-29-120000.backup");
        for (p, b) in record.f_mntonname.iter_mut().zip(name.bytes()) {
            *p = b as libc::c_char;
        }
        for (p, b) in record.f_fstypename.iter_mut().zip(fs.bytes()) {
            *p = b as libc::c_char;
        }
        record
    };
    let flags = (libc::MNT_LOCAL | libc::MNT_RDONLY) as u32;
    let mounts = vec![
        mount("Selected", flags, "apfs"),
        mount("Other", flags, "apfs"),
        mount("Selected", flags, "smbfs"),
        mount("Selected", libc::MNT_LOCAL as u32, "apfs"),
        mount("Selected", libc::MNT_RDONLY as u32, "apfs"),
    ];
    assert_eq!(
        dates_from_mounts(&layout, mounts).unwrap(),
        vec![layout.stamp]
    );
    // Test builds never enumerate actual mounts, regardless of the path.
    assert!(matches!(
        history(path, &Progress::default()),
        Err(Error::Offline)
    ));
}

#[test]
fn restores_chosen_version_with_historical_time_and_private_mode() {
    let f = Fixture::new();
    fs::create_dir_all(f.machine.join("inProgress")).unwrap();
    symlink(f.machine.join(LAST), f.machine.join("Latest")).unwrap();
    let history = history(&f.path(LAST), &Progress::default()).unwrap();
    assert_eq!(history.versions.len(), 2);
    assert_eq!(history.versions[0].path, f.path(LAST));
    assert_eq!(history.versions[1].size(), 4);
    let plan = f.plan();
    let to = restore(&plan, &Progress::default()).unwrap();
    assert_eq!(fs::read(&to).unwrap(), b"past");
    assert_eq!(fs::read(f.path(LAST)).unwrap(), b"present");
    assert_eq!(fs::read(f.path(FIRST)).unwrap(), b"past");
    let restored = fs::metadata(&to).unwrap();
    assert_eq!(restored.permissions().mode() & 0o777, 0o600);
    assert_eq!(
        restored.modified().unwrap(),
        fs::metadata(f.path(FIRST)).unwrap().modified().unwrap()
    );
    assert_eq!(restore(&plan, &Progress::default()), Err(Error::Exists));
    f.assert_clean();
}

#[test]
fn refuses_missing_backup_symlinks_special_files_and_output_inside_backup() {
    let f = Fixture::new();
    let h = history(&f.path(LAST), &Progress::default()).unwrap();
    assert!(matches!(
        prepare(
            h.versions[0].clone(),
            f.machine.clone(),
            &Progress::default()
        ),
        Err(Error::Destination)
    ));
    fs::rename(f.machine.join(FIRST), f.machine.join("moved")).unwrap();
    symlink(f.machine.join("moved"), f.machine.join(FIRST)).unwrap();
    let h = history(&f.path(LAST), &Progress::default()).unwrap();
    assert_eq!((h.versions.len(), h.skipped), (1, 1));
    let redirect = f.path(LAST).with_file_name("redirect");
    symlink(f.path(LAST), &redirect).unwrap();
    assert!(matches!(
        history(&redirect, &Progress::default()),
        Err(Error::WrongKind)
    ));
    let fifo = f.path(LAST).with_file_name("pipe");
    let name = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    // SAFETY: the NUL-terminated name refers to a private fixture.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    assert!(matches!(
        history(&fifo, &Progress::default()),
        Err(Error::WrongKind)
    ));
    fs::rename(&f.machine, f.machine.with_file_name("offline")).unwrap();
    assert!(matches!(
        history(&f.path(LAST), &Progress::default()),
        Err(Error::Offline)
    ));
    assert_eq!(
        Error::from(io::Error::from_raw_os_error(libc::EPERM)),
        Error::Access
    );
}

#[test]
fn refuses_replaced_source_after_preview_and_while_copying() {
    for late in [false, true] {
        let f = Fixture::new();
        let plan = f.plan();
        let swap = || {
            let original = f.path(FIRST);
            fs::rename(&original, original.with_file_name("preserved")).unwrap();
            fs::write(&original, b"fake").unwrap();
        };
        let observed = if late {
            restore::exercise(&plan, &Progress::default(), swap)
        } else {
            swap();
            restore(&plan, &Progress::default())
        };
        assert_eq!(observed, Err(Error::Changed));
        assert!(!plan.target().exists());
        assert_eq!(
            fs::read(f.path(FIRST).with_file_name("preserved")).unwrap(),
            b"past"
        );
        f.assert_clean();
    }
}

#[test]
fn replaced_directory_and_late_conflicts_never_replace_existing_content() {
    let f = Fixture::new();
    let plan = f.plan();
    let saved = f.out.with_file_name("original");
    assert_eq!(
        restore::exercise(&plan, &Progress::default(), || {
            fs::rename(&f.out, &saved).unwrap();
            fs::create_dir(&f.out).unwrap();
        }),
        Err(Error::Changed)
    );
    assert_eq!(fs::read_dir(&saved).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&f.out).unwrap().count(), 0);
    let plan = f.plan();
    assert_eq!(
        restore::exercise(&plan, &Progress::default(), || {
            fs::write(plan.target(), b"new user file").unwrap();
        }),
        Err(Error::Exists)
    );
    assert_eq!(fs::read(plan.target()).unwrap(), b"new user file");
    f.assert_clean();
}

#[test]
fn refuses_dangling_output_links_and_preserves_a_replaced_temporary_entry() {
    let f = Fixture::new();
    let plan = f.plan();
    symlink(f.out.join("unrelated"), plan.target()).unwrap();
    assert_eq!(restore(&plan, &Progress::default()), Err(Error::Exists));
    assert!(plan.target().is_symlink());
    fs::remove_file(plan.target()).unwrap();
    let saved = f.out.with_file_name("moved-stage");
    assert_eq!(
        restore::exercise(&plan, &Progress::default(), || {
            let stage = fs::read_dir(&f.out)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .path();
            fs::rename(&stage, &saved).unwrap();
            fs::write(&stage, b"third party").unwrap();
        }),
        Err(Error::Cleanup)
    );
    let replaced = fs::read_dir(&f.out)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read(replaced).unwrap(), b"third party");
    assert_eq!(fs::read(saved).unwrap(), b"past");
    assert!(!plan.target().exists());
}

#[test]
fn cancellation_before_search_or_during_publication_leaves_only_the_originals() {
    let f = Fixture::new();
    let plan = f.plan();
    let stopped = Progress::default();
    stopped.cancel();
    assert!(matches!(
        history(&f.path(LAST), &stopped),
        Err(Error::Stopped)
    ));
    assert_eq!(restore(&plan, &stopped), Err(Error::Stopped));
    let p = Progress::default();
    assert_eq!(
        restore::exercise(&plan, &p, || p.cancel()),
        Err(Error::Stopped)
    );
    assert!(!plan.target().exists());
    assert_eq!(fs::read(f.path(FIRST)).unwrap(), b"past");
    f.assert_clean();
}

#[test]
fn restores_resource_fork_and_quarantine_with_the_verified_data_fork() {
    let f = Fixture::new();
    let file = File::options()
        .read(true)
        .write(true)
        .open(f.path(FIRST))
        .unwrap();
    let attrs = [
        (c"com.apple.ResourceFork", b"fixture resource".as_slice()),
        (
            c"com.apple.quarantine",
            b"0081;65000000;PawCommanderQA;".as_slice(),
        ),
    ];
    for (name, data) in attrs {
        // SAFETY: the live descriptor points to a new disposable file and the
        // NUL-terminated key and value slices remain valid through the call.
        let result = unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                name.as_ptr(),
                data.as_ptr().cast(),
                data.len(),
                0,
                0,
            )
        };
        assert_eq!(result, 0, "{}", io::Error::last_os_error());
    }
    drop(file);
    let p = Progress::default();
    let plan = f.plan();
    let output = File::open(restore(&plan, &p).unwrap()).unwrap();
    assert!(p.verifying());
    assert_eq!(p.count(), 4);
    for (name, data) in attrs {
        let mut value = [0u8; 64];
        // SAFETY: the output buffer is writable, the key is terminated and
        // output remains live.
        let len = unsafe {
            libc::fgetxattr(
                output.as_raw_fd(),
                name.as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
                0,
                0,
            )
        };
        assert_eq!(len, data.len() as isize);
        assert_eq!(&value[..len as usize], data);
    }
}
