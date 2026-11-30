use super::{browse, download, Endpoint, WebDavError};
use std::{env, fs};
use zeroize::Zeroizing;

#[test]
#[ignore = "requires disposable HTTPS WebDAV fixture and local reference file"]
fn disposable_https_download() {
    let endpoint = Endpoint::parse(
        &env::var("PAWCOMMANDER_TEST_WEBDAV_URL").expect("fixture URL"),
        &env::var("PAWCOMMANDER_TEST_WEBDAV_USER").expect("fixture user"),
    )
    .unwrap();
    let password = Zeroizing::new(env::var("PAWCOMMANDER_TEST_WEBDAV_PASSWORD").expect("password"));
    let reference = env::var_os("PAWCOMMANDER_TEST_WEBDAV_SAMPLE").expect("reference file path");
    let expected = fs::read(reference).unwrap();
    let entry = browse(&endpoint, &password, &|| false)
        .unwrap()
        .into_iter()
        .find(|entry| entry.name == "space name.txt")
        .expect("sample file in collection");
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join(&entry.name);

    // A real DAV server must reject a conditional GET for a stale listing.
    let mut stale = entry.clone();
    stale.etag = Some(r#""stale-fixture-version""#.into());
    assert_eq!(
        download(&endpoint, &password, &stale, &path, &|| false),
        Err(WebDavError::VersionChanged)
    );
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 0);

    download(&endpoint, &password, &entry, &path, &|| false).unwrap();
    assert_eq!(fs::read(&path).unwrap(), expected);

    fs::write(&path, b"locally edited").unwrap();
    assert_eq!(
        download(&endpoint, &password, &entry, &path, &|| false),
        Err(WebDavError::DestinationExists)
    );
    assert_eq!(fs::read(&path).unwrap(), b"locally edited");
    assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
}
