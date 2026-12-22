# Install PawCommander on macOS

PawCommander 0.7.0 Preview targets Apple Silicon (M-series Macs) running macOS 11 or later. On 0.5.0, 0.6.0 or 0.6.1, choose **PawCommander → Check for Updates…** and follow the prompts. For a first installation or an upgrade from 0.4.0 or earlier, use the manual steps below.

1. Download `PawCommander-0.7.0-macOS-arm64.zip`, `SHA256SUMS.txt` and `SHA256SUMS.txt.sig` into the same folder. [Verify the download](#verify-the-download) before opening the ZIP. [Official release](https://github.com/starPaw/pawcommander/releases/tag/v0.7.0)
2. Double-click the ZIP to extract it.
3. If PawCommander is running, let all file operations finish and press `Cmd+Q` to quit.
4. Drag **PawCommander.app** into **Applications**, replace the old copy if prompted, then open the installed app. Your settings and saved connections carry over from earlier public previews.

Rust, Cargo, Homebrew, and Xcode are not required to run this build. `locate` and Zed are optional tools for indexed search and editor integration.

## First launch

The app has a local ad-hoc signature, without an Apple Developer ID certificate or notarization. macOS may block its first launch because the developer cannot be verified.

If you trust the official download, first attempt to open the app, then choose **System Settings → Privacy & Security → Open Anyway** and confirm **Open**. This creates an exception for this app. See [Apple's guide](https://support.apple.com/en-us/102445). If macOS reports detected malware or a damaged app, do not bypass that warning; check the download and report the problem.

## Verify the download

PawCommander signs the checksum with an Ed25519 release key. Its SHA-256 fingerprint is `SHA256:YT6I9NljjE+IWKMBYtYyN9eNC9mtUDjgJyqSPeFSONc`. Authenticate the key using a previously trusted fingerprint or the project's Git signing identity. For example, if you already trust the Git signer of `v0.6.1`, run `git verify-tag v0.7.0` in a project checkout and confirm the same signer. The signed tag contains both the release key and the verification script.

From that trusted checkout, verify the original ZIP beside its two checksum files. Adjust the download path to match your Mac.

```sh
git show v0.7.0:docs/keys/macos-release-ed25519.pub > macos-release-ed25519.pub
git show v0.7.0:scripts/verify-macos-release.sh > verify-release.sh
ssh-keygen -E sha256 -lf macos-release-ed25519.pub
bash verify-release.sh macos-release-ed25519.pub ~/Downloads/PawCommander-0.7.0-macOS-arm64.zip
```

Proceed after `Verified release archive` appears. This authenticates the package with the PawCommander release key. macOS evaluates the app's code signature and notarization separately on launch.

The ZIP contains the app, this guide, release notes, the MIT license, third-party license notices, corresponding source for MPL-licensed components, and a build manifest identifying the source commit.

## Updates

PawCommander checks for new versions in the background. Choose **PawCommander → Check for Updates…** to check immediately. Sparkle verifies the signed update feed and the downloaded archive with a dedicated update key.

Choose **Remind Me Later** to keep working or **Install Update** to download the new version. When the download is ready, choose **Install and Relaunch**. PawCommander waits for active and queued file operations to finish before restarting. Resume paused transfers and resolve any file conflicts to let the queue finish.

If an update is interrupted, open the copy in **Applications** and check for updates again. If the app won't open, download and verify the ZIP from the [Releases page](https://github.com/starPaw/pawcommander/releases) and follow the manual installation steps above.

The update server counts successful Sparkle checks, including manual checks, even when usage statistics are off. It converts the source IP to a keyed label and keeps daily counts by label and app version for 30 days. These counts contain no raw IP addresses or installation IDs.

## Optional usage statistics

**Settings → General → Share usage statistics** is off by default. When you opt in, PawCommander sends a random installation ID and the app version at most once every 24 hours while you use the app. The server stores the last reported version and date for each ID to count active installations over 7 and 30 days. Turning the option off stops reports and removes the local ID. Update checks work independently.

## Terminal updates and backups

With a version that provides `update-macos` in `--help`, use the installed command to verify and replace the app. Keep the ZIP, `SHA256SUMS.txt` and `SHA256SUMS.txt.sig` together. Use the public key you verified in the previous section. For example, with PawCommander installed in Applications, run this in Terminal after quitting the app.

```sh
app=/Applications/PawCommander.app
"$app/Contents/MacOS/pawcommander" update-macos "$app" \
  /path/to/PawCommander-VERSION-macOS-arm64.zip /path/to/trusted-release-key.pub
```

The command accepts a newer version for your architecture and checks its macOS requirement. It prepares the signed app and a copy of the previous installation in private folders before swapping the app bundles. Use a writable local volume that supports atomic swaps, such as APFS. Use the signed ZIP and manual installation above when your installed version predates the update command.

Save the printed backup path. If the command is interrupted, check the installed version in Finder using **Get Info**. The installation path contains a complete app before and after the swap. After quitting the app, restore from the saved path. Run the command from the backup so recovery also works when the new app cannot launch. If the backup predates the command, use a separate trusted copy with `restore-macos` in `--help`.

```sh
app=/Applications/PawCommander.app
backup=/Applications/.pawcommander-previous-EXAMPLE/PawCommander.app
"$backup/Contents/MacOS/pawcommander" restore-macos "$app" "$backup"
```

Keep the backup in the original installation folder until you have checked that the updated app opens. The same restore command also works if the installed app has been removed. If another item appears at the missing app's path during recovery, restore stops and preserves that item. The backup remains available for another attempt. A forcibly stopped command may leave a private `.pawcommander-update-*` working folder beside the app. After confirming the installed version and backup, you can remove that folder.
