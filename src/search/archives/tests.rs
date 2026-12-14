use super::*;
use std::os::unix::fs::symlink;

#[test]
fn archive_search_keeps_the_form_folder_and_ignores_another_panes_selection() {
    let pane = Location::Local("/project".into());
    let downloads = Location::Local("/Downloads".into());
    let (scope, selection) = Scope::resolve(&pane, Some(&downloads), || {
        panic!("selection belongs to a different folder")
    })
    .unwrap();
    assert!(matches!(scope, Scope::Folder(path) if path == Path::new("/Downloads")));
    assert!(selection.is_empty());

    for request in [None, Some(&pane)] {
        let (_, selection) = Scope::resolve(&pane, request, || {
            vec![
                Location::Local("/project/a.zip".into()),
                Location::Local("/project/b.txt".into()),
            ]
        })
        .unwrap();
        assert_eq!(selection, [PathBuf::from("/project/a.zip")]);
    }
}

#[test]
fn archive_search_keeps_requested_archive_and_member_prefix() {
    let pane = Location::Local("/other".into());
    let requested = Location::Archive {
        archive: PathBuf::from("/project/a.zip").into(),
        path: "docs".into(),
    };
    let (scope, selection) = Scope::resolve(&pane, Some(&requested), || {
        panic!("archive member scope does not use a pane selection")
    })
    .unwrap();
    assert!(matches!(scope, Scope::Inside(archive, prefix)
        if archive == Path::new("/project/a.zip") && prefix == Path::new("docs")));
    assert!(selection.is_empty());
}

fn request(format: Format, target: Target, query: &str) -> Request {
    Request {
        format,
        target,
        query: query.into(),
        prefix: PathBuf::new(),
        entries: MAX_ENTRIES,
        expanded: MAX_OUTPUT,
        hits: MAX_RESULTS,
    }
}

