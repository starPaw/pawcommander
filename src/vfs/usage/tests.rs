use super::*;
use crate::vfs::MAX_TREE_DEPTH;
use std::{
    fs,
    io::Write,
    os::{
        macos::fs::MetadataExt,
        unix::fs::{symlink, PermissionsExt},
    },
    path::Path,
};

#[test]
fn uses_reported_blocks_and_never_follows_symbolic_links() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let folder = root.join("media");
    fs::create_dir_all(&folder).unwrap();
    let dense = folder.join("dense");
    fs::write(&dense, vec![0xa7; 64 * 1024]).unwrap();
    let sparse = root.join("sparse");
    let mut file = fs::File::create(&sparse).unwrap();
    file.write_all(&[0xc5; 4096]).unwrap();
    file.set_len(8 * 1024 * 1024).unwrap();
    drop(file);
    fs::hard_link(&dense, root.join("zz-alias")).unwrap();
    symlink("..", folder.join("loop")).unwrap();
    fs::write(temp.path().join("outside"), b"outside the scope").unwrap();
    symlink(temp.path(), root.join("external")).unwrap();
    let location = Location::Local(root.clone());

    let data = analyze(&location, &mut Progress::default()).unwrap();
    let blocks = |path: &Path| path.metadata().unwrap().st_blocks() * 512;
    let node = |path: &str| &data.nodes[find(&data, path)];
    assert!(matches!(data.finish, Finish::Complete));
    assert!(!data.is_partial());
    assert_eq!(data.issues, 0);
    assert_eq!(
        (data.symlinks, data.hard_links, data.nodes.len()),
        (2, 1, 7)
    );
    assert_eq!(node("media/loop").kind, Kind::Symlink);
    assert_eq!(node("external").allocated, 0);
    assert!(node("zz-alias").hard_link);
    assert_eq!(node("zz-alias").allocated, 0);
    assert_eq!(node("media").allocated, blocks(&folder) + blocks(&dense));
    assert_eq!(node("sparse").logical, 8 * 1024 * 1024);
    assert_eq!(node("sparse").allocated, blocks(&sparse));
    assert_eq!(
        data.nodes[0].allocated,
        blocks(&root) + blocks(&folder) + blocks(&dense) + blocks(&sparse)
    );
    assert_eq!(data.files.len(), 2);
    let first = &data.nodes[data.files[0]];
    let second = &data.nodes[data.files[1]];
    assert!(first.allocated >= second.allocated);
    assert_eq!(
        fs::read(temp.path().join("outside")).unwrap(),
        b"outside the scope"
    );
}

#[test]
fn cancellation_preserves_the_files_already_counted() {
    let temp = tempfile::tempdir().unwrap();
    for index in 0..40 {
        fs::write(temp.path().join(index.to_string()), [0x23; 4096]).unwrap();
    }
    let mut checks = 0;
    let cancel = Cancellation::at_checkpoint(move || {
        checks += 1;
        checks == 12
    });
    let location = Location::Local(temp.path().into());
    let data = analyze(&location, &mut Progress::with_cancellation(cancel)).unwrap();
    assert!(matches!(data.finish, Finish::Stopped));
    assert!(data.is_partial());
    assert!(!data.files.is_empty() && data.files.len() < 40);
    let root = &data.nodes[0];
    assert!(matches!(root.issue, Some(Issue::Partial)));
    assert_eq!(
        root.allocated,
        root.own_blocks
            + data
                .files
                .iter()
                .map(|&id| data.nodes[id].allocated)
                .sum::<u64>()
    );
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 40);
}

