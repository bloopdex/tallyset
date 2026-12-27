// Compatibility (consumer checks, schema impact) and promotion between environments.
import { useEffect, useState, type FormEvent } from "react";
import { ApiError, api, refusing, type ConsumerCheck, type Promotion, type SchemaImpact, type Version, type Violation } from "../api";
import { Changes, ErrorNote, Loading, describe, useLoad } from "../ui";

function Violations({ list }: { list: Violation[] }) {
  return (
    <ul>
      {list.map((v) => (
        <li key={v.pointer + v.keyword}>
          <code>{v.pointer || "/"}</code> {v.message}
        </li>
      ))}
    </ul>
  );
}

/** Running instances, grouped by the schema version they were built for, and whether they would accept the document. */
export function ConsumerChecks({ checks }: { checks: ConsumerCheck[] | undefined }) {
  if (!checks) return null;
  if (checks.length === 0) return <p className="muted small">No running instance declared a schema version; nothing to check against.</p>;
  return (
    <ul className="checks" aria-label="Running instances">
      {checks.map((c) => {
        const names = c.instances ?? [];
        const more = c.consumers - names.length;
        const list = names.length ? ` (${names.join(", ")}${more > 0 ? ` and ${more} more` : ""})` : "";
        const who = `${c.consumers} running instance${c.consumers === 1 ? "" : "s"} built for schema v${c.schema_version}${list}`;
        if (c.compatible === true)
          return (
            <li key={c.schema_version} className="check-ok">
              <span className="sigil" aria-hidden="true">✓</span> {who} accept it
            </li>
          );
        if (c.compatible === null)
          return (
            <li key={c.schema_version} className="check-unknown">
              <span className="sigil" aria-hidden="true">?</span> {who}: that schema version was never pushed, so it cannot be checked
            </li>
          );
        return (
          <li key={c.schema_version} className="check-fail">
            <span className="sigil" aria-hidden="true">✗</span> {who} would refuse it:
            <Violations list={c.report?.violations ?? []} />
          </li>
        );
      })}
    </ul>
  );
}

/** Confirmation needed to publish what running instances would refuse. */
export function ForceToggle({ checks, force, setForce }: { checks: ConsumerCheck[] | undefined; force: boolean; setForce: (f: boolean) => void }) {
  const bad = refusing(checks);
  if (bad.length === 0) return null;
  const n = bad.reduce((sum, c) => sum + c.consumers, 0);
  return (
    <label className="check-force">
      <input type="checkbox" checked={force} onChange={(e) => setForce(e.target.checked)} />
      Publish anyway: {n} running instance{n === 1 ? "" : "s"} will reject it and keep their current configuration (recorded in the audit log)
    </label>
  );
}

const VERDICT_TEXT = {
  compatible: "Compatible: every configuration valid under the current schema stays valid.",
  review: "Needs review: some changes cannot be analysed automatically.",
  breaking: "Breaking: some configurations valid under the current schema would be refused.",
};

export function SchemaImpactView({ impact }: { impact: SchemaImpact }) {
  return (
    <div className={`impact impact-${impact.verdict}`}>
      <p>
        <strong>{VERDICT_TEXT[impact.verdict]}</strong>
      </p>
      {impact.changes.length > 0 && (
        <ul>
          {impact.changes.map((c) => (
            <li key={c.pointer + c.message}>
              <span className={`tag tag-${c.verdict}`}>{c.verdict}</span> <code>{c.pointer}</code> {c.message}
            </li>
          ))}
        </ul>
      )}
      {impact.environments.length > 0 && (
        <>
          <p>Current configurations under this schema:</p>
          <ul>
            {impact.environments.map((e) => (
              <li key={e.environment}>
                {e.environment} #{e.seq}:{" "}
                {e.valid ? (
                  "still valid"
                ) : (
                  <>
                    <strong className="text-danger">would be invalid</strong>
                    <Violations list={e.report.violations} />
                  </>
                )}
              </li>
            ))}
          </ul>
        </>
      )}
    </div>
  );
}