fn archive(flag: &str, format: &str) -> Vec<u8> {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("folder")).unwrap();
    fs::write(dir.join("folder/hello.txt"), "first\nHello мир\n").unwrap();
    let output = Command::new("/usr/bin/bsdtar")
        .current_dir(dir)
        .env_clear()
        .env("COPYFILE_DISABLE", "1")
        .args([flag, "-", "--format", format, "folder/hello.txt"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn searches_names_text_and_regex_inside_zip_tar_seven_zip_and_compressed_tar() {
    for (flag, format, kind) in [
        ("-cf", "zip", Format::Zip),
        ("-cf", "ustar", Format::Tar),
        ("-cf", "7zip", Format::Seven),
        ("-czf", "ustar", Format::Gzip),
        ("-cjf", "ustar", Format::Bzip2),
        ("-cJf", "ustar", Format::Xz),
    ] {
        let bytes = archive(flag, format);
        for (target, needle) in [
            (Target::Name, "*.TXT"),
            (Target::Text, "мир"),
            (Target::Regex, "He.+ мир$"),
        ] {
            let report = worker::scan(&request(kind, target, needle), &bytes);
            assert_eq!(report.results.len(), 1, "{kind:?} {report:?}");
            let hit = &report.results[0];
            assert_eq!(hit.path, "folder/hello.txt");
            assert_eq!(hit.line, (target != Target::Name).then_some(2));
            assert_eq!(report.stop, None);
        }
    }
}

#[test]
fn reads_a_stored_rar_member_without_extraction() {
    // Single stored RAR4 member, generated for this fixture.
    let bytes = &[
        0x52, 0x61, 0x72, 0x21, 0x1a, 0x07, 0x00, 0xcf, 0x90, 0x73, 0x00, 0x00, 0x0d, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x78, 0x76, 0x74, 0x00, 0x80, 0x30, 0x00, 0x15, 0x00, 0x00,
        0x00, 0x15, 0x00, 0x00, 0x00, 0x03, 0x6f, 0x81, 0xac, 0x32, 0x00, 0x00, 0x00, 0x00, 0x14,
        0x30, 0x10, 0x00, 0xa4, 0x81, 0x00, 0x00, 0x66, 0x6f, 0x6c, 0x64, 0x65, 0x72, 0x2f, 0x68,
        0x65, 0x6c, 0x6c, 0x6f, 0x2e, 0x74, 0x78, 0x74, 0x6c, 0x69, 0x6e, 0x65, 0x20, 0x31, 0x0a,
        0x48, 0x65, 0x6c, 0x6c, 0x6f, 0x20, 0x61, 0x72, 0x63, 0x68, 0x69, 0x76, 0x65, 0x0a, 0x04,
        0xb0, 0x7b, 0x00, 0x00, 0x07, 0x00,
    ];
    let report = worker::scan(&request(Format::Rar, Target::Text, "Hello archive"), bytes);
    assert_eq!(report.results[0].path, "folder/hello.txt");
    assert_eq!(report.results[0].line, Some(2));
}

// Construct small ustar fixtures, including names a safe archive writer refuses.
fn add_tar(output: &mut Vec<u8>, name: &str, kind: u8, payload: &[u8]) {
    let mut header = [0u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    header[100..108].copy_from_slice(b"0000644\0");
    header[124..136].copy_from_slice(format!("{:011o}\0", payload.len()).as_bytes());
    header[148..156].fill(b' ');
    header[156] = kind;
    if matches!(kind, b'1' | b'2') {
        header[157..164].copy_from_slice(b"outside");
    }
    header[257..265].copy_from_slice(b"ustar\x0000");
    let sum = header.iter().map(|b| *b as u32).sum::<u32>();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    output.extend_from_slice(&header);
    output.extend_from_slice(payload);
    output.resize(output.len().next_multiple_of(512), 0);
}

#[test]
fn rejects_unsafe_and_duplicate_members_and_never_opens_links() {
    let mut bytes = Vec::new();
    for path in [
        "../escape",
        "/absolute",
        "bad\\separator",
        "ok/path.txt",
        "ok/path.txt",
    ] {
        add_tar(&mut bytes, path, b'0', b"needle");
    }
    add_tar(&mut bytes, "hard", b'1', b"");
    add_tar(&mut bytes, "link", b'2', b"");
    bytes.extend([0; 1024]);
    let report = worker::scan(&request(Format::Tar, Target::Text, "needle"), &bytes);
    assert_eq!(report.unsafe_paths, 4, "{report:?}");
    assert_eq!(report.links, 2);
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].path, "ok/path.txt");
}

#[test]
fn member_scope_matches_whole_components_and_supports_internal_path_masks() {
    let mut bytes = Vec::new();
    for path in ["folder/a.txt", "folder/sub/a.txt", "folder2/a.txt"] {
        add_tar(&mut bytes, path, b'0', b"one");
    }
    bytes.extend([0; 1024]);
    let mut query = request(Format::Tar, Target::Name, "FOLDER/*");
    query.prefix = "folder".into();
    let report = worker::scan(&query, &bytes);
    assert_eq!(report.results.len(), 2);
    query.prefix = "folder/sub".into();
    let report = worker::scan(&query, &bytes);
    assert_eq!(report.results.len(), 1);
}

#[test]
fn file_and_result_limits_keep_only_complete_validated_text() {
    let mut bytes = Vec::new();
    add_tar(&mut bytes, "binary", b'0', b"hello\0world");
    add_tar(&mut bytes, "invalid", b'0', b"hello\xff");
    add_tar(&mut bytes, "huge", b'0', &vec![b'a'; 1024 * 1024 + 1]);
    add_tar(&mut bytes, "lines", b'0', b"hello\nhello\nhello");
    bytes.extend([0; 1024]);
    let mut query = request(Format::Tar, Target::Text, "hello");
    query.hits = 2;
    let report = worker::scan(&query, &bytes);
    assert_eq!(report.binary, 2);
    assert_eq!(report.large, 1);
    assert_eq!(report.results.len(), 2);
    assert_eq!(report.stop, Some(Stop::MatchLimit));
}

#[test]
fn expanded_bytes_entries_and_truncated_data_are_bounded() {
    let mut bytes = Vec::new();
    add_tar(&mut bytes, "one", b'0', b"hello");
    add_tar(&mut bytes, "two", b'0', b"hello again");
    bytes.extend([0; 1024]);
    let mut query = request(Format::Tar, Target::Text, "hello");
    query.expanded = 5;
    let reply = worker::scan(&query, &bytes);
    assert_eq!(reply.results.len(), 1);
    assert_eq!(reply.stop, Some(Stop::ContentLimit));
    query.expanded = MAX_OUTPUT;
    query.entries = 1;
    assert_eq!(worker::scan(&query, &bytes).stop, Some(Stop::EntryLimit));
    let reply = worker::scan(&query, &bytes[..515]);
    assert!(reply.results.is_empty());
    assert_eq!(reply.stop, Some(Stop::Corrupt));
}

#[test]
fn malformed_or_wrong_format_input_does_not_produce_results() {
    for kind in [Format::Zip, Format::Tar, Format::Rar, Format::Seven] {
        let report = worker::scan(&request(kind, Target::Text, "secret"), b"secret");
        assert!(report.results.is_empty());
        assert_eq!(report.stop, Some(Stop::Corrupt));
    }
}

#[test]
fn invalid_worker_paths_and_results_are_rejected_before_publication() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("archive.tar");
    fs::write(&path, b"data").unwrap();
    let query = request(Format::Tar, Target::Text, "test");
    for (member, line) in [("../unsafe", 1), ("folder/file.txt", 0), ("a/./b", 2)] {
        let reply = Reply {
            results: vec![Match {
                path: member.into(),
                line: Some(line),
                excerpt: String::new(),
            }],
            ..Default::default()
        };
        let mut report = Report::default();
        assert!(report
            .add(&path, fs::metadata(&path).unwrap(), &query, reply)
            .is_err());
        assert!(report.results.is_empty());
    }
}

