#!/usr/bin/env python3
"""Build a read-only App Intents extension inside the unsigned macOS bundle."""
import json
import os
from pathlib import Path
import platform
import plistlib
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
MODULE = "PawCommanderShortcuts"
SOURCE = ROOT / "src/macos_shortcuts/FileActions.swift"


def value(*args):
    return subprocess.check_output(args, text=True).strip()


def run(*args):
    subprocess.run(args, check=True)


def plist(path, fields):
    path.write_bytes(plistlib.dumps(fields))


def embed(bundle):
    info = plistlib.loads((bundle / "Contents/Info.plist").read_bytes())
    identifier = info["CFBundleIdentifier"] + ".shortcuts"
    plugins = bundle / "Contents/Extensions"
    plugins.mkdir(exist_ok=True)
    target = plugins / (MODULE + ".appex")
    if target.is_symlink() or plugins.is_symlink():
        raise ValueError("Unexpected symbolic link in the bundle")
    sdk = value("xcrun", "--show-sdk-path", "--sdk", "macosx")
    developer = Path(value("xcode-select", "--print-path"))
    toolchain = developer / "Toolchains/XcodeDefault.xctoolchain"
    version = plistlib.loads((developer.parent / "version.plist").read_bytes())["ProductBuildVersion"]
    triple = platform.machine() + "-apple-macosx13.0"
    with tempfile.TemporaryDirectory(prefix="shortcuts-", dir=plugins) as folder:
        work = Path(folder).resolve()
        staging = work / target.name
        contents = staging / "Contents"
        resources = contents / "Resources"
        resources.mkdir(parents=True)
        executable = contents / "MacOS" / MODULE
        executable.parent.mkdir()
        plist(contents / "Info.plist", {
            "CFBundleName": MODULE, "CFBundleIdentifier": identifier,
            "CFBundleExecutable": MODULE, "CFBundleDevelopmentRegion": "en",
            "CFBundleDisplayName": "PawCommander", "CFBundlePackageType": "XPC!",
            "CFBundleInfoDictionaryVersion": "6.0", "LSMinimumSystemVersion": "13.0",
            "CFBundleVersion": info["CFBundleVersion"],
            "CFBundleShortVersionString": info["CFBundleShortVersionString"],
            "EXAppExtensionAttributes": {"EXExtensionPointIdentifier": "com.apple.appintents-extension"},
        })
        (work / "protocols").write_text(json.dumps(["AppIntent", "AppIntentsExtension"]))
        metadata = work / "actions.swiftconstvalues"
        (work / "sources").write_text(str(SOURCE) + "\n")
        (work / "values").write_text(str(metadata) + "\n")
        # Match Xcode's macOS extension entry point. Starting at Swift main
        # skips the system bootstrap when Shortcuts launches the extension.
        run("xcrun", "swiftc", "-parse-as-library", "-application-extension", "-O",
            "-Xlinker", "-e", "-Xlinker", "_NSExtensionMain",
            "-sdk", sdk, "-target", triple, "-module-name", MODULE,
            "-Xfrontend", "-const-gather-protocols-file", "-Xfrontend", work / "protocols",
            "-Xfrontend", "-emit-const-values-path", "-Xfrontend", metadata,
            "-o", executable, SOURCE)
        run("xcrun", "appintentsmetadataprocessor", "--xcode-version", version,
            "--toolchain-dir", toolchain, "--module-name", MODULE, "--sdk-root", sdk,
            "--target-triple", triple, "--platform-family", "macOS", "--deployment-target", "13.0",
            "--output", resources, "--source-file-list", work / "sources",
            "--swift-const-vals-list", work / "values", "--force",
            "--bundle-identifier", identifier, "--binary-file", executable)
        actions = resources / "Metadata.appintents/extract.actionsdata"
        if not actions.is_file() or not actions.stat().st_size:
            raise RuntimeError("Missing Shortcuts metadata")
        for strings in SOURCE.parent.glob("*.lproj/Localizable.strings"):
            localized = resources / strings.parent.name
            localized.mkdir(exist_ok=True)
            run("plutil", "-lint", strings)
            (localized / strings.name).write_bytes(strings.read_bytes())
        entitlements = work / "shortcuts.entitlements"
        plist(entitlements, {
            "com.apple.security.app-sandbox": True,
            "com.apple.security.files.user-selected.read-only": True,
        })
        run("codesign", "--force", "--sign", "-", "--entitlements", entitlements, staging)
        run("codesign", "--verify", "--strict", staging)
        # Only replace our extension once its replacement has passed verification.
        previous = work / "previous.appex"
        if target.exists():
            target.rename(previous)
        try:
            os.rename(staging, target)
        except OSError:
            if previous.exists():
                previous.rename(target)
            raise


if __name__ == "__main__":
    embed(Path(sys.argv[1]).resolve(strict=True))
