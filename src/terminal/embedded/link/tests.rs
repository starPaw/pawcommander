use super::*;
use crate::terminal::embedded::session::{Session, State};
use std::fs;
use std::time::{Duration, Instant};

#[test]
fn active_tab_wins_over_stale_replies_and_zsh_navigation_does_not_echo() {
    let a = Path::new("/a");
    let b = Path::new("/b");
    let mut link = Link::new();
    assert_eq!(link.update(7, Some(a), true), None);
    let wire = link.wire();
    wire.lock().unwrap().reply = Some((Status::Ready, b.into()));
    assert_eq!(link.update(8, Some(a), true), None);
    assert_eq!(link.generation(), 2);
    assert!(wire.lock().unwrap().reply.is_none());
    wire.lock().unwrap().reply = Some((Status::Ready, b.into()));
    assert_eq!(link.update(8, Some(a), false), None);
    assert_eq!(link.update(8, Some(a), true), Some(b.into()));
    assert_eq!(link.update(8, Some(b), true), None);
    assert_eq!(link.generation(), 2);
    assert_eq!(link.update(8, None, true), None);
    assert!(wire.lock().unwrap().request.is_none());
    wire.lock().unwrap().reply = Some((Status::Ready, a.into()));
    assert_eq!(link.update(8, None, true), None);
    assert_eq!(link.current.as_deref(), Some(a));
    link.enabled = false;
    assert_eq!(link.update(8, Some(b), true), None);
    assert!(wire.lock().unwrap().request.is_none());
    link.enabled = true;
    link.update(8, Some(b), true);
    assert_eq!(wire.lock().unwrap().request.as_deref(), Some(b));
    wire.lock().unwrap().reply = Some((Status::Failed, a.into()));
    assert_eq!(link.update(8, Some(b), true), None);
    assert_eq!(link.status, Status::Failed);
}

fn sync(session: &mut Session, folder: &Path) -> Option<PathBuf> {
    session.poll();
    assert!(!session.state.finished(), "unexpected terminal exit");
    let change = session.link.as_mut().unwrap().update(1, Some(folder), true);
    session.wake();
    change
}

fn until(session: &mut Session, mut done: impl FnMut(&mut Session) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !done(session) {
        if let State::Failed(error) = &session.state {
            panic!("linked zsh failed: {error:?}");
        }
        assert!(Instant::now() < deadline, "linked zsh timed out");
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn ready(session: &mut Session, folder: &Path) {
    until(session, |session| {
        assert!(sync(session, folder).is_none());
        let link = session.link.as_ref().unwrap();
        link.current.as_deref() == Some(folder) && link.status == Status::Ready
    });
}

#[test]
fn linked_zsh_keeps_unfinished_input_and_changes_to_literal_folders_without_execution() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let folder = root.join("a:b Ž 🐾 $(touch injected) ' \" ; $1\nend");
    fs::create_dir(&folder).unwrap();
    let ctx = egui::Context::default();
    let mut session = Session::linked(root.clone(), &ctx).unwrap();
    ready(&mut session, &root);
    assert!(session.input(b"print -r -- before"));
    std::thread::sleep(Duration::from_millis(200));
    sync(&mut session, &folder);
    until(&mut session, |session| {
        sync(session, &folder);
        session
            .link
            .as_ref()
            .unwrap()
            .wire()
            .lock()
            .unwrap()
            .reply
            .as_ref()
            .is_some_and(|(state, path)| *state == Status::Waiting && path == &root)
    });
    assert!(session.input(b"-after >> proof\r"));
    ready(&mut session, &folder);
    assert_eq!(fs::read(root.join("proof")).unwrap(), b"before-after\n");
    assert!(!root.join("injected").exists());
    assert!(session.input(b"print -r -- safe > proof; cd ..\r"));
    until(&mut session, |session| {
        sync(session, &folder).as_deref() == Some(root.as_path())
    });
    assert_eq!(fs::read(folder.join("proof")).unwrap(), b"safe\n");
    ready(&mut session, &root);
    session.shutdown();
}

#[test]
fn linked_zsh_does_not_interrupt_a_job_or_apply_a_cancelled_change() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let folder = root.join("next");
    fs::create_dir(&folder).unwrap();
    let ctx = egui::Context::default();
    let mut session = Session::linked(root.clone(), &ctx).unwrap();
    ready(&mut session, &root);
    assert!(session.input(b"print started > start; /bin/sleep 1; print finished >> proof\r"));
    until(&mut session, |_| root.join("start").is_file());
    sync(&mut session, &folder);
    std::thread::sleep(Duration::from_millis(120));
    session.link.as_mut().unwrap().enabled = false;
    sync(&mut session, &folder);
    until(&mut session, |session| {
        sync(session, &folder);
        let link = session.link.as_ref().unwrap();
        link.status == Status::Ready && link.current.as_deref() == Some(root.as_path())
    });
    assert_eq!(fs::read(root.join("proof")).unwrap(), b"finished\n");
    session.link.as_mut().unwrap().enabled = true;
    ready(&mut session, &folder);
    let missing = root.join("gone");
    until(&mut session, |session| {
        assert!(sync(session, &missing).is_none());
        session.link.as_ref().unwrap().status == Status::Failed
    });
    assert_eq!(
        session.link.as_ref().unwrap().current.as_ref(),
        Some(&folder)
    );
    session.shutdown();
}
