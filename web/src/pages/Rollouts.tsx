// Progressive rollouts: one version to a growing share of an environment's instances.
import { useState } from "react";
import { api, type Rollout } from "../api";
import { ErrorNote, Loading, Time, describe, useLoad } from "../ui";

const span = (s: number) => (s < 60 ? `${s}s` : s < 3600 ? `${Math.round(s / 60)}m` : `${Math.round(s / 3600)}h`);

const LIVE = ["pending_approval", "scheduled", "running", "paused"];
const STATE_TEXT: Record<Rollout["state"], string> = {
  pending_approval: "waiting for approval",
  scheduled: "scheduled",
  running: "running",
  paused: "paused",
  completed: "completed",
  aborted: "aborted",
  rolled_back: "rolled back",
};
const STATE_TAG: Partial<Record<Rollout["state"], string>> = { completed: "tag-compatible", paused: "tag-review", rolled_back: "tag-breaking", aborted: "tag-breaking" };
// What each state lets someone do (the server checks roles and refuses the rest).
const ACTIONS: Record<string, [string, string][]> = {
  pending_approval: [["approve", "Approve"], ["abort", "Cancel"]],
  scheduled: [["abort", "Cancel"]],
  running: [["pause", "Pause"], ["advance", "Next step now"], ["abort", "Abort"]],
  paused: [["resume", "Resume"], ["advance", "Next step now"], ["abort", "Abort"]],
};

export function Rollouts({ base, canAct, onChange }: { base: string; canAct: boolean; onChange: () => void }) {
  const { data, error, reload } = useLoad(() => api<{ rollouts: Rollout[] }>("GET", `${base}/rollouts`), [base], 3_000);
  return (
    <section aria-labelledby="rollouts-h">
      <h2 id="rollouts-h">Rollouts</h2>
      <ErrorNote error={error} />
      {!data && !error && <Loading what="rollouts" />}
      {data?.rollouts.length === 0 && (
        <p className="muted">No rollouts yet. Publish with “Roll out gradually” to give a new version to a growing share of instances first.</p>
      )}
      <ol className="versions">
        {data?.rollouts.map((r, i) => (
          <RolloutItem
            key={r.id}
            base={base}
            r={r}
            open={i === 0}
            canAct={canAct}
            onActed={() => {
              reload();
              onChange();
            }}
          />
        ))}
      </ol>
    </section>
  );
}

function RolloutItem({ base, r, open, canAct, onActed }: { base: string; r: Rollout; open: boolean; canAct: boolean; onActed: () => void }) {
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const h = r.health;
  async function act(action: string) {
    setBusy(true);
    setError(null);
    try {
      await api("POST", `${base}/rollouts/${r.id}/${action}`, {});
      onActed();
    } catch (e) {
      setError(describe(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <li className={LIVE.includes(r.state) ? "head" : ""}>
      <div className="version-row">
        <strong>Rollout {r.id}</strong>
        <span className="version-msg">{r.message}</span>
        <span className={`tag ${STATE_TAG[r.state] ?? ""}`}>{STATE_TEXT[r.state]}</span>
        <span className="muted">
          #{r.version.seq} from #{r.baseline.seq} · {r.created_by.replace(/^user:/, "")} · <Time at={r.created_at} />
        </span>
      </div>
      <details open={open}>
        <summary>Details</summary>
        <p>
          Step {r.step + 1} of {r.steps.length}: <strong>{r.percent}%</strong> of eligible instances ({r.steps.join("% → ")}%)
          {Object.keys(r.selector).length > 0 && (
            <>
              , only instances labelled{" "}
              {Object.entries(r.selector)
                .map(([k, v]) => `${k}=${v}`)
                .join(", ")}
            </>
          )}
          .
        </p>
        {h && (
          <p>
            {h.targeted} of {h.eligible} eligible instances told #{r.version.seq}: {h.confirmed} confirmed, {h.failed} rejected or failed{r.ended_at ? " when it ended" : ""}.
          </p>
        )}
        <p className="muted small">
          Holds each step at least {span(r.policy.hold_seconds)}; on more than {Math.round(r.policy.max_failure_ratio * 100)}% failures it{" "}
          {r.policy.on_failure === "rollback" ? "rolls back" : "pauses"}.
          {r.next && ` Next: ${r.next.decision}${r.next.hold_remaining_seconds > 0 ? ` (hold ends in ${span(r.next.hold_remaining_seconds)})` : ""}.`}
          {r.state === "scheduled" && r.start_at && (
            <>
              {" "}
              Starts <Time at={r.start_at} />.
            </>
          )}
          {r.restored_seq !== null && ` Everyone returned to #${r.baseline.seq}'s content as #${r.restored_seq}.`}
        </p>
        {canAct && ACTIONS[r.state] && (
          <div className="inline-form">
            {ACTIONS[r.state]!.map(([action, label]) => (
              <button key={action} type="button" className={`btn btn-small ${action === "abort" ? "btn-danger" : "btn-ghost"}`} disabled={busy} onClick={() => void act(action)}>
                {label}
              </button>
            ))}
            {error && (
              <span className="text-danger" role="alert">
                {error}
              </span>
            )}
          </div>
        )}
      </details>
    </li>
  );
}
