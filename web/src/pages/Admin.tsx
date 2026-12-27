import { useState, type FormEvent } from "react";
import { Link } from "react-router";
import { api, type Token } from "../api";
import { useSession } from "../auth";
import { ErrorNote, Loading, Page, Time, describe, useLoad } from "../ui";

interface AuditEvent {
  id: number;
  at: string;
  actor: string;
  action: string;
  project: string | null;
  target: string;
  details: unknown;
}

export function Audit() {
  const { user } = useSession();
  const projects = useLoad(() => api<{ projects: { slug: string }[] }>("GET", "/projects"), []);
  const [project, setProject] = useState("");
  const path = project ? `/projects/${project}/audit?limit=200` : user?.is_admin ? "/audit?limit=200" : null;
  const { data, error } = useLoad(() => (path ? api<{ events: AuditEvent[] }>("GET", path) : Promise.resolve({ events: [] })), [path]);
  return (
    <Page title="Audit log">
      <label className="inline">
        Project
        <select value={project} onChange={(e) => setProject(e.target.value)}>
          <option value="">{user?.is_admin ? "all (administrators)" : "choose a project"}</option>
          {projects.data?.projects.map((p) => (
            <option key={p.slug}>{p.slug}</option>
          ))}
        </select>
      </label>
      <ErrorNote error={error} />
      {!data && !error && <Loading what="events" />}
      {data && data.events.length === 0 && <p className="muted">No events.</p>}
      {data && data.events.length > 0 && (
        <div className="table-wrap" role="region" aria-label="Audit events" tabIndex={0}>
          <table>
            <thead>
              <tr>
                <th scope="col">When</th>
                <th scope="col">Who</th>
                <th scope="col">Action</th>
                <th scope="col">Project</th>
                <th scope="col">Target</th>
                <th scope="col">Details</th>
              </tr>
            </thead>
            <tbody>
              {data.events.map((e) => (
                <tr key={e.id}>
                  <td>
                    <Time at={e.at} />
                  </td>
                  <td>{e.actor}</td>
                  <td>
                    <code>{e.action}</code>
                  </td>
                  <td>{e.project ? <Link to={`/p/${e.project}`}>{e.project}</Link> : "—"}</td>
                  <td>{e.target}</td>
                  <td className="details">{e.details && Object.keys(e.details as object).length > 0 ? <code>{JSON.stringify(e.details)}</code> : ""}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Page>
  );
}

export function Account() {
  const { user } = useSession();
  const tokens = useLoad(() => api<{ tokens: Token[] }>("GET", "/tokens"), []);
  const [name, setName] = useState("");
  const [created, setCreated] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [pw, setPw] = useState({ current: "", next: "" });
  const [pwMsg, setPwMsg] = useState<{ ok: boolean; text: string } | null>(null);

  async function create(e: FormEvent) {
    e.preventDefault();
    try {
      const r = await api<{ token: string }>("POST", "/tokens", { name });
      setCreated(r.token);
      setName("");
      tokens.reload();
    } catch (e2) {
      setErr(describe(e2));
    }
  }
  async function changePassword(e: FormEvent) {
    e.preventDefault();
    try {
      await api("POST", "/session/password", { current: pw.current, new: pw.next });
      setPwMsg({ ok: true, text: "Password changed. Sign in again." });
    } catch (e2) {
      setPwMsg({ ok: false, text: describe(e2) });
    }
  }

  return (
    <Page title="Account">
      <p className="lead">
        Signed in as <strong>{user?.username}</strong>
        {user?.is_admin && " (administrator)"}.
      </p>
      <section className="card" aria-labelledby="api-tokens">
        <h2 id="api-tokens">API tokens</h2>
        <p className="muted">For the CLI and automation (<code>TALLYSET_TOKEN</code>). A token acts as you.</p>
        {created && (
          <div className="note note-ok" role="status">
            <p>New token (shown once):</p>
            <code className="token">{created}</code>
          </div>
        )}
        <form onSubmit={create} className="inline-form">
          <label>
            Token name
            <input value={name} onChange={(e) => setName(e.target.value)} placeholder="ci" required />
          </label>
          <button className="btn">Create token</button>
          {err && (
            <span className="text-danger" role="alert">
              {err}
            </span>
          )}
        </form>
        <ErrorNote error={tokens.error} />
        {tokens.data && tokens.data.tokens.length > 0 && (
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
              {tokens.data.tokens.map((t) => (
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
                    ) : (
                      <button type="button" className="btn btn-ghost btn-small" onClick={() => void api("DELETE", `/tokens/${t.id}`).then(tokens.reload)}>
                        Revoke {t.name}
                      </button>
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>
      <section className="card" aria-labelledby="password">
        <h2 id="password">Change password</h2>
        <form onSubmit={changePassword} className="stack narrow">
          <label>
            Current password
            <input type="password" autoComplete="current-password" value={pw.current} onChange={(e) => setPw({ ...pw, current: e.target.value })} required />
          </label>
          <label>
            New password (12 characters or more)
            <input type="password" autoComplete="new-password" minLength={12} value={pw.next} onChange={(e) => setPw({ ...pw, next: e.target.value })} required />
          </label>
          {pwMsg && (
            <p className={`note ${pwMsg.ok ? "note-ok" : "note-error"}`} role="status">
              {pwMsg.text}
            </p>
          )}
          <button className="btn">Change password</button>
        </form>
      </section>
    </Page>
  );
}

export function Users() {
  const { user } = useSession();
  const { data, error, reload } = useLoad(() => api<{ users: { username: string; is_admin: boolean; disabled: boolean; created_at: string }[] }>("GET", "/users"), []);
  const [form, setForm] = useState({ username: "", password: "", is_admin: false });
  const [err, setErr] = useState<string | null>(null);
  async function create(e: FormEvent) {
    e.preventDefault();
    try {
      await api("POST", "/users", form);
      setForm({ username: "", password: "", is_admin: false });
      setErr(null);
      reload();
    } catch (e2) {
      setErr(describe(e2));
    }
  }
  return (
    <Page title="Users">
      <ErrorNote error={error} />
      <section className="card" aria-labelledby="new-user">
        <h2 id="new-user">New user</h2>
        <form onSubmit={create} className="inline-form">
          <label>
            Username
            <input value={form.username} onChange={(e) => setForm({ ...form, username: e.target.value })} pattern="[a-z0-9][a-z0-9-]*" required />
          </label>
          <label>
            Initial password
            <input type="password" autoComplete="new-password" minLength={12} value={form.password} onChange={(e) => setForm({ ...form, password: e.target.value })} required />
          </label>
          <label className="check">
            <input type="checkbox" checked={form.is_admin} onChange={(e) => setForm({ ...form, is_admin: e.target.checked })} />
            Administrator
          </label>
          <button className="btn">Create user</button>
          {err && (
            <span className="text-danger" role="alert">
              {err}
            </span>
          )}
        </form>
      </section>
      {data && (
        <table>
          <thead>
            <tr>
              <th scope="col">User</th>
              <th scope="col">Administrator</th>
              <th scope="col">Created</th>
              <th scope="col">Status</th>
            </tr>
          </thead>
          <tbody>
            {data.users.map((u) => (
              <tr key={u.username}>
                <td>{u.username}</td>
                <td>{u.is_admin ? "yes" : "no"}</td>
                <td>
                  <Time at={u.created_at} />
                </td>
                <td>
                  {u.username === user?.username ? (
                    "you"
                  ) : (
                    <button
                      type="button"
                      className="btn btn-ghost btn-small"
                      onClick={() => void api("PATCH", `/users/${u.username}`, { disabled: !u.disabled }).then(reload)}
                    >
                      {u.disabled ? `Enable ${u.username}` : `Disable ${u.username}`}
                    </button>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {!data && !error && <Loading what="users" />}
    </Page>
  );
}

export function NotFound() {
  return (
    <Page title="Not found">
      <p>
        There is nothing here. <Link to="/">Go to the overview</Link>.
      </p>
    </Page>
  );
}
