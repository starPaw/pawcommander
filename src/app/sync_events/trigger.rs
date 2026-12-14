use crate::{
    i18n::text,
    operations::{Cancellation, TransferError},
    vfs::{sync_event::Connected, Location},
    volumes::sync_event::Disk,
};
use chrono::{Datelike, Timelike};
use serde::{Deserialize, Serialize};

pub(super) type Binding = [u8; 32];

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Side {
    Left,
    Right,
}

impl Side {
    pub(super) fn index(self) -> usize {
        match self {
            Self::Left => 0,
            Self::Right => 1,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Trigger {
    Disk(Side, Option<[u8; 16]>),
    Server(Side),
    Daily { hour: u8, minute: u8 },
}

impl Trigger {
    pub(super) fn valid(self) -> bool {
        match self {
            Self::Disk(_, Some(uuid)) => uuid != [0; 16],
            Self::Disk(_, None) => false,
            Self::Server(_) => true,
            Self::Daily { hour, minute } => hour < 24 && minute < 60,
        }
    }

    pub(super) fn compatible(self, folders: &[Location; 2]) -> bool {
        match self {
            Self::Disk(side, _) => folders[side.index()].local().is_some(),
            Self::Server(side) => matches!(&folders[side.index()], Location::Sftp { .. }),
            Self::Daily { .. } => true,
        }
    }

    pub(super) fn label(self) -> String {
        match self {
            Self::Disk(side, uuid) => {
                let title = match side {
                    Side::Left => text!("Диск слева"),
                    Side::Right => text!("Диск справа"),
                };
                if let Some(id) = uuid {
                    format!(
                        "{title} · {:02X}{:02X}{:02X}{:02X}",
                        id[0], id[1], id[2], id[3]
                    )
                } else {
                    title.into()
                }
            }
            Self::Server(side) => match side {
                Side::Left => text!("SFTP слева"),
                Side::Right => text!("SFTP справа"),
            }
            .into(),
            Self::Daily { hour, minute } => {
                format!("{} {hour:02}:{minute:02}", text!("Каждый день"))
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Config {
    pub(super) profile: Binding,
    pub(super) trigger: Trigger,
    pub(super) last_day: Option<i32>,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Signal {
    Disk(Disk),
    Server(Connected),
    Day(i32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Clock {
    day: i32,
    minute: u16,
}
impl Clock {
    pub(super) fn now() -> Self {
        let now = chrono::Local::now();
        Self {
            day: now.num_days_from_ce(),
            minute: (now.hour() * 60 + now.minute()) as u16,
        }
    }
    pub(super) fn parts(self) -> (u8, u8) {
        ((self.minute / 60) as u8, (self.minute % 60) as u8)
    }
}

#[derive(Clone)]
pub(super) struct Request {
    pub(super) trigger: Trigger,
    pub(super) folders: [Location; 2],
    pub(super) since: Clock,
}

impl Request {
    pub(super) fn check(&self, cancel: &Cancellation) -> Result<Option<Signal>, TransferError> {
        cancel.check()?;
        let signal = match self.trigger {
            Trigger::Disk(side, expected) => {
                let path = self.folders[side.index()].local().ok_or_else(stale)?;
                crate::volumes::sync_event::probe(path, expected)?.map(Signal::Disk)
            }
            Trigger::Server(side) => {
                crate::vfs::sync_event::probe(&self.folders[side.index()])?.map(Signal::Server)
            }
            Trigger::Daily { hour, minute } => {
                due(hour, minute, self.since, Clock::now()).map(Signal::Day)
            }
        };
        cancel.check()?;
        Ok(signal)
    }
}

fn due(hour: u8, minute: u8, since: Clock, now: Clock) -> Option<i32> {
    let at = u16::from(hour) * 60 + u16::from(minute);
    // No replay of older days or today's already missed time on manual start.
    ((since.day < now.day || (since.day == now.day && since.minute <= at)) && now.minute >= at)
        .then_some(now.day)
}

pub(super) fn stale() -> TransferError {
    text!("Событие устарело или профиль изменился. Проверьте настройки запуска.").into()
}

#[derive(Clone)]
pub(in crate::app) struct Guard {
    pub(super) request: Request,
    pub(super) signal: Signal,
}
impl Guard {
    pub(in crate::app) fn verify(&self, cancel: &Cancellation) -> Result<(), TransferError> {
        if self.request.check(cancel)?.as_ref() != Some(&self.signal) {
            return Err(stale());
        }
        Ok(())
    }
}

/// Acknowledgement consumes the current edge, including a declined proposal.
/// A failed observation is not evidence that the volume was detached.
#[derive(Default)]
pub(super) struct Edges {
    seen: Option<Signal>,
    offer: Option<Signal>,
}

impl Edges {
    pub(super) fn observe(&mut self, signal: Option<Signal>, config: &mut Config) -> bool {
        if self.seen == signal {
            return false;
        }
        self.seen = signal.clone();
        self.offer = None;
        if let Some(Signal::Day(day)) = &signal {
            if config.last_day.is_some_and(|last| last >= *day) {
                return false;
            }
            config.last_day = Some(*day);
        }
        self.offer = signal;
        self.offer.is_some()
    }
    pub(super) fn dismiss(&mut self) -> Option<Signal> {
        self.offer.take()
    }

    /// Hide an unverified proposal, but offer it on the next successful
    /// observation. A failure must never rearm an acknowledged event.
    pub(super) fn probe_failed(&mut self) {
        if self.offer.take().is_some() {
            self.seen = None;
        }
    }

    pub(super) fn pending(&self) -> bool {
        self.offer.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn c(day: i32, minute: u16) -> Clock {
        Clock { day, minute }
    }
    fn daily() -> Config {
        Config {
            profile: [1; 32],
            trigger: Trigger::Daily {
                hour: 8,
                minute: 15,
            },
            last_day: None,
        }
    }
    #[test]
    fn daily_skips_stale_time_and_fires_once_after_sleep() {
        assert_eq!(due(8, 15, c(3, 498), c(3, 512)), None);
        assert_eq!(due(8, 15, c(3, 495), c(3, 495)), Some(3));
        assert_eq!(due(8, 15, c(3, 300), c(3, 494)), None);
        assert_eq!(due(8, 15, c(3, 300), c(3, 665)), Some(3));
        assert_eq!(due(8, 15, c(3, 600), c(5, 515)), Some(5));
        assert_eq!(due(8, 15, c(3, 600), c(5, 440)), None);
    }
    #[test]
    fn dismissal_restart_and_repeated_local_hour_do_not_repeat_daily_event() {
        let mut config = daily();
        let mut edges = Edges::default();
        assert!(edges.observe(Some(Signal::Day(7)), &mut config));
        assert!(edges.dismiss().is_some());
        assert!(!edges.observe(Some(Signal::Day(7)), &mut config));
        assert!(!edges.observe(None, &mut config));
        assert!(!edges.observe(Some(Signal::Day(7)), &mut config));
        let mut restarted = Edges::default();
        assert!(!restarted.observe(Some(Signal::Day(7)), &mut config));
        assert!(!restarted.observe(Some(Signal::Day(6)), &mut config));
        assert!(restarted.observe(Some(Signal::Day(8)), &mut config));
    }
    #[test]
    fn unsound_trigger_settings_are_not_armed() {
        assert!(!Trigger::Disk(Side::Right, None).valid());
        assert!(!Trigger::Disk(Side::Right, Some([0; 16])).valid());
        assert!(!Trigger::Daily {
            hour: 24,
            minute: 0
        }
        .valid());
        assert!(!Trigger::Daily {
            hour: 0,
            minute: 60
        }
        .valid());
        assert!(Trigger::Daily { hour: 0, minute: 0 }.valid());
    }

    #[test]
    fn server_or_disk_reattachment_is_an_edge_but_repeated_polls_are_not() {
        let mut config = Config {
            profile: [9; 32],
            trigger: Trigger::Disk(Side::Left, Some([42; 16])),
            last_day: None,
        };
        let signal = || Some(Signal::Disk(Disk::fixture(1)));
        let mut edges = Edges::default();
        assert!(edges.observe(signal(), &mut config));
        assert!(!edges.observe(signal(), &mut config));
        assert!(edges.pending());
        assert!(edges.dismiss().is_some());
        assert!(!edges.observe(signal(), &mut config));
        assert!(!edges.observe(None, &mut config));
        assert!(edges.observe(signal(), &mut config));
        assert!(edges.observe(Some(Signal::Disk(Disk::fixture(2))), &mut config));
        assert!(edges.dismiss().is_some());
    }

    #[test]
    fn guards_stop_before_access_when_cancelled_or_stale() {
        let cancel = Cancellation::default();
        let pair = [
            Location::Local("/synthetic/left".into()),
            Location::Local("/synthetic/right".into()),
        ];
        let request = Request {
            trigger: Trigger::Daily { hour: 0, minute: 0 },
            folders: pair.clone(),
            since: c(2, 0),
        };
        let guard = Guard {
            request,
            signal: Signal::Day(-1),
        };
        assert!(guard.verify(&cancel).is_err());
        let request = Request {
            trigger: Trigger::Disk(Side::Left, Some([42; 16])),
            folders: pair,
            since: c(2, 0),
        };
        let guard = Guard {
            request,
            signal: Signal::Disk(Disk::fixture(2)),
        };
        cancel.request();
        assert!(matches!(
            guard.verify(&cancel),
            Err(TransferError::Cancelled)
        ));
    }

    #[test]
    fn saved_events_hold_no_path_or_password() {
        let event = Config {
            profile: [8; 32],
            trigger: Trigger::Server(Side::Right),
            last_day: None,
        };
        let saved = serde_json::to_value(event).unwrap();
        let fields = saved.as_object().unwrap();
        assert_eq!(fields.len(), 3);
        assert!(
            fields.contains_key("profile")
                && fields.contains_key("trigger")
                && fields.contains_key("last_day")
        );
        assert_eq!(fields["profile"].as_array().unwrap().len(), 32);
        let restored: Config = serde_json::from_value(saved).unwrap();
        assert!(event == restored);
    }
}
