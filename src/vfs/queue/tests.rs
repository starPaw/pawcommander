use super::*;
use std::fs;
use std::time::{Duration, Instant};

fn setup() -> (tempfile::TempDir, Request) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let a = root.join("alpha");
    let b = root.join("beta");
    fs::write(&a, b"first").unwrap();
    fs::create_dir(&b).unwrap();
    fs::write(b.join("nested"), b"second").unwrap();
    let destination = root.join("target");
    fs::create_dir(&destination).unwrap();
    let request = Request {
        sources: vec![Location::Local(a), Location::Local(b)],
        destination: Location::Local(destination),
        kind: TransferKind::Copy,
        verify: true,
    };
    (temp, request)
}

fn one(temp: &tempfile::TempDir) -> Offer {
    let (mut offers, errors) = scan(temp.path());
    assert!(errors.is_empty());
    assert_eq!(offers.len(), 1);
    offers.pop().unwrap()
}

fn wait(service: &Service) {
    let until = Instant::now() + Duration::from_secs(3);
    while service.busy() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!service.busy() && !service.warning());
}

#[test]
fn saved_queue_never_reoffers_a_claimed_root_even_if_the_app_died_before_publication() {
    let (temp, request) = setup();
    let manifest = Manifest::build(request, &mut Progress::default()).unwrap();
    let mut record = journal::write(temp.path(), manifest).unwrap();
    assert!(scan(temp.path()).0.is_empty(), "live records are locked");
    record.claim(0).unwrap();
    assert!(record.claim(0).is_err());
    drop(record);
    let offer = one(&temp);
    assert_eq!((offer.count(), offer.excluded()), (1, 1));
    let input = offer.request(&[]).unwrap();
    assert!(input.sources[0].path().ends_with("beta"));
    assert!(input.verify);
    let mut record = journal::reopen(&offer).unwrap();
    record.claim(1).unwrap();
    drop(record);
    assert!(
        journal::reopen(&offer).is_err(),
        "stale review cannot run again"
    );
    assert!(scan(temp.path()).0.is_empty());
}

#[test]
fn saved_queue_rejects_marker_damage_and_keeps_unrelated_files() {
    let (temp, request) = setup();
    drop(
        journal::write(
            temp.path(),
            Manifest::build(request, &mut Progress::default()).unwrap(),
        )
        .unwrap(),
    );
    let offer = one(&temp);
    let path = offer.path().to_owned();
    let raw = fs::read(&path).unwrap();
    for offset in [0, 20, 45, raw.len() - 1] {
        let mut damaged = raw.clone();
        damaged[offset] ^= 1;
        fs::write(&path, damaged).unwrap();
        let (offers, errors) = scan(temp.path());
        assert!(offers.is_empty() && !errors.is_empty());
        assert!(journal::reopen(&offer).is_err());
    }
    fs::write(&path, &raw[..raw.len() - 32]).unwrap();
    assert!(journal::reopen(&offer).is_err());
    let saved = temp.path().join("original-record");
    fs::rename(&path, &saved).unwrap();
    std::os::unix::fs::symlink(&saved, &path).unwrap();
    assert!(offer.discard().is_err());
    assert!(saved.exists() && path.is_symlink());
}

#[test]
fn saved_queue_rechecks_source_tree_and_destination_after_review() {
    for target_changed in [false, true] {
        let (temp, request) = setup();
        drop(
            journal::write(
                temp.path(),
                Manifest::build(request, &mut Progress::default()).unwrap(),
            )
            .unwrap(),
        );
        let offer = one(&temp);
        let input = offer.request(&[]).unwrap();
        let mut progress = Progress::default();
        let plan = transfer_plan(
            &input.sources,
            &input.destination,
            input.kind,
            &mut progress,
        )
        .unwrap();
        let mut service = Service::default();
        let mut receipt = service
            .restore(&eframe::egui::Context::default(), offer)
            .unwrap()
            .open(&mut progress)
            .unwrap();
        receipt
            .check(&plan, &input.destination, input.kind, &mut progress)
            .unwrap();
        if target_changed {
            let path = input.destination.path();
            fs::rename(path, temp.path().join("former")).unwrap();
            fs::create_dir(path).unwrap();
        } else {
            fs::write(temp.path().join("beta/nested"), b"change").unwrap();
        }
        let beta = plan
            .iter()
            .find(|item| item.original.path().ends_with("beta"))
            .unwrap();
        assert!(receipt
            .claim(beta, &input.destination, &mut progress)
            .is_err());
        drop(receipt);
        wait(&service);
        assert_eq!(one(&temp).count(), 2);
        one(&temp).discard().unwrap();
        assert!(scan(temp.path()).0.is_empty());
        assert!(temp.path().join("alpha").exists());
    }
}

#[test]
fn saved_queue_drops_pending_capture_without_leaking_a_record_or_touching_sources() {
    let (temp, request) = setup();
    let mut service = Service::default();
    let ticket = service
        .capture(
            &eframe::egui::Context::default(),
            temp.path().into(),
            request,
            &Default::default(),
        )
        .unwrap();
    wait(&service);
    let record = ticket.open(&mut Progress::default()).unwrap();
    assert!(scan(temp.path()).0.is_empty());
    drop(record);
    wait(&service);
    assert!(scan(temp.path()).0.is_empty());
    assert_eq!(fs::read(temp.path().join("alpha")).unwrap(), b"first");
}

#[test]
fn saved_queue_sftp_uses_current_credentials_and_never_serializes_key_paths() {
    let endpoint = Endpoint {
        host: "test.invalid".into(),
        port: 2222,
        user: "user".into(),
        key: Some("/private/test-secret".into()),
        jump: None,
    };
    let encoded = Saved::encode(&Location::Sftp {
        endpoint: endpoint.clone(),
        path: "/project/file".into(),
    })
    .unwrap();
    let raw = serde_json::to_string(&encoded).unwrap();
    assert!(!raw.contains("test-secret") && !raw.contains("key"));
    assert!(encoded.resolve(&[]).is_err());
    let mut other = endpoint.clone();
    other.user = "someone-else".into();
    assert!(encoded.resolve(&[other]).is_err());
    let mut current = endpoint.clone();
    current.key = Some("/private/reconnected".into());
    let actual = encoded.resolve(std::slice::from_ref(&current)).unwrap();
    assert_eq!(actual.sftp_endpoint(), Some(&current));
    assert!(encoded.resolve(&[endpoint, current]).is_err());
    assert!(Saved::encode(&Location::Local("relative".into())).is_err());
    assert!(Saved::encode(&Location::Local("/tmp/../different".into())).is_err());
}

#[test]
fn saved_queue_deferral_releases_a_durable_receipt_without_starting() {
    let (temp, request) = setup();
    let mut service = Service::default();
    let ticket = service
        .capture(
            &eframe::egui::Context::default(),
            temp.path().into(),
            request,
            &Default::default(),
        )
        .unwrap();
    let control = ticket.deferral().unwrap();
    wait(&service);
    assert!(control.ready() && control.defer() && !control.defer());
    drop(ticket);
    wait(&service);
    let offer = one(&temp);
    assert_eq!(offer.count(), 2);
    assert!(!temp.path().join("target/alpha").exists());
    offer.discard().unwrap();
}
