import { useEffect, useState, type FormEvent } from "react";
import { Link, NavLink, useParams, useSearchParams } from "react-router";
import { ApiError, STATES, api, appPath, refusing, type Adoption, type Change, type Consumer, type ConsumerCheck, type Token, type Version, type Violation } from "../api";
import { AdoptionBar, Changes, ErrorNote, Loading, Page, STATE_LABEL, StateBadge, Time, describe, useLoad } from "../ui";
import { ConsumerChecks, ForceToggle, Promote, SchemaImpactView, useSchemaImpact } from "./Compat";
import { Rollouts } from "./Rollouts";

interface AppData {
  slug: string;
  name: string;
  project: string;
  role: string;
  latest_schema_version: number | null;
  environments: { environment: string; protected: boolean; head: Version | null; adoption: Adoption }[];
}

const RANK = ["viewer", "maintainer", "approver", "owner"];
const atLeast = (role: string, min: string) => RANK.indexOf(role) >= RANK.indexOf(min);

export function Application() {
  const { project = "", app = "", env } = useParams();
  const { data, error, reload } = useLoad(() => api<AppData>("GET", appPath(project, app)), [project, app], 10_000);
  const current = data?.environments.find((e) => e.environment === env);

  return (
    <Page
      title={
        <>
          {app}
          {env && <span className="title-env"> in {env}</span>}
        </>
      }
      crumbs={
        <>
          <Link to="/">Overview</Link> / <Link to={`/p/${project}`}>{project}</Link> / {env ? <Link to={`/p/${project}/${app}`}>{app}</Link> : <span aria-current="page">{app}</span>}
          {env && (
            <>
              {" "}
              / <span aria-current="page">{env}</span>
            </>
          )}
        </>
      }
    >
      <ErrorNote error={error} />
      {!data && !error && <Loading what="application" />}
      {data && (
        <nav className="tabs" aria-label="Environments">
          <NavLink to={`/p/${project}/${app}`} end>
            All environments
          </NavLink>
          {data.environments.map((e) => (
            <NavLink key={e.environment} to={`/p/${project}/${app}/${e.environment}`}>
              {e.environment}
              {e.protected && <span className="sr-only"> (protected)</span>}
            </NavLink>
          ))}
        </nav>
      )}
      {data && !env && <Summary data={data} />}
      {data && env && !current && <ErrorNote error={new Error(`No environment "${env}" in this project.`)} />}
      {data && current && <EnvView key={env} data={data} env={current} onChange={reload} />}
    </Page>
  );
}

