//! The per-consumer adoption state machine.
//!
//! For each (consumer, version) pair:
//!
//! ```text
//!  PENDING ─► DELIVERED ─► APPLIED ─► CONFIRMED
//!     │           │           └────► FAILED
//!     │           ├──► REJECTED
//!     │           └──► FAILED
//!     └─ (any reported state may arrive first: earlier reports can be lost)
//! ```
//!
//! Reports are idempotent (the same state twice is a duplicate) and monotone (a report that would
//! move the pair backwards, or out of a terminal state, is ignored). PENDING is never reported: it is
//! the server's view of a desired version the consumer has not acknowledged yet.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AdoptionState {
    Pending,
    Delivered,
    Applied,
    Confirmed,
    Rejected,
    Failed,
}

impl AdoptionState {
    pub const ALL: [AdoptionState; 6] = [
        AdoptionState::Pending,
        AdoptionState::Delivered,
        AdoptionState::Applied,
        AdoptionState::Confirmed,
        AdoptionState::Rejected,
        AdoptionState::Failed,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AdoptionState::Pending => "pending",
            AdoptionState::Delivered => "delivered",
            AdoptionState::Applied => "applied",
            AdoptionState::Confirmed => "confirmed",
            AdoptionState::Rejected => "rejected",
            AdoptionState::Failed => "failed",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, AdoptionState::Confirmed | AdoptionState::Rejected | AdoptionState::Failed)
    }

    /// The consumer runs this version (it reached APPLIED and did not fail afterwards).
    pub fn is_running(self) -> bool {
        matches!(self, AdoptionState::Applied | AdoptionState::Confirmed)
    }
}

impl fmt::Display for AdoptionState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AdoptionState {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        AdoptionState::ALL.into_iter().find(|a| a.as_str() == s).ok_or_else(|| format!("unknown adoption state `{s}`"))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The state moved forward.
    Recorded,
    /// The same state was already recorded.
    Duplicate,
    /// The report would move the state backwards or out of a terminal state.
    Ignored,
}

/// Apply a reported state to the current one.
pub fn transition(current: AdoptionState, reported: AdoptionState) -> Outcome {
    use AdoptionState::*;
    if current == reported {
        return Outcome::Duplicate;
    }
    let allowed = match current {
        Pending => reported != Pending,
        Delivered => matches!(reported, Applied | Confirmed | Rejected | Failed),
        Applied => matches!(reported, Confirmed | Failed),
        Confirmed | Rejected | Failed => false,
    };
    if allowed { Outcome::Recorded } else { Outcome::Ignored }
}

#[cfg(test)]
mod tests {
    use super::AdoptionState::*;
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn table() {
        assert_eq!(transition(Pending, Delivered), Outcome::Recorded);
        assert_eq!(transition(Delivered, Applied), Outcome::Recorded);
        assert_eq!(transition(Applied, Confirmed), Outcome::Recorded);
        assert_eq!(transition(Applied, Failed), Outcome::Recorded);
        assert_eq!(transition(Delivered, Rejected), Outcome::Recorded);
        assert_eq!(transition(Applied, Applied), Outcome::Duplicate);
        assert_eq!(transition(Applied, Delivered), Outcome::Ignored);
        assert_eq!(transition(Applied, Rejected), Outcome::Ignored);
        assert_eq!(transition(Confirmed, Failed), Outcome::Ignored);
        assert_eq!(transition(Rejected, Applied), Outcome::Ignored);
        assert_eq!(transition(Pending, Pending), Outcome::Duplicate);
        assert_eq!("applied".parse::<AdoptionState>(), Ok(Applied));
        assert!("bogus".parse::<AdoptionState>().is_err());
    }

    fn reported() -> impl Strategy<Value = AdoptionState> {
        prop::sample::select(vec![Delivered, Applied, Confirmed, Rejected, Failed])
    }

    proptest! {
        /// Whatever order, duplication or loss reports suffer, the state never leaves a terminal
        /// state, and replaying the same sequence twice changes nothing the second time.
        #[test]
        fn monotone_and_idempotent(reports in prop::collection::vec(reported(), 0..20)) {
            let run = |start: AdoptionState| reports.iter().fold(start, |s, r| {
                if transition(s, *r) == Outcome::Recorded { *r } else { s }
            });
            let once = run(Pending);
            prop_assert_eq!(run(once), once);
            let mut s = Pending;
            for r in &reports {
                let before = s;
                if transition(s, *r) == Outcome::Recorded { s = *r; }
                if before.is_terminal() { prop_assert_eq!(s, before); }
            }
        }
    }
}
