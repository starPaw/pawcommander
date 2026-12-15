#[path = "src/preview/summary/build.rs"]
mod summary_build;

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        summary_build::compile();
        let updates = "src/macos_application/updates.m";
        println!("cargo:rerun-if-changed={updates}");
        println!("cargo:rerun-if-env-changed=PAW_SPARKLE_DIR");
        let mut updater = cc::Build::new();
        updater.file(updates).flag("-fobjc-arc");
        if let Some(path) = std::env::var_os("PAW_SPARKLE_DIR") {
            updater.define("PAW_HAS_SPARKLE", "1").flag("-F").flag(path);
        }
        updater.compile("paw_updates");
        let metrics = "src/macos_application/metrics.m";
        println!("cargo:rerun-if-changed={metrics}");
        cc::Build::new()
            .file(metrics)
            .flag("-fobjc-arc")
            .compile("paw_metrics");
        let status_menu = "src/app/menu_bar/status.m";
        println!("cargo:rerun-if-changed={status_menu}");
        cc::Build::new()
            .file(status_menu)
            .flag("-fobjc-arc")
            .compile("paw_menu_bar");
        println!("cargo:rustc-link-lib=framework=AppKit");
        let source = "src/native_drag/escape.m";
        println!("cargo:rerun-if-changed={source}");
        println!("cargo:rerun-if-changed=src/native_drag/finder.m");
        cc::Build::new()
            .file(source)
            .file("src/native_drag/finder.m")
            .flag("-fobjc-arc")
            .compile("paw_drag_escape");
        println!("cargo:rustc-link-lib=framework=Carbon");
        let ocr = "src/preview/ocr/macos.m";
        println!("cargo:rerun-if-changed=src/preview/pdf_annotations.h");
        println!("cargo:rerun-if-changed={ocr}");
        cc::Build::new()
            .file(ocr)
            .flag("-fobjc-arc")
            .compile("paw_ocr");
        println!("cargo:rustc-link-lib=framework=Vision");
        let builder = "src/preview/pdf_builder/macos.m";
        println!("cargo:rerun-if-changed={builder}");
        cc::Build::new()
            .file(builder)
            .flag("-fobjc-arc")
            .compile("paw_pdf_builder");
        let pdf = "src/preview/pdf/macos.m";
        println!("cargo:rerun-if-changed={pdf}");
        cc::Build::new()
            .file(pdf)
            .flag("-fobjc-arc")
            .compile("paw_pdf");
        println!("cargo:rustc-link-lib=framework=PDFKit");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
        let encoder = "src/vfs/image_exports/macos.m";
        println!("cargo:rerun-if-changed={encoder}");
        cc::Build::new()
            .file(encoder)
            .flag("-fobjc-arc")
            .compile("paw_image_exports");
        let metadata = "src/preview/metadata/macos.m";
        println!("cargo:rerun-if-changed={metadata}");
        cc::Build::new()
            .file(metadata)
            .flag("-fobjc-arc")
            .compile("paw_image_metadata");
        println!("cargo:rustc-link-lib=framework=ImageIO");
        let sharing = "src/app/sharing/macos.m";
        println!("cargo:rerun-if-changed={sharing}");
        cc::Build::new()
            .file(sharing)
            .flag("-fobjc-arc")
            .compile("paw_sharing");
        println!("cargo:rustc-link-lib=framework=AppKit");
        let app_icon = "src/macos_application/icon.m";
        println!("cargo:rerun-if-changed={app_icon}");
        cc::Build::new()
            .file(app_icon)
            .flag("-fobjc-arc")
            .compile("paw_application_icon");
        let media = "src/preview/media/macos.m";
        println!("cargo:rerun-if-changed={media}");
        cc::Build::new()
            .file(media)
            .flag("-fobjc-arc")
            .compile("paw_media");
        let smb = "src/smb/macos.m";
        println!("cargo:rerun-if-changed={smb}");
        cc::Build::new()
            .file(smb)
            .flag("-fobjc-arc")
            .compile("paw_smb");
        println!("cargo:rustc-link-lib=framework=NetFS");
        println!("cargo:rustc-link-lib=framework=Foundation");
        let volumes = "src/volumes/macos.m";
        println!("cargo:rerun-if-changed={volumes}");
        cc::Build::new()
            .file(volumes)
            .flag("-fobjc-arc")
            .compile("paw_volumes");
        println!("cargo:rustc-link-lib=framework=DiskArbitration");
        println!("cargo:rustc-link-lib=framework=IOKit");
        for framework in [
            "AVFoundation",
            "CoreMedia",
            "CoreVideo",
            "QuartzCore",
            "UniformTypeIdentifiers",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }

        // Objective-C @available checks can call __isPlatformVersionAtLeast
        // when targeting older macOS versions. Rust links with -nodefaultlibs,
        // so ask the active compiler for the runtime it would normally add.
        let runtime = cc::Build::new()
            .get_compiler()
            .to_command()
            .arg("-print-file-name=libclang_rt.osx.a")
            .output()
            .expect("locate the macOS Clang runtime");
        let path = std::path::PathBuf::from(String::from_utf8_lossy(&runtime.stdout).trim());
        assert!(
            runtime.status.success() && path.is_absolute() && path.is_file(),
            "Cannot locate libclang_rt.osx.a in the active macOS toolchain"
        );
        println!("cargo:rustc-link-arg={}", path.display());
    }
}
