use eframe::egui;
use objc2_foundation::MainThreadMarker;
use std::cell::OnceCell;

unsafe extern "C" {
    fn paw_updates_start() -> bool;
    fn paw_updates_check();
    fn paw_updates_pending() -> bool;
    fn paw_updates_installing() -> bool;
    fn paw_updates_install();
}

thread_local! {
    static AVAILABLE: OnceCell<bool> = const { OnceCell::new() };
}

pub(crate) fn available() -> bool {
    if cfg!(test) || MainThreadMarker::new().is_none() {
        return false;
    }
    // SAFETY: Sparkle is initialized once on the AppKit thread.
    AVAILABLE.with(|slot| *slot.get_or_init(|| unsafe { paw_updates_start() }))
}

pub(crate) fn check() {
    if available() {
        // SAFETY: available verified the main thread and initialized the controller.
        unsafe { paw_updates_check() };
    }
}

pub(crate) fn pending() -> bool {
    // SAFETY: available verifies the main thread.
    available() && unsafe { paw_updates_pending() }
}

pub(crate) fn installing() -> bool {
    // SAFETY: available verifies the main thread.
    available() && unsafe { paw_updates_installing() }
}

pub(crate) fn install() {
    if available() {
        // SAFETY: the saved Sparkle continuation is consumed on the AppKit thread.
        unsafe { paw_updates_install() };
    }
}

pub(crate) fn poll_again(ctx: &egui::Context) {
    // A native update dialog can finish while the egui window is hidden.
    ctx.request_repaint_after(std::time::Duration::from_secs(1));
}
