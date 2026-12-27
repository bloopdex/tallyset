import { Link, useParams } from "react-router";
import { api, appPath, type AdoptionState } from "../api";
import { ErrorNote, Loading, Page, StateBadge, Time, useLoad } from "../ui";

interface Detail {
  instance_id: string;
  app_version: string | null;
  schema_version: number | null;
  labels: Record<string, string>;
  first_seen: string;
  last_seen: string;
  running_seq: number | null;
  adoptions: {
    seq: number;
    state: AdoptionState;
    reason: string | null;
    updated_at: string;
    delivered_at: string | null;
    applied_at: string | null;
    confirmed_at: string | null;
    rejected_at: string | null;
    failed_at: string | null;
  }[];
  events: { seq: number; state: AdoptionState; outcome: string; reason: string | null; at: string }[];
}

export function ConsumerPage() {
  const { project = "", app = "", env = "", id = "" } = useParams();
  const { data, error } = useLoad(() => api<Detail>("GET", `${appPath(project, app, env)}/consumers/${id}`), [project, app, env, id], 5_000);
  return (
    <Page
      title={data?.instance_id ?? "Consumer"}
      crumbs={
        <>
          <Link to="/">Overview</Link> / <Link to={`/p/${project}`}>{project}</Link> / <Link to={`/p/${project}/${app}`}>{app}</Link> /{" "}
          <Link to={`/p/${project}/${app}/${env}`}>{env}</Link> / <span aria-current="page">{data?.instance_id ?? id}</span>
        </>
      }
    >
      <ErrorNote error={error} />
      {!data && !error && <Loading what="consumer" />}
      {data && (
        <>
          <dl className="facts card">
            <div>
              <dt>Running</dt>
              <dd>{data.running_seq !== null ? `#${data.running_seq}` : "nothing confirmed yet"}</dd>
            </div>
            <div>
              <dt>App version</dt>
              <dd>{data.app_version ?? "—"}</dd>
            </div>
            <div>
              <dt>Built for schema</dt>
              <dd>{data.schema_version !== null ? `v${data.schema_version}` : "—"}</dd>
            </div>
            <div>
              <dt>First seen</dt>
              <dd>
                <Time at={data.first_seen} />
              </dd>
            </div>
            <div>
              <dt>Last seen</dt>
              <dd>
                <Time at={data.last_seen} />
              </dd>
            </div>
            <div>
              <dt>Labels</dt>
              <dd>
                {Object.keys(data.labels).length === 0
                  ? "—"
                  : Object.entries(data.labels).map(([k, v]) => (
                      <span key={k} className="tag">
                        {k}={v}
                      </span>
                    ))}
              </dd>
            </div>
          </dl>
          <section className="card" aria-labelledby="adoptions">
            <h2 id="adoptions">Versions</h2>
            {data.adoptions.length === 0 ? (
              <p className="muted">No reports yet.</p>
            ) : (
              <table>
                <thead>
                  <tr>
                    <th scope="col">Version</th>
                    <th scope="col">State</th>
                    <th scope="col">Reason</th>
                    <th scope="col">Delivered</th>
                    <th scope="col">Applied</th>
                    <th scope="col">Confirmed / rejected / failed</th>
                  </tr>
                </thead>
                <tbody>
                  {data.adoptions.map((a) => (
                    <tr key={a.seq}>
                      <td>#{a.seq}</td>
                      <td>
                        <StateBadge state={a.state} />
                      </td>
                      <td className="reason">{a.reason ?? ""}</td>
                      <td>
                        <Time at={a.delivered_at} />
                      </td>
                      <td>
                        <Time at={a.applied_at} />
                      </td>
                      <td>
                        <Time at={a.confirmed_at ?? a.rejected_at ?? a.failed_at} />
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
          <section className="card" aria-labelledby="events">
            <h2 id="events">Report log</h2>
            <p className="muted">Every report received, including retries (duplicate) and late ones (ignored: they never move an instance backwards).</p>
            <table>
              <thead>
                <tr>
                  <th scope="col">When</th>
                  <th scope="col">Version</th>
                  <th scope="col">Reported</th>
                  <th scope="col">Outcome</th>
                  <th scope="col">Reason</th>
                </tr>
              </thead>
              <tbody>
                {data.events.map((e, i) => (
                  <tr key={i}>
                    <td>
                      <Time at={e.at} />
                    </td>
                    <td>#{e.seq}</td>
                    <td>
                      <StateBadge state={e.state} />
                    </td>
                    <td>{e.outcome}</td>
                    <td className="reason">{e.reason ?? ""}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </section>
        </>
      )}
    </Page>
  );
}
