use crate::i18n::text;
use eframe::egui;
use objc2_foundation::MainThreadMarker;
use std::{
    cell::{Cell, OnceCell},
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn paw_metrics_available() -> bool;
    fn paw_metrics_enabled() -> bool;
    fn paw_metrics_set_enabled(enabled: bool);
    fn paw_metrics_record_use();
}

thread_local! {
    static NEXT_POLL: Cell<Option<Instant>> = const { Cell::new(None) };
    static AVAILABLE: OnceCell<bool> = const { OnceCell::new() };
}

pub(crate) fn available() -> bool {
    if cfg!(test) || MainThreadMarker::new().is_none() {
        return false;
    }
    // SAFETY: all metrics calls are confined to the AppKit thread.
    AVAILABLE.with(|slot| *slot.get_or_init(|| unsafe { paw_metrics_available() }))
}

pub(crate) fn record_use() {
    if !available() {
        return;
    }
    NEXT_POLL.with(|next| {
        let now = Instant::now();
        if next.get().is_none_or(|deadline| now >= deadline) {
            next.set(Some(now + Duration::from_secs(60)));
            // SAFETY: available verified the main thread. The request runs asynchronously.
            unsafe { paw_metrics_record_use() };
        }
    });
}

pub(crate) fn setting(ui: &mut egui::Ui) {
    if !available() {
        return;
    }
    // SAFETY: available verified the main thread.
    let mut enabled = unsafe { paw_metrics_enabled() };
    let response = ui
        .checkbox(&mut enabled, text!("Отправлять статистику использования"))
        .on_hover_text(text!(
            "Не чаще раза в сутки отправлять случайный ID установки и версию приложения."
        ));
    if response.changed() {
        // SAFETY: available verified the main thread.
        unsafe { paw_metrics_set_enabled(enabled) };
        NEXT_POLL.with(|next| next.set(None));
        if enabled {
            record_use();
        }
    }
}