/** Check a schema as it is typed; null until the text parses. */
export function useSchemaImpact(appBase: string, text: string): SchemaImpact | null {
  const [impact, setImpact] = useState<SchemaImpact | null>(null);
  useEffect(() => {
    let schema: unknown;
    try {
      schema = JSON.parse(text);
    } catch {
      return;
    }
    const id = setTimeout(() => {
      api<SchemaImpact>("POST", `${appBase}/schemas/check`, { schema })
        .then(setImpact)
        .catch(() => setImpact(null));
    }, 400);
    return () => {
      clearTimeout(id);
      setImpact(null);
    };
  }, [appBase, text]);
  return impact;
}

export function Promote({
  base,
  env,
  sources,
  head,
  onPromoted,
}: {
  base: string;
  env: string;
  sources: string[];
  head: Version | null;
  onPromoted: () => void;
}) {
  const [from, setFrom] = useState(sources[0] ?? "");
  const plan = useLoad(() => api<Promotion>("GET", `${base}/promote?from=${encodeURIComponent(from)}`), [base, from]);
  const [message, setMessage] = useState("");
  const [force, setForce] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  if (sources.length === 0) return <p className="muted">No other environment has a version to promote.</p>;
  // Only a preview of the source now selected: switching sources must not leave the old one on screen.
  const p = plan.data?.from.environment === from ? plan.data : undefined;

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      await api("POST", `${base}/promote`, { from, message, expected_seq: head?.seq ?? 0, expected_source_seq: p?.from.seq, force });
      onPromoted();
    } catch (err) {
      if (err instanceof ApiError && err.code === "head_moved") {
        setError(`Someone published #${String(err.details?.actual_seq)} here in the meantime. Review the new preview, then promote again.`);
        plan.reload();
      } else if (err instanceof ApiError && err.code === "source_moved") {
        setError(`${from} changed since this preview (now #${String(err.details?.actual_source_seq)}). Review the new preview, then promote again.`);
        plan.reload();
      } else setError(describe(err));
    } finally {
      setBusy(false);
    }
  }

  const blocked = !p || p.unchanged || !p.valid || (refusing(p.consumer_checks).length > 0 && !force);
  return (
    <form onSubmit={submit} className="stack publish">
      <div className="inline-form">
        <label>
          Promote from
          <select value={from} onChange={(e) => setFrom(e.target.value)}>
            {sources.map((s) => (
              <option key={s}>{s}</option>
            ))}
          </select>
        </label>
      </div>
      <ErrorNote error={plan.error} />
      {!p && !plan.error && <Loading what="preview" />}
      {p && (
        <section aria-labelledby="promote-preview" className="stack">
          <h2 id="promote-preview">
            {p.from.environment} #{p.from.seq} → {env} {p.to.seq ? `(now #${p.to.seq})` : "(nothing yet)"}
          </h2>
          {p.unchanged ? <p className="note note-ok">{env} already has this configuration.</p> : <Changes changes={p.changes} />}
          {p.kept.length > 0 && (
            <p className="muted small">
              Kept from {env} (scoped to one environment): {p.kept.map((k) => <code key={k}>{k} </code>)}
            </p>
          )}
          {p.left_out.length > 0 && (
            <p className="muted small">
              Left out, since {env} has no value: {p.left_out.map((k) => <code key={k}>{k} </code>)}
            </p>
          )}
          {!p.valid && (
            <div className="note note-error">
              <p>The promoted configuration does not satisfy schema v{p.schema_version}:</p>
              <Violations list={p.report.violations} />
            </div>
          )}
          <ConsumerChecks checks={p.consumer_checks} />
        </section>
      )}
      <label>
        Message (why this change)
        <input value={message} onChange={(e) => setMessage(e.target.value)} required />
      </label>
      <ForceToggle checks={p?.consumer_checks} force={force} setForce={setForce} />
      {error && (
        <p className="note note-error" role="alert">
          {error}
        </p>
      )}
      <button className="btn btn-primary" disabled={busy || blocked}>
        {busy ? "Promoting…" : `Promote to ${env}`}
      </button>
    </form>
  );
}