#[test]
fn keeps_allocated_blocks_and_the_cause_of_a_denied_folder() {
    // A privileged process can read the permission fixture.
    // SAFETY: geteuid has no inputs and reads the process identity.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let folder = temp.path().join("folder");
    let denied = folder.join("denied");
    let visible = folder.join("visible");
    fs::create_dir_all(&denied).unwrap();
    fs::write(denied.join("unread"), [0x76; 4096]).unwrap();
    fs::write(&visible, [0x23; 8192]).unwrap();
    let permissions = fs::metadata(&denied).unwrap().permissions();
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).unwrap();
    let location = Location::Local(temp.path().into());
    let result = analyze(&location, &mut Progress::default());
    fs::set_permissions(&denied, permissions).unwrap();

    let data = result.unwrap();
    assert!(matches!(data.finish, Finish::Complete));
    assert_eq!((data.issues, data.files.len()), (1, 1));
    assert!(data.is_partial());
    let visible_blocks = visible.metadata().unwrap().st_blocks() * 512;
    assert!(visible_blocks > 0);
    let folder = &data.nodes[find(&data, "folder")];
    assert_eq!(folder.coverage, Coverage::Partial);
    assert_eq!(folder.allocated, folder.own_blocks + visible_blocks);
    assert_eq!(
        data.nodes[0].allocated,
        data.nodes[0].own_blocks + folder.allocated
    );
    let [sample] = data.issue_examples.as_slice() else {
        panic!("expected one scan error example");
    };
    let node = &data.nodes[*sample];
    assert_eq!(data.path(*sample), Path::new("folder/denied"));
    assert_eq!(node.allocated, 0);
    assert_eq!(node.coverage, Coverage::Unavailable);
    let Some(Issue::Failure(error)) = &node.issue else {
        panic!("expected a read error for the denied folder");
    };
    assert!(matches!(
        error.as_ref(),
        TransferError::Failed(Failure::Access(error))
            if error.location == data.folder.join("folder/denied") && error.action == AccessAction::ReadChildren
                && matches!(&error.cause, crate::file_error::AccessCause::Local(cause)
                    if cause.raw_os_error() == Some(libc::EACCES))
    ));
    assert_eq!(fs::read(denied.join("unread")).unwrap(), [0x76; 4096]);
}

fn find(data: &Analysis, path: &str) -> NodeId {
    (0..data.nodes.len())
        .find(|&id| data.path(id) == Path::new(path))
        .unwrap()
}

#[test]
fn scans_beyond_the_comparison_depth_without_losing_sibling_files() {
    let temp = tempfile::tempdir().unwrap();
    let relative: PathBuf = std::iter::repeat_n("d", MAX_TREE_DEPTH + 3).collect();
    fs::create_dir_all(temp.path().join(&relative)).unwrap();
    fs::write(temp.path().join("counted"), [0x32; 4096]).unwrap();
    fs::write(temp.path().join(&relative).join("deep"), [9; 8192]).unwrap();
    let location = Location::Local(temp.path().into());
    let data = analyze(&location, &mut Progress::default()).unwrap();
    assert!(matches!(data.finish, Finish::Complete));
    assert!(!data.is_partial());
    let deep = find(&data, relative.join("deep").to_str().unwrap());
    assert_eq!(data.files.len(), 2);
    assert_eq!(data.files_in(find(&data, "d")).as_ref(), [deep]);
    assert_eq!(data.largest_three(find(&data, "d")), [deep]);
    assert_eq!(data.largest_three(0), data.files);
}

#[test]
fn scan_index_scales_past_comparison_limits_with_a_shared_prefix() {
    use crate::vfs::compare::{MAX_ENTRIES, MAX_PATH_BYTES};
    let prefix = format!("{}/{}", "a".repeat(180), "b".repeat(165));
    let mut data = Analysis::new(Location::Local("/fixture".into()));
    let mut parent = 0;
    for component in Path::new(&prefix) {
        let start = data.names.len();
        data.names.extend_from_slice(component.as_bytes());
        data.nodes.push(Node::new(
            start..data.names.len(),
            Kind::Folder,
            Some(parent),
        ));
        data.add_children(parent, parent + 1);
        parent += 1;
    }
    for node in &mut data.nodes {
        node.coverage = Coverage::Complete;
    }
    let mut work = Vec::new();
    let mut links = HashMap::new();
    let start = data.nodes.len();
    let count = MAX_ENTRIES + 3;
    assert!(prefix.len() * count > MAX_PATH_BYTES);
    for id in (1..=count).rev() {
        data.add_entry(
            parent,
            OsStr::new(&format!("f{id:06}")),
            Ok(entries::Entry {
                kind: Kind::File,
                identity: (1, id as u64),
                allocated: 4096,
                logical: 9,
                links: 1,
            }),
            &mut work,
            &mut links,
        );
    }
    assert!(links.is_empty());
    assert!(data.names.len() < count * 8);
    data.add_children(parent, start);
    for i in 0..start {
        let end = data.nodes.len();
        data.nodes[i].close_branch(end);
    }
    data.index();
    assert_eq!(data.files.len(), count);
    assert_eq!(
        data.nodes[0].allocated,
        4096 * count as u64
            + data.nodes[..start]
                .iter()
                .map(|n| n.own_blocks)
                .sum::<u64>()
    );
    assert_eq!(data.name(&data.nodes[data.files[0]]), "f000001");
    assert_eq!(
        data.path(*data.files.last().unwrap()),
        Path::new(&prefix).join(format!("f{count:06}"))
    );
    assert_eq!(data.largest_three(parent), &data.files[..3]);
    assert_eq!(data.files_in(parent).as_ref(), data.files);
}

