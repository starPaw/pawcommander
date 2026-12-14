//! One FIFO worker owns preparation and asynchronous cleanup. A queued
//! closure can be dropped on the UI thread, so Drop never touches the disk.
use super::{invalid, journal, Manifest, Offer, Progress, Receipt, Request, TransferError};
use crate::operations::{Cancellation, TransferLimits};
use eframe::egui;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    mpsc, Arc,
};
use std::time::Duration;

#[derive(Default)]
struct Activity {
    count: AtomicUsize,
    warning: AtomicBool,
}

#[derive(Default)]
pub(crate) struct Service {
    worker: Option<Dispatch>,
    activity: Arc<Activity>,
}

type Work = Box<dyn FnOnce() + Send + 'static>;

#[derive(Clone)]
pub(super) struct Dispatch {
    sender: mpsc::Sender<Work>,
    activity: Arc<Activity>,
    ctx: egui::Context,
}

struct Running(Arc<Activity>, egui::Context);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.count.fetch_sub(1, Ordering::AcqRel);
        self.1.request_repaint();
    }
}

impl Dispatch {
    fn submit(&self, task: impl FnOnce() + Send + 'static) -> bool {
        self.activity.count.fetch_add(1, Ordering::AcqRel);
        let running = Running(self.activity.clone(), self.ctx.clone());
        self.sender
            .send(Box::new(move || {
                let _running = running;
                task();
            }))
            .is_ok()
    }

    pub(super) fn cleanup(&self, record: journal::Record, retain: bool) {
        let activity = self.activity.clone();
        if !self.submit(move || {
            if !retain && record.remove().is_err() {
                activity.warning.store(true, Ordering::Release);
            }
        }) {
            self.activity.warning.store(true, Ordering::Release);
        }
    }
}

impl Service {
    fn dispatch(&mut self, ctx: &egui::Context) -> Result<Dispatch, TransferError> {
        if let Some(worker) = &self.worker {
            return Ok(worker.clone());
        }
        let (sender, commands) = mpsc::channel::<Work>();
        std::thread::Builder::new()
            .name("pawcommander-save-queue".into())
            .spawn(move || {
                for command in commands {
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(command));
                }
            })
            .map_err(|_| invalid())?;
        let worker = Dispatch {
            sender,
            activity: self.activity.clone(),
            ctx: ctx.clone(),
        };
        self.worker = Some(worker.clone());
        Ok(worker)
    }

    pub(crate) fn busy(&self) -> bool {
        self.activity.count.load(Ordering::Acquire) > 0
    }
    pub(crate) fn warning(&self) -> bool {
        self.activity.warning.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn capture(
        &mut self,
        ctx: &egui::Context,
        root: PathBuf,
        request: Request,
        limits: &TransferLimits,
    ) -> Result<Ticket, TransferError> {
        if request.sources.len() > super::MAX_ROOTS
            || self.activity.count.load(Ordering::Acquire) >= 128
        {
            return Err(super::unsupported());
        }
        let worker = self.dispatch(ctx)?;
        let cleanup = worker.clone();
        let defer = Deferral::default();
        let ready = defer.clone();
        let (mut progress, view) = Progress::tracked_transfer();
        view.set_transfer_limits(limits);
        let abort = Abort(progress.cancellation());
        let (send, reply) = mpsc::channel();
        if !worker.submit(move || {
            let result = (|| {
                progress.checkpoint()?;
                let manifest = Manifest::build(request, &mut progress)?;
                progress.checkpoint()?;
                let record = journal::write(&root, manifest)?;
                let mut receipt = Receipt::new(record, cleanup, false);
                receipt.defer = Some(ready.clone());
                ready.0.store(1, Ordering::Release);
                Ok(receipt)
            })();
            let _ = send.send(result);
        }) {
            return Err(invalid());
        }
        Ok(Ticket(Source::Capture {
            reply,
            abort,
            defer,
        }))
    }

    pub(crate) fn restore(
        &mut self,
        ctx: &egui::Context,
        offer: Offer,
    ) -> Result<Ticket, TransferError> {
        Ok(Ticket(Source::Restore(
            Box::new(offer),
            self.dispatch(ctx)?,
        )))
    }
}

struct Abort(Cancellation);
impl Drop for Abort {
    fn drop(&mut self) {
        self.0.request();
    }
}

enum Source {
    Capture {
        reply: mpsc::Receiver<Result<Receipt, TransferError>>,
        abort: Abort,
        defer: Deferral,
    },
    Restore(Box<Offer>, Dispatch),
}

// Set only after the manifest and the containing directory have been synced.
// A deferral is available only while the UI still owns the pending closure.
#[derive(Clone, Default)]
pub(crate) struct Deferral(Arc<AtomicU8>);
impl Deferral {
    pub(crate) fn ready(&self) -> bool {
        self.0.load(Ordering::Acquire) == 1
    }
    pub(crate) fn defer(&self) -> bool {
        self.0
            .compare_exchange(1, 2, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub(super) fn retained(&self) -> bool {
        self.0.load(Ordering::Acquire) == 2
    }
}

pub(crate) struct Ticket(Source);
impl Ticket {
    pub(crate) fn deferral(&self) -> Option<Deferral> {
        match &self.0 {
            Source::Capture { defer, .. } => Some(defer.clone()),
            Source::Restore(..) => None,
        }
    }

    pub(in crate::vfs) fn open(self, progress: &mut Progress) -> Result<Receipt, TransferError> {
        match self.0 {
            Source::Capture { reply, abort, .. } => {
                let _abort = abort;
                loop {
                    progress.checkpoint()?;
                    match reply.recv_timeout(Duration::from_millis(40)) {
                        Ok(value) => return value,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return Err(invalid()),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
            }
            Source::Restore(offer, worker) => {
                Ok(Receipt::new(journal::reopen(&offer)?, worker, true))
            }
        }
    }
}