#[test]
fn source_links_and_replacements_are_refused() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let original = root.join("one.zip");
    fs::write(&original, b"old").unwrap();
    let alias = root.join("alias.zip");
    symlink(&original, &alias).unwrap();
    assert!(open(&alias).is_err());
    let hit = Hit {
        original: Arc::new(open(&original).unwrap().1),
        archive: original.clone(),
        member: "x".into(),
        line: None,
        excerpt: String::new(),
    };
    fs::rename(&original, root.join("kept")).unwrap();
    fs::write(original, b"new").unwrap();
    assert!(hit.reveal(false, &mut Progress::default()).is_err());
}

#[test]
fn cancelled_and_oversized_inputs_do_not_launch_a_helper() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let file = root.join("test.zip");
    File::create(&file)
        .unwrap()
        .set_len(MAX_ARCHIVE_BYTES as u64 + 1)
        .unwrap();
    let report = find(
        Scope::Folder(root.clone()),
        Target::Name,
        "a".into(),
        &mut Progress::default(),
    )
    .unwrap();
    assert_eq!(report.warnings.len(), 1);
    assert!(report.results.is_empty());
    let mut progress = Progress::default();
    progress.cancellation().request();
    assert!(matches!(
        find(Scope::Folder(root), Target::Text, "a".into(), &mut progress),
        Err(TransferError::Cancelled)
    ));
}

#[test]
fn empty_or_invalid_queries_and_large_selections_are_rejected_without_scanning() {
    let run = |target, q: &str| {
        find(
            Scope::Selected(vec!["/tmp/not-opened.zip".into()]),
            target,
            q.to_owned(),
            &mut Progress::default(),
        )
    };
    assert!(run(Target::Name, "").is_err());
    assert!(run(Target::Text, &"x".repeat(1025)).is_err());
    assert!(run(Target::Regex, "[").is_err());
    assert!(find(
        Scope::Selected(vec!["/tmp/not-opened.tar".into(); MAX_ARCHIVES + 1]),
        Target::Name,
        "a".into(),
        &mut Progress::default()
    )
    .is_err());
}

#[test]
fn encrypted_text_is_skipped_and_bad_crc_yields_no_excerpt() {
    let temp = tempfile::tempdir().unwrap();
    fs::write(temp.path().join("message.txt"), b"needle").unwrap();
    let pack = |encrypted: bool| {
        let mut zip = Command::new("/usr/bin/zip");
        zip.current_dir(temp.path()).env_clear().args(["-q", "-0"]);
        if encrypted {
            zip.args(["-P", "synthetic-fixture"]);
        }
        let target = if encrypted {
            "protected.zip"
        } else {
            "plain.zip"
        };
        let result = zip.args([target, "message.txt"]).output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        fs::read(temp.path().join(target)).unwrap()
    };
    let request = request(Format::Zip, Target::Text, "eedle");
    let encrypted = worker::scan(&request, &pack(true));
    assert!(encrypted.results.is_empty());
    assert_eq!(encrypted.encrypted, 1, "{encrypted:?}");
    let mut broken = pack(false);
    let at = broken.windows(6).position(|w| w == b"needle").unwrap();
    broken[at] ^= 1;
    let result = worker::scan(&request, &broken);
    assert!(result.results.is_empty());
    assert_eq!(result.stop, Some(Stop::Corrupt));
}

#[test]
fn folder_is_shallow_and_stops_at_archive_count_limit() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let nested = root.join("nested");
    fs::create_dir(&nested).unwrap();
    fs::write(nested.join("extra.zip"), b"").unwrap();
    fs::write(root.join("note.txt"), b"").unwrap();
    for index in 0..MAX_ARCHIVES + 1 {
        fs::write(root.join(format!("{index}.ZIP")), b"").unwrap();
    }
    let mut report = Report::default();
    let (paths, _) = collect(
        Scope::Folder(root.clone()),
        &mut report,
        &Cancellation::default(),
    )
    .unwrap();
    assert_eq!(paths.len(), MAX_ARCHIVES);
    assert_eq!(report.warnings.len(), 1);
    assert!(paths
        .iter()
        .all(|p| p.parent() == Some(&root) && supported(p)));
}
