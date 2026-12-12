//! Single-flight, opt-in observation. A probe may produce a proposal, never
//! submit a job. Paused and stopped monitors cannot publish late results.
use crate::operations::{Cancellation, TransferError};
use eframe::egui;
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Off,
    Watching,
    Paused,
}

struct Pending<T> {
    cancel: Cancellation,
    results: mpsc::Receiver<Result<T, TransferError>>,
}

pub(super) struct Monitor<T> {
    pending: Option<Pending<T>>,
    mode: Mode,
    interval: Duration,
    next: Option<Instant>,
}

impl<T> Drop for Monitor<T> {
    fn drop(&mut self) {
        if let Some(worker) = &self.pending {
            worker.cancel.request()
        }
    }
}

impl<T: Send + 'static> Monitor<T> {
    pub(super) fn new(interval: Duration) -> Self {
        Self {
            pending: None,
            mode: Mode::Off,
            interval,
            next: None,
        }
    }

    pub(super) fn mode(&self) -> Mode {
        self.mode
    }
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn set(&mut self, mode: Mode) {
        if let Some(worker) = &self.pending {
            worker.cancel.request()
        }
        self.mode = mode;
        self.next = (mode == Mode::Watching).then(Instant::now);
    }

    pub(super) fn due(&self, ctx: &egui::Context) -> bool {
        if self.pending.is_some() {
            return false;
        }
        let Some(next) = self.next else { return false };
        let delay = next.saturating_duration_since(Instant::now());
        if delay.is_zero() {
            return true;
        }
        ctx.request_repaint_after(delay);
        false
    }

    pub(super) fn launch(
        &mut self,
        ctx: &egui::Context,
        probe: impl FnOnce(&Cancellation) -> Result<T, TransferError> + Send + 'static,
    ) -> Result<(), TransferError> {
        if self.pending.is_some() {
            return Ok(());
        }
        let cancel = Cancellation::default();
        let observer = cancel.clone();
        let (send, results) = mpsc::channel();
        let ctx = ctx.clone();
        thread::Builder::new()
            .name("pawcommander-observer".into())
            .spawn(move || {
                let _ = send.send(probe(&observer));
                ctx.request_repaint_of(egui::ViewportId::ROOT);
            })?;
        self.next = None;
        self.pending = Some(Pending { cancel, results });
        Ok(())
    }

    pub(super) fn poll(&mut self) -> Option<Result<T, TransferError>> {
        let worker = self.pending.as_ref()?;
        let result = match worker.results.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(crate::i18n::text!("Наблюдение прервано. Повторите проверку папки.").into())
            }
            Err(mpsc::TryRecvError::Empty) => return None,
        };
        let cancelled = worker.cancel.is_requested();
        self.pending = None;
        if cancelled {
            return None;
        }
        self.next = (self.mode == Mode::Watching).then(|| Instant::now() + self.interval);
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folder_rules_drops_paused_replies_and_resumes_once() {
        let mut monitor = Monitor::<usize>::new(Duration::from_secs(30));
        assert_eq!(monitor.mode(), Mode::Off);
        let (send, results) = mpsc::channel();
        let cancel = Cancellation::default();
        monitor.set(Mode::Watching);
        monitor.pending = Some(Pending {
            results,
            cancel: cancel.clone(),
        });
        monitor.set(Mode::Paused);
        assert!(cancel.is_requested());
        send.send(Ok(13)).unwrap();
        assert!(monitor.poll().is_none() && !monitor.busy() && monitor.next.is_none());
        monitor.set(Mode::Watching);
        assert!(monitor.next.unwrap() <= Instant::now());
        let (send, results) = mpsc::channel();
        monitor.pending = Some(Pending {
            results,
            cancel: Cancellation::default(),
        });
        send.send(Ok(14)).unwrap();
        assert_eq!(monitor.poll().unwrap().unwrap(), 14);
        assert!(monitor.poll().is_none() && monitor.next.unwrap() > Instant::now());
        monitor.set(Mode::Off);
        assert!(monitor.next.is_none());
    }
}