#[test]
fn a_link_listed_before_its_lexically_first_path_is_reassigned() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("a/b")).unwrap();
    fs::write(temp.path().join("z"), [9; 8192]).unwrap();
    fs::hard_link(temp.path().join("z"), temp.path().join("a/b/first")).unwrap();
    fs::hard_link(temp.path().join("z"), temp.path().join("a/last")).unwrap();
    let (mut progress, mut view) = Progress::tracked();
    let data = analyze(&Location::Local(temp.path().to_owned()), &mut progress).unwrap();
    assert_eq!(view.snapshot().scanned_entries, data.nodes.len() - 1);
    assert_eq!(data.files, [find(&data, "a/b/first")]);
    assert_eq!(data.hard_links, 2);
    assert_eq!(data.nodes[find(&data, "z")].allocated, 0);
    assert!(data.nodes[find(&data, "a/last")].hard_link);
}

#[test]
fn losing_a_hard_link_during_the_walk_does_not_double_count() {
    let mut data = Analysis::new(Location::Local("/fixture".into()));
    let mut links = HashMap::new();
    for (name, count) in [("first", 2), ("last", 1)] {
        data.add_entry(
            0,
            OsStr::new(name),
            Ok(entries::Entry {
                kind: Kind::File,
                identity: (1, 7),
                allocated: 4096,
                logical: 4,
                links: count,
            }),
            &mut Vec::new(),
            &mut links,
        );
    }
    data.add_children(0, 1);
    data.index();
    assert_eq!(data.nodes[0].allocated, 4096);
    assert_eq!(data.files, [1]);
    assert_eq!(data.hard_links, 1);
}

#[test]
fn single_lookup_rejects_replaced_intermediate_directory() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("other/child")).unwrap();
    symlink("other", temp.path().join("link")).unwrap();
    let fd = fs::File::open(temp.path()).unwrap().into();
    assert!(open_folder(&fd, Path::new("link/child"), &Cancellation::default()).is_err());
}

#[test]
fn root_verification_does_not_overwrite_the_stop_outcome() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("root");
    let displaced = temp.path().join("displaced");
    fs::create_dir(&root).unwrap();
    for index in 0..20 {
        fs::write(root.join(index.to_string()), [0x42; 4096]).unwrap();
    }
    let location = Location::Local(root.clone());
    let mut checks = 0;
    let cancel = Cancellation::at_checkpoint(move || {
        checks += 1;
        if checks != 12 {
            return false;
        }
        fs::rename(&root, &displaced).unwrap();
        fs::create_dir(&root).unwrap();
        true
    });
    let data = analyze(&location, &mut Progress::with_cancellation(cancel)).unwrap();

    assert!(matches!(data.finish, Finish::Stopped));
    assert!(matches!(data.nodes[0].issue, Some(Issue::Partial)));
    assert!(data.is_partial() && !data.files.is_empty());
    assert_eq!(data.issues, 0);
    assert!(
        matches!(data.root_verification, Some(TransferError::Failed(Failure::Scan(error)))
            if matches!(error.as_ref(), ScanError::FolderUnavailable(path) if path == &data.folder)
        )
    );
    assert_eq!(
        fs::read_dir(temp.path().join("displaced")).unwrap().count(),
        20
    );
}

#[test]
fn losing_the_mount_at_final_verification_retains_counted_blocks_as_partial() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("counted");
    fs::write(&file, [0x73; 8192]).unwrap();
    let location = Location::Local(temp.path().into());
    let mut data = analyze(&location, &mut Progress::default()).unwrap();
    let allocated = data.nodes[0].allocated;
    assert!(!data.is_partial());

    let path = data.folder.path();
    let error = MutationError::smb_mount(
        path,
        SmbMutationAction::AnalyzeDiskUsage,
        crate::smb::SmbError::MissingMount(path.to_owned()),
    );
    data.record_root_error(error.into());

    assert!(data.is_partial());
    assert_eq!(data.nodes[0].allocated, allocated);
    assert_eq!(data.files.len(), 1);
    assert_eq!(data.nodes[data.files[0]].coverage, Coverage::Complete);
    assert!(data.root_verification.is_none());
    assert!(
        matches!(data.finish, Finish::VolumeUnverified(TransferError::Failed(Failure::Mutation(error)))
            if matches!(error.as_ref(), MutationError::SmbMount { path, .. } if path == data.folder.path()))
    );
}
