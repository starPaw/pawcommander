//! Build the on-device Swift entry point only with an SDK that ships it.
//! The application retains the older macOS deployment floor via weak linking.
use std::{path::PathBuf, process::Command};

fn tool(args: &[&str]) -> Option<PathBuf> {
    let output = Command::new("xcrun").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| PathBuf::from(String::from_utf8_lossy(&output.stdout).trim()))
}

pub(super) fn compile() {
    const SOURCE: &str = "src/preview/summary/provider.swift";
    println!("cargo:rerun-if-changed={SOURCE}");
    println!("cargo:rerun-if-env-changed=DEVELOPER_DIR");
    println!("cargo:rerun-if-env-changed=SDKROOT");
    println!("cargo:rustc-check-cfg=cfg(paw_summary_swift)");
    let Some(sdk) = tool(&["--sdk", "macosx", "--show-sdk-path"]) else {
        return;
    };
    if !sdk
        .join("System/Library/Frameworks/FoundationModels.framework")
        .is_dir()
    {
        return;
    }
    let Some(swift) = tool(&["--find", "swiftc"]) else {
        return;
    };
    let Some(toolchain) = swift.parent().and_then(|path| path.parent()) else {
        return;
    };
    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86_64") => "x86_64",
        _ => return,
    };
    let output = PathBuf::from(std::env::var_os("OUT_DIR").expect("Cargo output directory"));
    let status = Command::new(&swift)
        .args([
            "-parse-as-library",
            "-emit-library",
            "-static",
            "-module-name",
            "PawSummary",
            "-j1",
            "-num-threads",
            "1",
            "-target",
        ])
        .arg(format!("{arch}-apple-macosx11.0"))
        .arg("-sdk")
        .arg(&sdk)
        .arg("-module-cache-path")
        .arg(output.join("swift-cache"))
        .arg(SOURCE)
        .arg("-o")
        .arg(output.join("libpaw_summary.a"))
        .status()
        .expect("launch Swift compiler");
    assert!(
        status.success(),
        "Could not build the on-device summary worker"
    );
    println!("cargo:rustc-link-search=native={}", output.display());
    println!(
        "cargo:rustc-link-search=native={}",
        toolchain.join("lib/swift/macosx").display()
    );
    println!("cargo:rustc-link-search=native=/usr/lib/swift");
    println!("cargo:rustc-link-lib=static=paw_summary");
    println!("cargo:rustc-link-arg=-Wl,-rpath,/usr/lib/swift");
    println!("cargo:rustc-cfg=paw_summary_swift");
}
