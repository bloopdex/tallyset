# ADR-008: Progressive delivery as a per-instance answer to "desired"

- Status: Accepted (2026-12-27), for v3.0.0. Builds on ADR-003 and ADR-006.

## Problem
A new version should reach a few instances first, then more, and stop by itself when instances
reject or fail it. Operators need to see how far it got, pause, resume, abort, schedule it, and,
in protected environments, have someone else approve it.

## Options
- **Separate delivery channel for canaries** (a second "candidate" stream the SDK watches): every
  SDK must change, and two sources of truth per instance.
- **Per-instance desired version** (Argo Rollouts and Flagger do this for pods; here it applies to
  configuration): the server already answers "what should this instance run?". A rollout changes
  that answer for a deterministic subset. Nothing changes in the SDKs or the protocol.

## Decision
A **rollout** carries a version V of one application in one environment from the current head B
(the baseline) to every instance, in steps.

- **Who gets V.** An instance is *eligible* if its labels match the rollout's selector (all
  `key=value` pairs; empty matches everything). Its bucket is
  `SHA-256(rollout id ‖ instance id)` read as a number, mod 10,000. It gets V when it is eligible
  and its bucket is below the current step's percentage × 100. Raising the percentage only adds
  instances. Each rollout has a different first set, so the same machines are not always the canary.
  Ineligible instances keep B until the rollout completes.
- **Steps.** A list of percentages ending at 100, for example `5,25,50,100`. A step advances
  automatically once its hold time has passed and it is healthy, or by hand (`advance`).
- **Health of a step.** Over the instances that should have V now (*targeted*: active, or
  stale after reporting on V): `failed` = rejected + failed for V, plus instances that reported
  on V and then went stale without confirming it (a version that crashes the application shows up
  as silence). Confirmations count across the rollout so far, so `min_confirmed` gates the first
  step; later steps are gated by their hold, during which new instances that fail or go silent count. The step is **unhealthy** when `failed ≥ 1` and
  `failed / targeted > max_failure_ratio`. It is **healthy** when it is not unhealthy and
  `confirmed ≥ min_confirmed`, or when there are no targeted instances. Unhealthy means the
  `on_failure` action runs at once, `pause` or `rollback`.
- **States.** `pending_approval` → `scheduled` → `running` ⇄ `paused` → `completed`, or `aborted`
  (by hand) or `rolled_back` (by the threshold). Completing makes V the head. Aborting or
  rolling back publishes B's content again as a new version, like any rollback, and that becomes
  the head. History and each instance's running version only move forward. Instances still on B
  confirm it without re-applying (same bytes); instances that took V apply B's content again.
- **Head and publishing.** V is stored as an immutable version like any other, but the head stays
  B until completion. One rollout per application and environment at a time. Publishing,
  promoting or rolling back there is refused (409 `rollout_active`) while one is open.
- **Clock.** A server task evaluates open rollouts every second. It starts scheduled ones, checks
  health and advances steps, and wakes the long polls of the environment when the set of
  instances that should have V changes.
- **Authority** (the finer RBAC of the roadmap). Going forward needs authority; stopping is always
  cheap.
  - **Create:** maintainer. In a protected environment the rollout waits in `pending_approval`,
    and an approver *other than its creator* approves it.
  - **Resume, advance:** in a protected environment, approver.
  - **Pause, abort:** maintainer, anywhere.
- **Record.** Every state change, step, and automatic decision (with the counts that triggered it)
  is appended to `rollout_events` and to the audit log.

## Consequences
+ No SDK or protocol change. Rollouts work with every SDK version and any HTTP client.
+ Missed updates and restarts behave as before: the server's answer is a function of stored
  state, so after any outage an instance converges.
+ Deterministic: given the rollout and the instance, membership can be explained and tested.
- An instance that restarts while it should have V, after failing V, applies V once more. Its
  cache holds B, so `have` is B again. The report is idempotent and the threshold counts each
  instance once.
- Health counts active instances, and stale ones that reported on V. A step whose instances never
  reported on V advances on time alone, and the status says so. (Amended after review: at first
  stale instances were left out, so a version that crashed its canaries advanced on time alone.)
- `advance` on a paused rollout also resumes it: the operator chose to go on, and the next tick
  applies the policy again.
- One open rollout per environment. Queuing several is left out until someone needs it.