function Summary({ data }: { data: AppData }) {
  const schemas = useLoad(() => api<{ schemas: { version: number; author: string; message: string; created_at: string }[] }>("GET", `${appPath(data.project, data.slug)}/schemas`), [data.project, data.slug]);
  return (
    <>
      <section className="card" aria-labelledby="envs">
        <h2 id="envs">Environments</h2>
        <table>
          <thead>
            <tr>
              <th scope="col">Environment</th>
              <th scope="col">Current version</th>
              <th scope="col">Published</th>
              <th scope="col">Adoption of the current version</th>
            </tr>
          </thead>
          <tbody>
            {data.environments.map((e) => (
              <tr key={e.environment}>
                <th scope="row">
                  <Link to={`/p/${data.project}/${data.slug}/${e.environment}`}>{e.environment}</Link>
                  {e.protected && <span className="tag">protected</span>}
                </th>
                <td>{e.head ? `#${e.head.seq}` : <span className="muted">none</span>}</td>
                <td>{e.head ? <>{e.head.author.replace(/^user:/, "")} · <Time at={e.head.created_at} /></> : null}</td>
                <td>
                  <AdoptionBar a={e.adoption} />
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </section>
      <section className="card" aria-labelledby="schemas">
        <div className="card-head">
          <h2 id="schemas">Schemas</h2>
        </div>
        <ErrorNote error={schemas.error} />
        {schemas.data?.schemas.length === 0 && <p className="muted">No schema yet. Push one with <code>tallyset schema push</code> or below.</p>}
        {schemas.data && schemas.data.schemas.length > 0 && (
          <table>
            <thead>
              <tr>
                <th scope="col">Version</th>
                <th scope="col">Author</th>
                <th scope="col">When</th>
                <th scope="col">Message</th>
              </tr>
            </thead>
            <tbody>
              {schemas.data.schemas.map((s) => (
                <tr key={s.version}>
                  <td>v{s.version}</td>
                  <td>{s.author.replace(/^user:/, "")}</td>
                  <td>
                    <Time at={s.created_at} />
                  </td>
                  <td>{s.message}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {atLeast(data.role, "maintainer") && <PushSchema data={data} onDone={schemas.reload} />}
      </section>
    </>
  );
}

function PushSchema({ data, onDone }: { data: AppData; onDone: () => void }) {
  const [text, setText] = useState("");
  const [message, setMessage] = useState("");
  const [error, setError] = useState<string | null>(null);
  const impact = useSchemaImpact(appPath(data.project, data.slug), text);
  async function submit(e: FormEvent) {
    e.preventDefault();
    try {
      const schema: unknown = JSON.parse(text);
      await api("POST", `${appPath(data.project, data.slug)}/schemas`, { schema, message });
      setText("");
      setMessage("");
      setError(null);
      onDone();
    } catch (err) {
      setError(err instanceof SyntaxError ? `Not valid JSON: ${err.message}` : describe(err));
    }
  }
  return (
    <details className="push-schema">
      <summary>Push a new schema version</summary>
      <form onSubmit={submit} className="stack">
        <label>
          JSON Schema (2020-12, as JSON)
          <textarea rows={10} value={text} onChange={(e) => setText(e.target.value)} spellCheck={false} required aria-describedby="schema-impact" />
        </label>
        <div id="schema-impact" aria-live="polite">
          {impact && <SchemaImpactView impact={impact} />}
        </div>
        <label>
          Message
          <input value={message} onChange={(e) => setMessage(e.target.value)} required />
        </label>
        {error && (
          <p className="note note-error" role="alert">
            {error}
          </p>
        )}
        <button className="btn btn-primary">Push schema</button>
      </form>
    </details>
  );
}

type Tab = "consumers" | "versions" | "rollouts" | "publish" | "promote" | "tokens";

function EnvView({ data, env, onChange }: { data: AppData; env: AppData["environments"][number]; onChange: () => void }) {
  const [params, setParams] = useSearchParams();
  const tab = (params.get("tab") as Tab | null) ?? "consumers";
  const canPublish = atLeast(data.role, env.protected ? "approver" : "maintainer");
  // A maintainer in a protected environment can still start a rollout, which then waits for an approver.
  const canRollOut = atLeast(data.role, "maintainer");
  const tabs: [Tab, string][] = [
    ["consumers", "Consumers"],
    ["versions", "Versions"],
    ["rollouts", "Rollouts"],
    ...(canRollOut ? ([["publish", "Publish"]] as [Tab, string][]) : []),
    ...(canPublish ? ([["promote", "Promote"]] as [Tab, string][]) : []),
    ["tokens", "Consumer tokens"],
  ];
  const base = appPath(data.project, data.slug, env.environment);
  // Environments with a version to promote, nearest earlier stage first.
  const names = data.environments.map((e) => e.environment);
  const at = names.indexOf(env.environment);
  const sources = [...names.slice(0, at).reverse(), ...names.slice(at + 1)].filter((n) => data.environments.find((e) => e.environment === n)?.head);
  const done = (to: Tab = "consumers") => {
    onChange();
    setParams({ tab: to });
  };
  return (
    <>
      <div className="env-summary card">
        <div>
          <span className="label">Current version</span>
          <strong className="big">{env.head ? `#${env.head.seq}` : "none"}</strong>
          {env.head && (
            <span className="muted">
              {" "}
              {env.head.message} · {env.head.author.replace(/^user:/, "")} · <Time at={env.head.created_at} />
            </span>
          )}
        </div>
        <AdoptionBar a={env.adoption} />
      </div>
      <div role="tablist" aria-label="Environment views" className="subtabs">
        {tabs.map(([t, label]) => (
          <button
            onKeyDown={(e) => {
              // ARIA tabs: arrows move between tabs, Home/End jump to the ends.
              const i = tabs.findIndex(([x]) => x === tab);
              const next = { ArrowRight: i + 1, ArrowLeft: i - 1, Home: 0, End: tabs.length - 1 }[e.key];
              if (next === undefined) return;
              e.preventDefault();
              const [to] = tabs[(next + tabs.length) % tabs.length]!;
              setParams({ tab: to });
              document.getElementById(`tab-${to}`)?.focus();
            }}
            key={t}
            role="tab"
            type="button"
            id={`tab-${t}`}
            aria-selected={tab === t}
            aria-controls={`panel-${t}`}
            tabIndex={tab === t ? 0 : -1}
            className={tab === t ? "active" : ""}
            onClick={() => setParams({ tab: t })}
          >
            {label}
          </button>
        ))}
      </div>
      <div role="tabpanel" id={`panel-${tab}`} aria-labelledby={`tab-${tab}`} tabIndex={0}>
        {tab === "consumers" && <Consumers base={base} data={data} env={env.environment} />}
        {tab === "versions" && <Versions base={base} canPublish={canPublish} onChange={onChange} />}
        {tab === "rollouts" && <Rollouts base={base} canAct={canRollOut} onChange={onChange} />}
        {tab === "publish" && canRollOut && <Publish base={base} env={env.environment} data={data} head={env.head} direct={canPublish} onPublished={done} />}
        {tab === "promote" && canPublish && <Promote key={env.head?.seq} base={base} env={env.environment} sources={sources} head={env.head} onPromoted={() => done()} />}
        {tab === "tokens" && <Tokens base={base} project={data.project} canEdit={atLeast(data.role, "maintainer")} />}
      </div>
    </>
  );
}

function Consumers({ base, data, env }: { base: string; data: AppData; env: string }) {
  const [filter, setFilter] = useState("");
  const q = filter ? `?state=${filter}` : "";
  const { data: list, error } = useLoad(() => api<{ head_seq: number | null; consumers: Consumer[] }>("GET", `${base}/consumers${q}`), [base, q], 5_000);
  return (
    <section aria-labelledby="consumers-h">
      <div className="card-head">
        <h2 id="consumers-h">Consumers</h2>
        <label className="inline">
          Show
          <select value={filter} onChange={(e) => setFilter(e.target.value)}>
            <option value="">all</option>
            {STATES.map((s) => (
              <option key={s} value={s}>
                {STATE_LABEL[s].toLowerCase()}
              </option>
            ))}
            <option value="stale">stale</option>
          </select>
        </label>
      </div>
      <ErrorNote error={error} />
      {!list && !error && <Loading what="consumers" />}
      {list && list.consumers.length === 0 && (
        <div className="empty">
          <p>{filter ? "No consumers in this state." : "No instance has registered yet."}</p>
          {!filter && <p className="muted">Create a consumer token, give it to the application, and start it with a Tallyset SDK.</p>}
        </div>
      )}
      {list && list.consumers.length > 0 && (
        <div className="table-wrap" role="region" aria-label="Consumers" tabIndex={0}>
          <table>
            <thead>
              <tr>
                <th scope="col">Instance</th>
                <th scope="col">State of #{list.head_seq ?? "—"}</th>
                <th scope="col">Running</th>
                <th scope="col">Reason</th>
                <th scope="col">App version</th>
                <th scope="col">Last seen</th>
              </tr>
            </thead>
            <tbody>
              {list.consumers.map((c) => (
                <tr key={c.id} className={c.head_state === "rejected" || c.head_state === "failed" || c.stale ? "row-problem" : ""}>
                  <td>
                    <Link to={`/p/${data.project}/${data.slug}/${env}/consumers/${c.id}`}>{c.instance_id}</Link>
                  </td>
                  <td>
                    <StateBadge state={c.head_state} stale={c.stale} />
                  </td>
                  <td>{c.running_seq !== null ? `#${c.running_seq}` : <span className="muted">nothing</span>}</td>
                  <td className="reason">{c.head_reason ?? ""}</td>
                  <td>{c.app_version ?? <span className="muted">—</span>}</td>
                  <td>
                    <Time at={c.last_seen} />
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}

function Versions({ base, canPublish, onChange }: { base: string; canPublish: boolean; onChange: () => void }) {
  const { data, error, reload } = useLoad(() => api<{ versions: Version[] }>("GET", `${base}/versions?limit=100`), [base]);
  const [open, setOpen] = useState<number | null>(null);
  return (
    <section aria-labelledby="versions-h">
      <h2 id="versions-h">Versions</h2>
      <ErrorNote error={error} />
      {data?.versions.length === 0 && <p className="muted">Nothing published yet.</p>}
      <ol className="versions">
        {data?.versions.map((v) => (
          <li key={v.id} className={v.is_head ? "head" : ""}>
            <div className="version-row">
              <button type="button" className="btn btn-ghost" aria-expanded={open === v.seq} onClick={() => setOpen(open === v.seq ? null : v.seq)}>
                #{v.seq}
              </button>
              <span className="version-msg">{v.message}</span>
              {v.is_head && <span className="tag tag-ok">current</span>}
              {v.rollback_of_seq !== null && <span className="tag">rollback to #{v.rollback_of_seq}</span>}
              {v.promoted_from && (
                <span className="tag">
                  from {v.promoted_from.environment} #{v.promoted_from.seq}
                </span>
              )}
              <span className="muted">
                {v.author.replace(/^user:/, "")} · schema v{v.schema_version} · <Time at={v.created_at} />
              </span>
            </div>
            {open === v.seq && (
              <VersionDetail
                base={base}
                v={v}
                canRollback={canPublish && !v.is_head}
                onRolledBack={() => {
                  setOpen(null);
                  reload();
                  onChange();
                }}
              />
            )}
          </li>
        ))}
      </ol>
    </section>
  );
}

function VersionDetail({ base, v, canRollback, onRolledBack }: { base: string; v: Version; canRollback: boolean; onRolledBack: () => void }) {
  const doc = useLoad(() => api<Version>("GET", `${base}/versions/${v.seq}`), [base, v.seq]);
  const diff = useLoad(() => api<{ changes: Change[] }>("GET", `${base}/diff?to=${v.seq}`), [base, v.seq]);
  const [message, setMessage] = useState(`Roll back to #${v.seq}`);
  const [error, setError] = useState<string | null>(null);
  async function rollback(e: FormEvent) {
    e.preventDefault();
    try {
      await api("POST", `${base}/rollback`, { to_seq: v.seq, message });
      onRolledBack();
    } catch (err) {
      setError(describe(err));
    }
  }
  return (
    <div className="version-detail">
      <p className="muted small">
        Content hash <code>{v.content_hash}</code>
      </p>
      {v.warnings.length > 0 && (
        <ul className="warnings">
          {v.warnings.map((w) => (
            <li key={w.pointer + w.keyword}>
              <code>{w.pointer || "/"}</code> {w.message}
            </li>
          ))}
        </ul>
      )}
      <h3>Changes from the previous version</h3>
      <ErrorNote error={diff.error} />
      {diff.data && <Changes changes={diff.data.changes} />}
      <h3>Document</h3>
      {doc.data && <pre className="doc">{JSON.stringify(doc.data.document, null, 2)}</pre>}
      {canRollback && (
        <form onSubmit={rollback} className="inline-form">
          <label>
            Rollback message
            <input value={message} onChange={(e) => setMessage(e.target.value)} required />
          </label>
          <button className="btn btn-danger">Publish #{v.seq}'s content again</button>
          {error && (
            <span className="text-danger" role="alert">
              {error}
            </span>
          )}
        </form>
      )}
    </div>
  );
}

function Publish({ base, env, data, head, direct, onPublished }: { base: string; env: string; data: AppData; head: Version | null; direct: boolean; onPublished: (to?: Tab) => void }) {
  const current = useLoad(() => (head ? api<Version>("GET", `${base}/versions/${head.seq}`) : Promise.resolve(null)), [base, head?.seq]);
  const [text, setText] = useState<string | null>(null);
  const [format, setFormat] = useState("json");
  const [message, setMessage] = useState("");
  const [check, setCheck] = useState<{ valid: boolean; violations: Violation[]; warnings: Violation[]; consumers?: ConsumerCheck[] } | null>(null);
  const [force, setForce] = useState(false);
  const [gradualChoice, setGradual] = useState(false);
  const gradual = gradualChoice || !direct;
  const [steps, setSteps] = useState("5, 25, 50, 100");
  const [hold, setHold] = useState(5);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const content = text ?? (current.data ? JSON.stringify(current.data.document, null, 2) : head ? "" : "{\n}\n");

  // Validate as the operator types (debounced).
  useEffect(() => {
    if (!content.trim()) return;
    const id = setTimeout(() => {
      api<{ valid: boolean; report: { violations: Violation[]; warnings: Violation[] }; consumer_checks: ConsumerCheck[] }>("POST", `${appPath(data.project, data.slug)}/validate`, { content, format, environment: env })
        .then((r) => setCheck({ valid: r.valid, violations: r.report.violations, warnings: r.report.warnings, consumers: r.consumer_checks }))
        .catch((e: unknown) => setCheck({ valid: false, violations: [{ pointer: "", keyword: "parse", message: describe(e) }], warnings: [] }));
    }, 400);
    return () => clearTimeout(id);
  }, [content, format, env, data.project, data.slug]);

  async function submit(e: FormEvent) {
    e.preventDefault();
    setBusy(true);
    setError(null);
    try {
      const body = { content, format, message, expected_seq: head?.seq ?? 0, force };
      if (gradual) await api("POST", `${base}/rollouts`, { ...body, steps: steps.split(",").map(Number), hold_seconds: Math.round(hold * 60) });
      else await api("POST", `${base}/versions`, body);
      onPublished(gradual ? "rollouts" : undefined);
    } catch (err) {
      if (err instanceof ApiError && err.code === "head_moved") {
        setError(`Someone published #${String(err.details?.actual_seq)} while you were editing. Reload the page, then reapply your change.`);
      } else setError(describe(err));
    } finally {
      setBusy(false);
    }
  }

  if (data.latest_schema_version === null) return <p className="note">This application has no schema yet. Push one first (application page → Schemas).</p>;
  if (!direct && !head) return <p className="note">This environment is protected and has no version yet: an approver publishes the first one.</p>;
  return (
    <form onSubmit={submit} className="stack publish">
      <p className="muted">
        Validated against schema v{data.latest_schema_version}. Based on {head ? `#${head.seq}` : "nothing (first version)"}; if someone publishes in the meantime, this publish is refused instead of overwriting their change.
      </p>
      <div className="inline-form">
        <label>
          Format
          <select value={format} onChange={(e) => setFormat(e.target.value)}>
            <option value="json">JSON</option>
            <option value="yaml">YAML</option>
            <option value="toml">TOML</option>
          </select>
        </label>
      </div>
      <label>
        Document
        <textarea className="editor" rows={18} spellCheck={false} value={content} onChange={(e) => setText(e.target.value)} aria-describedby="validation" />
      </label>
      <div id="validation" aria-live="polite">
        {check?.valid && <p className="note note-ok">Valid.</p>}
        {check && !check.valid && (
          <div className="note note-error">
            <p>Not valid:</p>
            <ul>
              {check.violations.map((v) => (
                <li key={v.pointer + v.keyword}>
                  <code>{v.pointer || "/"}</code> {v.message}
                </li>
              ))}
            </ul>
          </div>
        )}
        {check?.valid && <ConsumerChecks checks={check.consumers} />}
        {check && check.warnings.length > 0 && (
          <ul className="warnings">
            {check.warnings.map((w) => (
              <li key={w.pointer + w.keyword}>
                <code>{w.pointer}</code> {w.message}
              </li>
            ))}
          </ul>
        )}
      </div>
      <label>
        Message (why this change)
        <input value={message} onChange={(e) => setMessage(e.target.value)} required />
      </label>
      <ForceToggle checks={check?.consumers} force={force} setForce={setForce} />
      {head && (
        <fieldset className="stack">
          <label className="inline">
            <input type="checkbox" checked={gradual} disabled={!direct} onChange={(e) => setGradual(e.target.checked)} />
            Roll out gradually: a growing share of instances gets it first; #{head.seq} stays current until the last step
          </label>
          {!direct && <p className="muted small">This environment is protected: your rollout starts once an approver approves it.</p>}
          {gradual && (
            <div className="inline-form">
              <label>
                Steps (% of instances)
                <input value={steps} onChange={(e) => setSteps(e.target.value)} pattern="\s*\d+(\s*,\s*\d+)*\s*" required />
              </label>
              <label>
                Hold each step (minutes)
                <input type="number" min={0} step="any" value={hold} onChange={(e) => setHold(Number(e.target.value))} required />
              </label>
            </div>
          )}
        </fieldset>
      )}
      {error && (
        <p className="note note-error" role="alert">
          {error}
        </p>
      )}
      <button className="btn btn-primary" disabled={busy || check?.valid === false || (refusing(check?.consumers).length > 0 && !force)}>
        {busy ? "Publishing…" : gradual ? "Start rollout" : "Publish"}
      </button>
    </form>
  );
}

function Tokens({ base, project, canEdit }: { base: string; project: string; canEdit: boolean }) {
  const { data, error, reload } = useLoad(() => api<{ tokens: Token[] }>("GET", `${base}/tokens`), [base]);
  const [name, setName] = useState("");
  const [created, setCreated] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  async function create(e: FormEvent) {
    e.preventDefault();
    try {
      const r = await api<{ token: string }>("POST", `${base}/tokens`, { name });
      setCreated(r.token);
      setName("");
      reload();
    } catch (e2) {
      setErr(describe(e2));
    }
  }
  return (
    <section aria-labelledby="tokens-h">
      <h2 id="tokens-h">Consumer tokens</h2>
      <p className="muted">A consumer token lets instances of this application read this environment's configuration and report adoption. Nothing else.</p>
      <ErrorNote error={error} />
      {created && (
        <div className="note note-ok" role="status">
          <p>New token (shown once; store it in your secret manager):</p>
          <code className="token">{created}</code>
        </div>
      )}
      {canEdit && (
        <form onSubmit={create} className="inline-form">
          <label>
            Token name
            <input value={name} onChange={(e) => setName(e.target.value)} placeholder="fleet" required />
          </label>
          <button className="btn">Create token</button>
          {err && (
            <span className="text-danger" role="alert">
              {err}
            </span>
          )}
        </form>
      )}
      {data && data.tokens.length > 0 && (
        <table>
          <thead>
            <tr>
              <th scope="col">Name</th>
              <th scope="col">Prefix</th>
              <th scope="col">Created</th>
              <th scope="col">Last used</th>
              <th scope="col">Status</th>
            </tr>
          </thead>
          <tbody>
            {data.tokens.map((t) => (
              <tr key={t.id}>
                <td>{t.name}</td>
                <td>
                  <code>{t.prefix}…</code>
                </td>
                <td>
                  <Time at={t.created_at} />
                </td>
                <td>
                  <Time at={t.last_used_at} />
                </td>
                <td>
                  {t.revoked_at ? (
                    "revoked"
                  ) : canEdit ? (
                    <button type="button" className="btn btn-ghost btn-small" onClick={() => void api("DELETE", `/projects/${project}/consumer-tokens/${t.id}`).then(reload)}>
                      Revoke {t.name}
                    </button>
                  ) : (
                    "active"
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
