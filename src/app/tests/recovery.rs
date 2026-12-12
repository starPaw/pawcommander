use super::*;

#[test]
fn recovery_worker_tracks_active_operation_and_clears_known_completion() {
    for (fail, replaced) in [(false, false), (true, false), (false, true), (true, true)] {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("recovery");
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(root.path().into()));
        app.recovery = crate::recovery::Recovery::for_test(directory.clone(), &ctx);
        app.history = History::for_test(root.path().join("history.json"), &ctx);
        let (started, observed) = mpsc::channel();
        let (release, held) = mpsc::channel();
        app.start_progress_job(&ctx, "tracked job", move |progress| {
            let source = Location::Local(PathBuf::from("tracked source"));
            progress.results.plan([(source.clone(), None)]);
            progress.results.begin(&source);
            started.send(()).unwrap();
            held.recv().unwrap();
            if fail {
                Err("known operation failure".into())
            } else {
                progress.results.record(
                    &source,
                    None,
                    crate::result_history::Outcome::Completed,
                    None,
                );
                Ok("done".into())
            }
        });
        observed.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 1);
        assert!(crate::recovery::scan(&directory).unfinished.is_empty());
        let marker = std::fs::read_dir(&directory)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        if replaced {
            std::fs::rename(&marker, root.path().join("original-marker")).unwrap();
            std::fs::write(&marker, b"preserve the replacement").unwrap();
        }
        release.send(()).unwrap();
        poll_queue_until(&mut app, &ctx, |app| app.jobs.current.is_none());
        assert!(crate::recovery::scan(&directory).unfinished.is_empty());
        let (notice, failed) = app.notice.as_ref().unwrap();
        let message = if fail {
            "known operation failure"
        } else {
            "done"
        };
        assert!(notice.contains(message), "{notice}");
        assert_eq!(*failed, fail || replaced);
        if replaced {
            let history: serde_json::Value =
                serde_json::from_slice(&std::fs::read(root.path().join("history.json")).unwrap())
                    .unwrap();
            assert_eq!(history["records"][0]["message"], message);
            assert_eq!(history["records"][0]["failed"], fail);
            assert!(notice.contains(marker.to_str().unwrap()), "{notice}");
            assert_eq!(std::fs::read(marker).unwrap(), b"preserve the replacement");
        } else {
            assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
        }
    }
}

#[test]
fn recovery_worker_preserves_marker_after_caught_panic() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("recovery");
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    app.recovery = crate::recovery::Recovery::for_test(directory.clone(), &ctx);
    app.start_progress_job(&ctx, "panicked job", |_| panic!("injected worker panic"));
    poll_queue_until(&mut app, &ctx, |app| app.jobs.current.is_none());
    let report = crate::recovery::scan(&directory);
    assert!(report.errors.is_empty());
    assert_eq!(report.unfinished.len(), 1);
    assert_eq!(report.unfinished[0].label, "panicked job");
    assert!(app.notice.as_ref().unwrap().1);
}

#[cfg(target_os = "macos")]
#[test]
fn retained_marker_is_readable_on_receipt_of_the_worker_result() {
    for panics in [true, false] {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("recovery");
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = PawCommander::new(&cc, Some(root.path().into()));
        app.recovery = crate::recovery::Recovery::for_test(directory.clone(), &ctx);
        let (release, wait) = mpsc::channel();
        app.start_progress_job(&ctx, "retained operation", move |progress| {
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            if panics {
                panic!("injected worker panic");
            }
            // The default test history cannot persist this row.
            progress
                .results
                .plan([(Location::Local("source".into()), None)]);
            Ok("finished".into())
        });

        // Hold the UI lock so the worker cannot exit through its final repaint.
        let report = ctx.memory_mut(|_| {
            release.send(()).unwrap();
            app.jobs
                .current
                .as_ref()
                .unwrap()
                .result
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            crate::recovery::scan(&directory)
        });
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.unfinished.len(), 1, "panics = {panics}");
        assert_eq!(report.unfinished[0].label, "retained operation");
    }
}

#[test]
fn recovery_worker_refuses_to_start_without_persisted_marker() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("blocked-recovery");
    std::fs::write(&directory, b"foreign file").unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    app.recovery = crate::recovery::Recovery::for_test(directory.clone(), &ctx);
    let changed = root.path().join("must-not-exist");
    let worker_changed = changed.clone();
    app.start_progress_job(&ctx, "blocked job", move |_| {
        std::fs::write(worker_changed, b"unexpected work").unwrap();
        Ok("done".into())
    });
    poll_queue_until(&mut app, &ctx, |app| app.jobs.current.is_none());
    assert!(!changed.exists());
    assert_eq!(std::fs::read(&directory).unwrap(), b"foreign file");
    let (notice, failed) = app.notice.as_ref().unwrap();
    assert!(
        *failed && notice.contains(directory.to_str().unwrap()),
        "{notice}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn export_start_refusal_keeps_the_recovery_cause_in_the_reply_and_notice() {
    use crate::file_error::{
        ExportKind, ExportProblem, ExportTarget, Failure, RecoveryRecordAction,
        RecoveryRecordProblem, RecoveryStartError,
    };
    use crate::operations::TransferError;

    let root = tempfile::tempdir().unwrap();
    let recovery = root.path().join("blocked-recovery");
    let export = root.path().join("report.txt");
    std::fs::write(&recovery, b"foreign file").unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    app.recovery = crate::recovery::Recovery::for_test(recovery.clone(), &ctx);
    let (send, reply) = mpsc::channel();
    app.start_export(
        &ctx,
        ExportTarget {
            kind: ExportKind::DiagnosticReport,
            path: export.clone(),
        },
        Some(send),
        |_| panic!("export ran without a recovery record"),
    );

    let error = reply
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap_err();
    let TransferError::Failed(Failure::Export(error)) = error else {
        panic!("expected a failed export, got {error:?}");
    };
    assert_eq!(error.target.path, export);
    let ExportProblem::Operation(operation) = error.problem else {
        panic!("expected the export's operation failure");
    };
    let TransferError::Failed(Failure::RecoveryStart(refusal)) = *operation else {
        panic!("expected the original recovery refusal");
    };
    assert!(
        matches!(refusal.as_ref(), RecoveryStartError::Record { cause, cleanup: None }
        if cause.path == recovery && matches!(
            &cause.problem, RecoveryRecordProblem::Write {
                action: RecoveryRecordAction::CreateDirectory, source
            } if source.raw_os_error() == Some(libc::EEXIST)
        ))
    );

    poll_queue_until(&mut app, &ctx, |app| app.jobs.current.is_none());
    let (notice, failed) = app.notice.as_ref().unwrap();
    assert!(*failed && notice.contains("report.txt") && notice.contains("blocked-recovery"));
    assert_eq!(std::fs::read(recovery).unwrap(), b"foreign file");
    assert!(!export.exists());
}

