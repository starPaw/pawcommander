# Contributing to PawCommander

Bug reports, focused fixes, translations, and documentation improvements are welcome.

## Report a problem

Use the issue templates and include your OS, app version or commit, steps to reproduce, and expected/actual behavior. For transfer bugs, say whether both locations are local or SFTP and whether an existing destination was involved. Use disposable sample files when reproducing file-operation problems.

Remove personal paths, hostnames, usernames, credentials, and file contents from logs and screenshots. For vulnerabilities, follow [SECURITY.md](SECURITY.md).

## Develop a change

Follow the build prerequisites in the [README](README.md), then create a branch and make a focused change. The Rust toolchain and Cargo lockfile are pinned. Use the [architecture and source map](docs/architecture.md) to find the owning modules, worker boundaries and focused test commands.

```sh
cargo run --locked
python3 scripts/check.py
```

The Python 3 script uses only the standard library and runs from the repository root on macOS, Linux and Windows (`python scripts/check.py` where that is your Python command). Its full mode runs `cargo fmt --check`, `cargo test --locked`, `cargo clippy --all-targets --locked -- -D warnings`, then `git diff --check`, stopping at the first failure. It prints each command's output and elapsed time. It does not install tools, clean build artifacts or modify Git state.

During iteration, run the relevant test filter from the source map. `python3 scripts/check.py --quick` checks formatting, compiles all targets with `cargo check --all-targets --locked`, and checks the diff; it does **not** run tests or Clippy and does not replace the full submission checks. Add `--offline` when Cargo dependencies are already cached.

For reproducible timing records, use `python3 scripts/check.py --offline --report target/check-report.json`. The optional JSON report records tool versions, UTC start/end times, platform, commands, monotonic elapsed times and exit codes, including a failed stage. Relative report paths are resolved from the repository root. Compare runs on the same host with the same check mode, dependency versions and build/cache state; a warm build and a clean build are different baselines. Keep reports local and measure before claiming an improvement in development speed.

Changes to file operations should cover cancellation, conflicts, partial failures, and preservation of existing source/destination data where relevant. Include meaningful regression tests for changed behavior. Mention the platforms and native integrations you actually tested in your pull request.

The UI supports English, Russian, and Czech on macOS. Add static messages to [the translation catalog](src/i18n/catalog.rs) and use `text!` to display them. Use `key!` when passing a message for translation later. Add messages with values to [the format catalog](src/i18n/formats.rs) and use `tr_format!` with the English template as the key and explicit named arguments. Rust checks keys and format arguments during compilation. Keep file paths, command syntax, and stored data independent of the interface language. Keep the application and credential-store identifiers consistent with the macOS bundle identifier.

## Optional integration checks

