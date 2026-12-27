import { useState, type FormEvent } from "react";
import { Link } from "react-router";
import { api, problems, type Adoption } from "../api";
import { useSession } from "../auth";
import { AdoptionBar, ErrorNote, Loading, Page, describe, useLoad } from "../ui";

interface OverviewData {
  projects: {
    slug: string;
    name: string;
    environments: string[];
    applications: { slug: string; environments: { environment: string; protected: boolean; adoption: Adoption }[] }[];
  }[];
}

export function Overview() {
  const { user } = useSession();
  const { data, error, reload } = useLoad(() => api<OverviewData>("GET", "/overview"), [], 10_000);
  const total = data?.projects.flatMap((p) => p.applications.flatMap((a) => a.environments.map((e) => e.adoption))) ?? [];
  const attention = total.reduce((n, a) => n + problems(a), 0);

  return (
    <Page title="Overview" actions={user?.is_admin && <NewProject onCreated={reload} />}>
      <ErrorNote error={error} />
      {!data && !error && <Loading what="projects" />}
      {data && (
        <p className="lead">
          {total.reduce((n, a) => n + a.consumers, 0)} consumers across {data.projects.length} project(s).{" "}
          {attention > 0 ? <strong className="text-danger">{attention} need attention (rejected, failed or stale).</strong> : "Nothing needs attention."}
        </p>
      )}
      {data?.projects.length === 0 && (
        <div className="card empty">
          <h2>No projects yet</h2>
          <p>{user?.is_admin ? "Create one to get started." : "Ask an administrator to add you to a project."}</p>
        </div>
      )}
      {data?.projects.map((p) => (
        <section key={p.slug} className="card" aria-labelledby={`p-${p.slug}`}>
          <div className="card-head">
            <h2 id={`p-${p.slug}`}>
              <Link to={`/p/${p.slug}`}>{p.name}</Link>
            </h2>
          </div>
          {p.applications.length === 0 ? (
            <p className="muted">
              No applications. <Link to={`/p/${p.slug}`}>Add one</Link>.
            </p>
          ) : (
            <div className="table-wrap" role="region" aria-label={`${p.name} adoption`} tabIndex={0}>
              <table className="grid">
                <thead>
                  <tr>
                    <th scope="col">Application</th>
                    {p.environments.map((e) => (
                      <th scope="col" key={e}>
                        {e}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {p.applications.map((a) => (
                    <tr key={a.slug}>
                      <th scope="row">
                        <Link to={`/p/${p.slug}/${a.slug}`}>{a.slug}</Link>
                      </th>
                      {a.environments.map((e) => (
                        <td key={e.environment}>
                          <Link className="cell-link" to={`/p/${p.slug}/${a.slug}/${e.environment}`}>
                            <span className="sr-only">
                              {a.slug} in {e.environment}:{" "}
                            </span>
                            {e.adoption.head_seq !== null && <span className="seq">#{e.adoption.head_seq}</span>}
                            <AdoptionBar a={e.adoption} compact />
                          </Link>
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>
      ))}
    </Page>
  );
}

function NewProject({ onCreated }: { onCreated: () => void }) {
  const [open, setOpen] = useState(false);
  const [slug, setSlug] = useState("");
  const [error, setError] = useState<string | null>(null);
  async function submit(e: FormEvent) {
    e.preventDefault();
    try {
      await api("POST", "/projects", { slug });
      setOpen(false);
      setSlug("");
      onCreated();
    } catch (err) {
      setError(describe(err));
    }
  }
  if (!open)
    return (
      <button type="button" className="btn" onClick={() => setOpen(true)}>
        New project
      </button>
    );
  return (
    <form className="inline-form" onSubmit={submit}>
      <label>
        Project slug
        <input value={slug} onChange={(e) => setSlug(e.target.value)} pattern="[a-z0-9][a-z0-9-]*" required />
      </label>
      <button className="btn btn-primary">Create</button>
      <button type="button" className="btn btn-ghost" onClick={() => setOpen(false)}>
        Cancel
      </button>
      {error && (
        <span className="text-danger" role="alert">
          {error}
        </span>
      )}
    </form>
  );
}

