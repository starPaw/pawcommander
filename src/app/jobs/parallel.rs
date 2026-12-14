//! Two transfer slots with FIFO admission. Unknown work stays exclusive.
//! Scope contains resource names only. It never contains an SSH credential,
//! a reply sender, an approval, or a runnable transfer closure.
use super::{Job, JobQueue, JobWork, Location, PawCommander, TransferKind};
use crate::app::protection::Protection;
use eframe::egui;
use std::sync::{mpsc, Arc};

mod resources;
use resources::Resources;

pub(super) struct Scope {
    resources: Resources,
    description: String,
}

impl Scope {
    pub(super) fn plan(
        sources: &[Location],
        destination: &Location,
        kind: TransferKind,
        description: &str,
    ) -> Option<Arc<Self>> {
        if sources.len() > 256 {
            return None;
        }
        let mut resources = Resources::default();
        for (path, write) in std::iter::once((destination, true)).chain(
            sources
                .iter()
                .map(|source| (source, kind == TransferKind::Move)),
        ) {
            match path {
                Location::Local(local) => resources.local(local, write)?,
                Location::Sftp { endpoint, .. } => resources.server(&endpoint.host)?,
                Location::Archive { .. } => return None,
            }
        }
        Some(Arc::new(Self {
            resources,
            description: description.into(),
        }))
    }
}

// One outstanding metadata check at most, even if a waiting job is
// removed or reordered repeatedly while a mounted volume is unresponsive.
struct Check {
    running: Arc<Scope>,
    next: Arc<Scope>,
    result: mpsc::Receiver<bool>,
    ready: Option<bool>,
}

impl Check {
    fn new(ctx: &egui::Context, running: &Arc<Scope>, next: &Arc<Scope>) -> Self {
        let (send, result) = mpsc::channel();
        let a = running.clone();
        let b = next.clone();
        let ctx = ctx.clone();
        let launched = std::thread::Builder::new()
            .name("pawcommander-check-transfer-paths".into())
            .spawn(move || {
                let _ = send.send(a.resources.independent(&b.resources));
                ctx.request_repaint();
            });
        Self {
            running: running.clone(),
            next: next.clone(),
            result,
            ready: launched.is_err().then_some(false),
        }
    }

    fn poll(&mut self) -> Option<bool> {
        if self.ready.is_none() {
            self.ready = match self.result.try_recv() {
                Ok(value) => Some(value),
                Err(mpsc::TryRecvError::Disconnected) => Some(false),
                Err(mpsc::TryRecvError::Empty) => None,
            };
        }
        self.ready
    }
}

#[derive(Default)]
pub(super) struct Parallel {
    pub(super) second: Option<Job>,
    pub(super) approvals: Protection,
    pub(super) front: Option<Arc<Scope>>,
    pub(super) back: Option<Arc<Scope>>,
    check: Option<Check>,
}

impl JobQueue {
    pub(super) fn retire_stale_check(&mut self, serial: bool) {
        let p = &mut self.parallel;
        if let Some(check) = &mut p.check
            && check.poll().is_some()
        {
            let current = p
                .front
                .as_ref()
                .is_some_and(|scope| Arc::ptr_eq(scope, &check.running));
            let next = matches!(self.pending.front().map(|job|&job.work),
                Some(JobWork::Transfer(Some(scope),..)) if Arc::ptr_eq(scope,&check.next));
            if serial || !current || !next {
                p.check = None;
            }
        }
    }

    pub(super) fn can_start_second(&mut self, ctx: &egui::Context) -> bool {
        let p = &mut self.parallel;
        if p.second.is_some() {
            return false;
        }
        let Some(running) = &p.front else {
            return false;
        };
        let Some(JobWork::Transfer(Some(next), ..)) = self.pending.front().map(|job| &job.work)
        else {
            return false;
        };
        if let Some(check) = &mut p.check {
            let Some(ready) = check.poll() else {
                return false;
            };
            if Arc::ptr_eq(&check.running, running) && Arc::ptr_eq(&check.next, next) {
                if ready {
                    p.check = None;
                }
                return ready;
            }
        }
        p.check = Some(Check::new(ctx, running, next));
        false
    }

    pub(super) fn active_pair_mut(&mut self) -> impl Iterator<Item = (&mut Job, Option<&str>)> {
        let p = &mut self.parallel;
        let paired = p.second.is_some();
        let front = p
            .front
            .as_ref()
            .filter(|_| paired)
            .map(|scope| scope.description.as_str());
        let back = p.back.as_ref().map(|scope| scope.description.as_str());
        self.current
            .iter_mut()
            .map(move |job| (job, front))
            .chain(p.second.iter_mut().map(move |job| (job, back)))
    }
}

impl PawCommander {
    // All legacy completion handling uses jobs.current, including lost worker,
    // undo and retry recovery. Expose one complete slot at a time to that code.
    pub(super) fn swap_workers(&mut self) {
        let p = &mut self.jobs.parallel;
        std::mem::swap(&mut self.jobs.current, &mut p.second);
        std::mem::swap(&mut p.front, &mut p.back);
        self.protection.swap_worker(&mut p.approvals);
    }

    pub(super) fn poll_second_transfer(&mut self) {
        if self.jobs.parallel.second.is_none() {
            return;
        }
        self.jobs.parallel.approvals.poll();
        self.swap_workers();
        self.poll_transfer();
        self.swap_workers();
        let p = &self.jobs.parallel;
        let second_dialog = p.approvals.active()
            || p.second
                .as_ref()
                .and_then(|job| job.transfer.as_ref())
                .is_some_and(|transfer| transfer.conflict.is_some());
        // Keep the displayed dialog bound to its original sender until it is
        // answered, even when another worker asks a question in the same frame.
        if second_dialog && !self.conflict_open() {
            self.swap_workers();
        }
    }
}