For changes to [Apple Shortcuts](docs/USER_GUIDE.md#apple-shortcuts-on-macos), test the packaged app on macOS 13 or later with full Xcode. The [Swift checks](tests/shortcuts/VerifyActions.swift) call the actions directly and skip the system entry point. Launch the new bundle in an isolated test account and use a temporary shortcut to check a fresh extension launch.

1. Pass a file containing exactly `abc` without a newline to **Calculate SHA-256 with PawCommander**. Expect `ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad`.
2. Use **Compare Files with PawCommander** on that file and a copy. Expect true. Replace the copy with a file containing `abd` and expect false.
3. If several builds are installed, verify the running extension belongs to the test bundle. Remove the temporary shortcut after the check.

On macOS, `cargo test --locked disposable_https_browse -- --ignored` exercises the WebDAV browser transport against a disposable HTTPS server with Basic authentication. Set `PAWCOMMANDER_TEST_WEBDAV_URL`, `PAWCOMMANDER_TEST_WEBDAV_USER` and `PAWCOMMANDER_TEST_WEBDAV_PASSWORD` for the test process. The collection should contain `hello.txt`, `space name.txt` and `subfolder/nested.txt`. For a private fixture CA, point `CURL_CA_BUNDLE` at its PEM certificate for this run.

To check downloads against the same server, set `PAWCOMMANDER_TEST_WEBDAV_SAMPLE` to a local reference copy of `space name.txt` and run `cargo test --locked disposable_https_download -- --ignored`. The server must provide the file size and a strong ETag and honor `If-Match`. The test compares the downloaded bytes with the reference and checks that a stale version or occupied destination leaves the destination directory intact.

On macOS/Linux with OpenSSH server tools and Python 3:

```sh
bash scripts/test-sftp.sh
PAWCOMMANDER_TEST_SFTP_HOST=::1 bash scripts/test-sftp.sh
PAWCOMMANDER_TEST_DISABLE_STATVFS=1 bash scripts/test-sftp.sh
PAWCOMMANDER_TEST_SFTP_RECONNECT=1 bash scripts/test-sftp.sh
PAWCOMMANDER_TEST_SFTP_METADATA_DENIED=1 bash scripts/test-sftp.sh
PAWCOMMANDER_TEST_SFTP_PROXYJUMP=1 bash scripts/test-sftp.sh # macOS
```

The script creates a temporary loopback-only SSH server, generates disposable keys, and cleans up on exit. It does not change your SSH configuration. Local OS policy may prevent launching `sshd`.

The standard fixture covers SFTP name search with filters, depth and time limits, cancellation, and a branch replaced with a symlink during the walk. It also checks the traversal and result caps using disposable files.

The reconnect mode starts a temporary SSH agent and uses an OpenSSH SFTP subsystem wrapper to withhold rename replies. It checks reconnect and inspection after disconnects before or after publication. It uses `/usr/libexec/sftp-server` by default. Set `SFTP_SERVER_BIN` if your OpenSSH server uses another path.

On macOS the reconnect mode also drops the socket during file and folder copies and moves in both directions. It checks exact remaining writes, preservation of an existing destination for a file replacement, and reuse of already complete children. It withholds the reply after a move puts the original on the server into staging and verifies that recovery finishes using the existing destination.

The metadata-denied mode disables `setstat` and `fsetstat` on the temporary server. It checks that copies complete with field-specific warnings and that **Change permissions** reports the server's refusal. The standard mode also checks that numeric and symbolic permission changes match their preview, skips changed entries and symbolic links, and honors cancellation before sending a permission update.

The ProxyJump mode starts two OpenSSH servers with separate host and client keys. It checks both SHA-256 fingerprints, cancellation before authenticating to the target, a 5 MiB upload and download, reconnect, and refusal when either host key differs or the jump host denies forwarding.

On macOS, run `PAWCOMMANDER_TEST_SFTP_TERMINAL=1 bash scripts/test-sftp.sh` to execute the SSH launch document against a disposable OpenSSH server. The test verifies the interactive shell, PTY, exact folder and identity path, and refusal when the folder is missing or the host is unknown.

Run `cargo test --locked terminal::embedded` on macOS for the embedded terminal's local PTY, window size, input focus and process cleanup. Run `PAWCOMMANDER_TEST_SFTP_TERMINAL=embedded bash scripts/test-sftp.sh` to check the remote working folder and PTY resize through a disposable OpenSSH connection.

Run `bash scripts/test-ssh-interactive.sh` with a C compiler, `pkg-config`, OpenSSH key generation tools and a libssh build with server support. The loopback fixture exercises first-use trust, cancellation, hashed OpenSSH host records, key rotation, keyboard-interactive rounds and a second factor after key authentication. It compares the fingerprints with `ssh-keygen` and writes trust records only in its temporary directory.

For local moves, set `PAWCOMMANDER_TEST_MOVE_SOURCE_ROOT` and `PAWCOMMANDER_TEST_MOVE_TARGET_ROOT` to writable directories on **different filesystems**, then run `cargo test --locked actual_cross_volume_routing_counts_only_removed_sources -- --ignored`. The test creates its own disposable subdirectories, checks replacement and a nested move, and stops a later move after publication to verify that its source remains and cannot be retried automatically. It refuses two paths on the same volume. This filesystem check does not replace native GUI acceptance.

The real credential-store test is separate and explicitly opt-in:

```sh
cargo test --locked os_vault_round_trip -- --ignored
```

It creates and removes a disposable entry in the OS vault, including a key-sized payload and a Unicode passphrase. On Windows it also checks the previous stored format and preservation of an existing entry when a larger value exceeds the platform limit. Default tests use a mock vault instead.

## Before submitting

Keep generated builds, IDE state, private settings, and credentials out of commits. Review `git diff --cached` before committing. Run the full checks above; for UI changes, include a screenshot using synthetic files. Exercise affected native UI, clipboard and drag-and-drop behavior on the relevant OS with disposable files and isolated app state; compilation and shared tests do not replace native acceptance. State any untested platforms. Keep the PR description focused on the behavior and validation.

Contributions are distributed under the project's [MIT license](LICENSE).

## Package a macOS release

Install [cargo-about 0.9.3](https://github.com/EmbarkStudios/cargo-about/releases/tag/0.9.3) and Python 3, then run:

```sh
bash scripts/package-macos.sh
```

This builds for the current Mac's architecture and writes a ZIP plus `SHA256SUMS.txt` to `dist/release`. The archive includes license notices and corresponding source for MPL-licensed components. `CARGO_ABOUT_BIN` selects a cargo-about executable. `SOURCE_COMMIT` identifies the commit when building from an exported source tree. Set `PAWCOMMANDER_RELEASE_DIR` to collect assets in a separate directory.

To sign the release checksum, set `PAWCOMMANDER_RELEASE_SIGNING_KEY` to a dedicated Ed25519 key file or its public key with the private half loaded in your SSH agent. This adds `SHA256SUMS.txt.sig`. Publish the ZIP and both checksum files together. Before uploading, use `bash scripts/verify-macos-release.sh <trusted-release-key.pub> <release.zip>` with the public key already communicated to users through a trusted channel. The key fingerprint is displayed by `ssh-keygen -E sha256 -lf <trusted-release-key.pub>`.

For public releases, build from a clean, reviewed source snapshot, verify the source commit in `BUILD_INFO.txt`, inspect the archive for private paths or files, and test the extracted app. The package is ad-hoc signed and not notarized. Publish it as an asset on a versioned GitHub Release; update the README's versioned download link when releasing a new version.


## macOS update and statistics configuration

For a Sparkle-enabled build, extract the official Sparkle 2.9.4 distribution. Set `PAW_SPARKLE_DIR` to its root, `PAW_SPARKLE_FEED_URL` to the HTTPS appcast URL, and `PAW_SPARKLE_PUBLIC_KEY` to the Base64 EdDSA public key. Run `bash scripts/package-macos.sh` with these settings. The local build script also accepts `PAW_APP_BUNDLE` for building a separate test bundle. A normal local build can omit the three Sparkle variables. Version 2.9.4 preserves deployment to macOS 11. The upstream archive SHA-256 used for this integration is `ce89daf967db1e1893ed3ebd67575ed82d3902563e3191ca92aaec9164fbdef9`.

For official Apple Silicon builds, set `PAW_SPARKLE_DIR` and run `source deploy/macos-arm64.env` before building or packaging. This selects the production feed, public verification key and opt-in statistics endpoint. Keep a separate key, bundle identifier, application profile and Cargo target directory for test builds.

Use Sparkle's [publishing tools](https://sparkle-project.org/documentation/publishing/) with the matching private key to sign the final ZIP. The app verifies the feed and checks the archive signature before extraction. Include the archive signature, byte length, version, minimum system version and immutable HTTPS download URL in the appcast. Sign any external release notes. Sign the completed XML with `sign_update` and validate it with `sign_update --verify`. Publish the immutable ZIP before [replacing the signed feed](docs/WEBSITE.md#macos-updates-and-installation-statistics). Keep the private key in the signing environment. Users of earlier builds install the first Sparkle-enabled release manually. Test an update between two disposable builds with increasing versions. Cover declining the prompt, a paused operation, a queued operation, installation in a writable Applications directory, and reopening after relaunch.

To enable opt-in statistics, set `PAW_METRICS_URL` to the HTTPS heartbeat endpoint. Run `python3 scripts/usage-metrics.py --db /path/to/usage.sqlite3 serve` behind a TLS reverse proxy that exposes only `POST /metrics/v1/heartbeat`. Disable access logs for that route and apply a request limit at the proxy. Use `python3 scripts/usage-metrics.py --db /path/to/usage.sqlite3 report` to read 7-day and 30-day active installation counts and version totals. The receiver stores the last observed version and date per ID and prunes records older than 90 days on receipt. The client can report independently of Sparkle.