#[test]
fn recovery_worker_retains_marker_when_history_cannot_be_saved() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("recovery");
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    app.recovery = crate::recovery::Recovery::for_test(directory.clone(), &ctx);
    // The default test history has no disk worker and cannot acknowledge persistence.
    app.start_progress_job(&ctx, "history failure", |progress| {
        progress
            .results
            .plan([(Location::Local(PathBuf::from("source")), None)]);
        Ok("finished operation".into())
    });
    poll_queue_until(&mut app, &ctx, |app| app.jobs.current.is_none());
    assert_eq!(crate::recovery::scan(&directory).unfinished.len(), 1);
    let marker = std::fs::read_dir(&directory)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let (notice, failed) = app.notice.as_ref().unwrap();
    assert!(
        *failed && notice.starts_with("finished operation"),
        "{notice}"
    );
    assert!(notice.contains(marker.to_str().unwrap()), "{notice}");
}

#[test]
fn recovery_window_blocks_file_shortcuts_and_drops() {
    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    app.recovery.reopen(&ctx);
    assert!(app.keyboard_blocked(&ctx));
    assert!(!app.drop_enabled());
}

#[test]
fn recovery_report_suspends_existing_new_folder_dialog_enter() {
    let root = tempfile::tempdir().unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = PawCommander::new(&cc, Some(root.path().into()));
    app.dialog = Some(Dialog::NewFolder {
        parent: root.path().to_path_buf().into(),
        name: "must-not-be-created".into(),
    });
    app.recovery.reopen(&ctx);
    let mut frame = eframe::Frame::_new_kittest();
    let _ = ctx.run_test_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(1000.0, 700.0),
            )),
            events: vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        },
        |ui| eframe::App::ui(&mut app, ui, &mut frame),
    );
    assert!(app.recovery.is_open());
    assert!(matches!(app.dialog, Some(Dialog::NewFolder { .. })));
    assert!(app.jobs.current.is_none());
    assert!(!root.path().join("must-not-be-created").exists());
}

#[cfg(target_os = "macos")]
#[test]
fn saved_queue_deferral_reenters_the_normal_queue_only_after_review() {
    use crate::{recovery::queue::Action, vfs::queue};
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().canonicalize().unwrap();
    let folder = base.join("journal");
    let source = base.join("source");
    let destination = base.join("target");
    std::fs::create_dir(&destination).unwrap();
    std::fs::write(&source, b"saved queue proof").unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    {
        let mut app = PawCommander::new(&cc, Some(base.clone()));
        app.recovery = crate::recovery::Recovery::for_test(folder.clone(), &ctx);
        app.recovery.queue.enabled = true;
        let held = hold_queue(&mut app);
        app.start_transfer(
            &ctx,
            "copy",
            vec![source.clone().into()],
            destination.clone().into(),
            TransferKind::Copy,
            false,
        );
        poll_queue_until(&mut app, &ctx, |app| {
            app.jobs
                .pending
                .front()
                .and_then(|job| job.deferral())
                .is_some_and(|control| control.ready())
        });
        app.defer_pending_job(0);
        held.send(JobCompletion::text(Ok("released".into())))
            .unwrap();
        poll_queue_until(&mut app, &ctx, |app| !app.jobs.is_busy());
        assert!(!destination.join("source").exists());
    }
    let mut restarted = PawCommander::new(&cc, Some(base.clone()));
    restarted.recovery = crate::recovery::Recovery::for_test(folder.clone(), &ctx);
    restarted.history = History::for_test(base.join("history.json"), &ctx);
    poll_queue_until(&mut restarted, &ctx, |app| app.recovery.is_open());
    assert!(!restarted.jobs.is_busy());
    assert!(!destination.join("source").exists());
    let offer = queue::scan(&folder).0.pop().unwrap();
    restarted.saved_queue_action(&ctx, Action::Continue(offer));
    poll_queue_until(&mut restarted, &ctx, |app| !app.jobs.is_busy());
    assert_eq!(
        std::fs::read(destination.join("source")).unwrap(),
        b"saved queue proof"
    );
    assert!(queue::scan(&folder).0.is_empty());
}
