//! Progressive delivery (ADR-008): which instances get the new version, and what a rollout does
//! next. Pure functions of stored state, so the server can recompute them at any time.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

/// Percentages are in basis points: 10,000 is everyone.
pub const ALL: u32 = 10_000;

/// The instance's position in a rollout, `0..ALL`. Salted by the rollout, so each rollout picks a
/// different first set.
pub fn bucket(rollout_id: i64, instance_id: &str) -> u32 {
    let mut h = Sha256::new();
    h.update(rollout_id.to_be_bytes());
    h.update(instance_id.as_bytes());
    let d = h.finalize();
    (u64::from_be_bytes(d[..8].try_into().expect("8 bytes")) % u64::from(ALL)) as u32
}

/// All `key=value` pairs of the selector are among the labels. An empty selector matches everything.
pub fn matches(selector: &BTreeMap<String, String>, labels: &BTreeMap<String, String>) -> bool {
    selector.iter().all(|(k, v)| labels.get(k) == Some(v))
}

/// Should this instance run the new version at `percent` (in percent, 0..=100)?
pub fn selected(rollout_id: i64, instance_id: &str, percent: u32, eligible: bool) -> bool {
    eligible && bucket(rollout_id, instance_id) < percent.min(100) * 100
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnFailure {
    Pause,
    Rollback,
}

/// How a rollout proceeds. Validated by [`Policy::check`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    /// Percentages, rising, ending at 100.
    pub steps: Vec<u32>,
    /// Seconds a step must last before it advances by itself.
    pub hold_seconds: u64,
    /// Failed or rejected share of the targeted instances above which the step is unhealthy.
    pub max_failure_ratio: f64,
    /// Confirmations a step needs before it advances by itself.
    pub min_confirmed: u32,
    pub on_failure: OnFailure,
}

impl Policy {
    pub fn check(&self) -> Result<(), String> {
        if self.steps.is_empty() || self.steps.len() > 20 {
            return Err("steps: 1 to 20 percentages".into());
        }
        if self.steps.windows(2).any(|w| w[0] >= w[1]) || self.steps[0] == 0 {
            return Err("steps must rise and start above 0".into());
        }
        if self.steps.last() != Some(&100) {
            return Err("the last step must be 100".into());
        }
        if !(0.0..=1.0).contains(&self.max_failure_ratio) {
            return Err("max_failure_ratio must be between 0 and 1".into());
        }
        if self.hold_seconds > 30 * 24 * 3600 {
            return Err("hold_seconds: at most 30 days".into());
        }
        Ok(())
    }
}

/// The instances that should run the new version now, and how they are doing with it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    /// Active instances selected at the current percentage.
    pub targeted: u32,
    pub confirmed: u32,
    /// Rejected or failed.
    pub failed: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Keep going as is.
    Wait,
    /// Move to the next step.
    Advance,
    /// The last step is healthy: the new version becomes the head.
    Complete,
    /// Unhealthy: stop where it is.
    Pause,
    /// Unhealthy: return everyone to the baseline.
    Rollback,
}

impl Health {
    pub fn unhealthy(&self, p: &Policy) -> bool {
        self.failed >= 1 && f64::from(self.failed) > p.max_failure_ratio * f64::from(self.targeted.max(1))
    }

    pub fn healthy(&self, p: &Policy) -> bool {
        !self.unhealthy(p) && (self.targeted == 0 || self.confirmed >= p.min_confirmed.min(self.targeted))
    }
}

/// What a running rollout does next, at step `step` (an index into `p.steps`) which started
/// `held` seconds ago.
pub fn decide(p: &Policy, step: usize, held: u64, h: Health) -> Decision {
    if h.unhealthy(p) {
        return match p.on_failure {
            OnFailure::Pause => Decision::Pause,
            OnFailure::Rollback => Decision::Rollback,
        };
    }
    if held < p.hold_seconds || !h.healthy(p) {
        return Decision::Wait;
    }
    if step + 1 >= p.steps.len() { Decision::Complete } else { Decision::Advance }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn policy() -> Policy {
        Policy { steps: vec![10, 50, 100], hold_seconds: 60, max_failure_ratio: 0.1, min_confirmed: 2, on_failure: OnFailure::Rollback }
    }

    fn labels(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn buckets_are_stable_salted_and_spread() {
        assert_eq!(bucket(7, "web-1"), bucket(7, "web-1"));
        let ids: Vec<String> = (0..10_000).map(|i| format!("i-{i}")).collect();
        let differ = ids.iter().filter(|i| bucket(1, i) != bucket(2, i)).count();
        assert!(differ > 9_900, "another rollout, another order");
        // About a tenth of a large fleet at 10%.
        let at10 = ids.iter().filter(|i| selected(3, i, 10, true)).count();
        assert!((900..=1_100).contains(&at10), "{at10}");
        assert!(ids.iter().all(|i| selected(3, i, 100, true)));
        assert!(!ids.iter().any(|i| selected(3, i, 0, true) || selected(3, i, 100, false)));
    }

    #[test]
    fn selectors_need_every_pair() {
        let l = labels(&[("region", "eu"), ("tier", "web")]);
        assert!(matches(&labels(&[]), &l));
        assert!(matches(&labels(&[("region", "eu")]), &l));
        assert!(!matches(&labels(&[("region", "eu"), ("tier", "db")]), &l));
        assert!(!matches(&labels(&[("zone", "a")]), &l));
    }

    #[test]
    fn policies_are_checked() {
        assert!(policy().check().is_ok());
        for steps in [vec![], vec![50], vec![0, 100], vec![50, 50, 100], vec![60, 40, 100]] {
            assert!(Policy { steps, ..policy() }.check().is_err());
        }
        assert!(Policy { max_failure_ratio: 1.5, ..policy() }.check().is_err());
    }

    #[test]
    fn decisions() {
        let p = policy();
        let h = |targeted, confirmed, failed| Health { targeted, confirmed, failed };
        assert_eq!(decide(&p, 0, 10, h(4, 4, 0)), Decision::Wait, "hold not over");
        assert_eq!(decide(&p, 0, 60, h(4, 1, 0)), Decision::Wait, "too few confirmations");
        assert_eq!(decide(&p, 0, 60, h(4, 2, 0)), Decision::Advance);
        assert_eq!(decide(&p, 2, 60, h(4, 4, 0)), Decision::Complete);
        // One failure among four is over 10%, at once, hold or not.
        assert_eq!(decide(&p, 0, 0, h(4, 0, 1)), Decision::Rollback);
        assert_eq!(decide(&Policy { on_failure: OnFailure::Pause, ..p.clone() }, 0, 0, h(4, 0, 1)), Decision::Pause);
        // One among twenty is 5%: tolerated, and the step still needs its confirmations.
        assert_eq!(decide(&p, 1, 60, h(20, 19, 1)), Decision::Advance);
        // Nobody targeted (a selector matching no instance yet): time alone advances.
        assert_eq!(decide(&p, 0, 60, h(0, 0, 0)), Decision::Advance);
        // Fewer targeted than min_confirmed: all of them is enough.
        assert_eq!(decide(&p, 0, 60, h(1, 1, 0)), Decision::Advance);
    }

    proptest! {
        /// Raising the percentage only ever adds instances.
        #[test]
        fn cohorts_only_grow(rollout in any::<i64>(), id in "[a-z0-9-]{1,40}", a in 0u32..=100, b in 0u32..=100) {
            let (lo, hi) = (a.min(b), a.max(b));
            prop_assert!(!selected(rollout, &id, lo, true) || selected(rollout, &id, hi, true));
        }
    }
}
