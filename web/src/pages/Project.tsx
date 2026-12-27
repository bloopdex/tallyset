import { useState, type FormEvent } from "react";
import { Link, useParams } from "react-router";
import { api } from "../api";
import { ErrorNote, Loading, Page, Time, describe, useLoad } from "../ui";

interface ProjectData {
  slug: string;
  name: string;
  role: string;
  environments: { slug: string; protected: boolean }[];
  applications: { slug: string; name: string; created_at: string }[];
}

const ROLES = ["viewer", "maintainer", "approver", "owner"];

export function Project() {
  const { project = "" } = useParams();
  const p = useLoad(() => api<ProjectData>("GET", `/projects/${project}`), [project]);
  const members = useLoad(() => api<{ members: { username: string; role: string }[] }>("GET", `/projects/${project}/members`), [project]);
  const data = p.data;
  const canEdit = data && ROLES.indexOf(data.role) >= 1;
  const isOwner = data?.role === "owner";

  return (
    <Page
      title={data?.name ?? project}
      crumbs={
        <>
          <Link to="/">Overview</Link> / <span aria-current="page">{project}</span>
        </>
      }
    >
      <ErrorNote error={p.error} />
      {!data && !p.error && <Loading what="project" />}
      {data && (
        <>
          <p className="lead">
            Your role: <strong>{data.role}</strong>. Environments, in promotion order:{" "}
            {data.environments.map((e, i) => (
              <span key={e.slug}>
                {i > 0 && " → "}
                {e.slug}
                {e.protected && <span className="tag">protected</span>}
              </span>
            ))}
          </p>
          <section className="card" aria-labelledby="apps">
            <div className="card-head">
              <h2 id="apps">Applications</h2>
              {canEdit && <NewApp project={project} onCreated={p.reload} />}
            </div>
            {data.applications.length === 0 ? (
              <p className="muted">No applications yet.</p>
            ) : (
              <table>
                <thead>
                  <tr>
                    <th scope="col">Application</th>
                    <th scope="col">Name</th>
                    <th scope="col">Created</th>
                  </tr>
                </thead>
                <tbody>
                  {data.applications.map((a) => (
                    <tr key={a.slug}>
                      <td>
                        <Link to={`/p/${project}/${a.slug}`}>{a.slug}</Link>
                      </td>
                      <td>{a.name}</td>
                      <td>
                        <Time at={a.created_at} />
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
          <section className="card" aria-labelledby="members">
            <div className="card-head">
              <h2 id="members">Members</h2>
              {isOwner && <Grant project={project} onDone={members.reload} />}
            </div>
            <ErrorNote error={members.error} />
            {members.data && members.data.members.length === 0 && <p className="muted">Only administrators have access.</p>}
            {members.data && members.data.members.length > 0 && (
              <table>
                <thead>
                  <tr>
                    <th scope="col">User</th>
                    <th scope="col">Role</th>
                    {isOwner && <th scope="col"><span className="sr-only">Actions</span></th>}
                  </tr>
                </thead>
                <tbody>
                  {members.data.members.map((m) => (
                    <tr key={m.username}>
                      <td>{m.username}</td>
                      <td>{m.role}</td>
                      {isOwner && (
                        <td>
                          <button
                            type="button"
                            className="btn btn-ghost btn-small"
                            onClick={() => void api("DELETE", `/projects/${project}/members/${m.username}`).then(members.reload)}
                          >
                            Remove {m.username}
                          </button>
                        </td>
                      )}
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
        </>
      )}
    </Page>
  );
}

function NewApp({ project, onCreated }: { project: string; onCreated: () => void }) {
  const [slug, setSlug] = useState("");
  const [error, setError] = useState<string | null>(null);
  async function submit(e: FormEvent) {
    e.preventDefault();
    try {
      await api("POST", `/projects/${project}/apps`, { slug });
      setSlug("");
      setError(null);
      onCreated();
    } catch (err) {
      setError(describe(err));
    }
  }
  return (
    <form className="inline-form" onSubmit={submit}>
      <label>
        New application
        <input value={slug} onChange={(e) => setSlug(e.target.value)} placeholder="checkout" pattern="[a-z0-9][a-z0-9-]*" required />
      </label>
      <button className="btn">Add</button>
      {error && (
        <span className="text-danger" role="alert">
          {error}
        </span>
      )}
    </form>
  );
}

function Grant({ project, onDone }: { project: string; onDone: () => void }) {
  const [username, setUsername] = useState("");
  const [role, setRole] = useState("viewer");
  const [error, setError] = useState<string | null>(null);
  async function submit(e: FormEvent) {
    e.preventDefault();
    try {
      await api("PUT", `/projects/${project}/members/${encodeURIComponent(username)}`, { role });
      setUsername("");
      setError(null);
      onDone();
    } catch (err) {
      setError(describe(err));
    }
  }
  return (
    <form className="inline-form" onSubmit={submit}>
      <label>
        User
        <input value={username} onChange={(e) => setUsername(e.target.value)} required />
      </label>
      <label>
        Role
        <select value={role} onChange={(e) => setRole(e.target.value)}>
          {ROLES.map((r) => (
            <option key={r}>{r}</option>
          ))}
        </select>
      </label>
      <button className="btn">Grant</button>
      {error && (
        <span className="text-danger" role="alert">
          {error}
        </span>
      )}
    </form>
  );
}
