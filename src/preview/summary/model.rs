use super::{
    pipeline::{check, Issue, Model, CHUNK_BYTES},
    Cancellation,
};
use crate::preview::helper::{read_message, write_message, Process};
use serde::{Deserialize, Serialize};
use std::{io, time::Duration};

pub(crate) const WORKER_ARG: &str = "--paw-local-summary-worker";

#[cfg(paw_summary_swift)]
unsafe extern "C" {
    fn paw_local_summary() -> i32;
}

pub(crate) fn run() -> i32 {
    #[cfg(paw_summary_swift)]
    {
        // SAFETY: this is the dedicated process entry point. The Swift worker
        // owns stdin/stdout and its own event loop, with no GUI or Rust callbacks.
        unsafe { paw_local_summary() }
    }
    #[cfg(not(paw_summary_swift))]
    {
        i32::from(
            write_message(
                &mut io::stdout().lock(),
                &Reply {
                    state: State::Missing,
                    text: None,
                },
            )
            .is_err(),
        )
    }
}

#[derive(Serialize)]
struct Request<'a> {
    source: &'a str,
    #[serde(rename = "finalPass")]
    final_pass: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Ready,
    Result,
    Missing,
    System,
    Device,
    Disabled,
    NotReady,
    Language,
    Context,
    Declined,
    Failed,
}

#[derive(Serialize, Deserialize)]
struct Reply {
    state: State,
    text: Option<String>,
}

impl Reply {
    fn resolve(self, opening: bool) -> Result<String, Issue> {
        match self.state {
            State::Ready if opening && self.text.is_none() => Ok(String::new()),
            State::Result if !opening => self
                .text
                .filter(|s| !s.trim().is_empty() && s.len() <= 8192)
                .ok_or(Issue::Failed),
            State::Missing => Err(Issue::Missing),
            State::System => Err(Issue::System),
            State::Device => Err(Issue::Device),
            State::Disabled => Err(Issue::Disabled),
            State::NotReady => Err(Issue::NotReady),
            State::Language => Err(Issue::Language),
            State::Context => Err(Issue::Context),
            State::Declined => Err(Issue::Declined),
            _ => Err(Issue::Failed),
        }
    }
}

fn failure(error: io::Error, cancel: &Cancellation) -> Issue {
    if cancel.is_requested() {
        Issue::Cancelled
    } else if error.kind() == io::ErrorKind::TimedOut {
        Issue::Timeout
    } else {
        Issue::Failed
    }
}

pub(super) struct OnDevice(Process);

impl OnDevice {
    pub(super) fn open(cancel: &Cancellation) -> Result<Self, Issue> {
        check(cancel)?;
        let mut process = Process::launch(WORKER_ARG).map_err(|e| failure(e, cancel))?;
        let (_, mut output) = process.pipes(Duration::from_secs(20), cancel);
        let reply: Reply = read_message(&mut output).map_err(|e| failure(e, cancel))?;
        reply.resolve(true)?;
        Ok(Self(process))
    }
}

impl Model for OnDevice {
    fn summarize(
        &mut self,
        source: &str,
        final_pass: bool,
        cancel: &Cancellation,
    ) -> Result<String, Issue> {
        check(cancel)?;
        if source.is_empty() || source.len() > CHUNK_BYTES {
            return Err(Issue::Context);
        }
        let (mut input, mut output) = self.0.pipes(Duration::from_secs(90), cancel);
        let request = Request { source, final_pass };
        write_message(&mut input, &request).map_err(|e| failure(e, cancel))?;
        let reply: Reply = read_message(&mut output).map_err(|e| failure(e, cancel))?;
        check(cancel)?;
        reply.resolve(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_models_and_bad_handshakes_are_distinct_from_results() {
        for (state, expected) in [
            ("missing", Issue::Missing),
            ("not_ready", Issue::NotReady),
            ("device", Issue::Device),
            ("system", Issue::System),
            ("disabled", Issue::Disabled),
            ("language", Issue::Language),
            ("context", Issue::Context),
            ("declined", Issue::Declined),
            ("failed", Issue::Failed),
        ] {
            let reply: Reply = serde_json::from_value(serde_json::json!({"state":state})).unwrap();
            assert_eq!(reply.resolve(true), Err(expected));
        }
        let ready = || Reply {
            state: State::Ready,
            text: None,
        };
        assert_eq!(ready().resolve(true), Ok(String::new()));
        assert_eq!(ready().resolve(false), Err(Issue::Failed));
        let result = |text: &str| Reply {
            state: State::Result,
            text: Some(text.into()),
        };
        assert_eq!(result("ok").resolve(true), Err(Issue::Failed));
        assert_eq!(result("ok").resolve(false), Ok("ok".into()));
        assert_eq!(result("  ").resolve(false), Err(Issue::Failed));
        assert_eq!(result(&"x".repeat(8193)).resolve(false), Err(Issue::Failed));
    }
}
