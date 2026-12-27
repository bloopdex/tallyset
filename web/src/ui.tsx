import { useCallback, useEffect, useState, type ReactNode } from "react";
import { Link, NavLink, Outlet, useNavigate } from "react-router";
import { ApiError, STATES, type Adoption, type AdoptionState, type Change } from "./api";
import { useSession } from "./auth";

/** Load data; `reload` refetches. `every` polls (ms) while the page is visible. */
export function useLoad<T>(load: () => Promise<T>, deps: unknown[], every?: number) {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<Error | null>(null);
  const [tick, setTick] = useState(0);
  const reload = useCallback(() => setTick((t) => t + 1), []);
  useEffect(() => {
    let live = true;
    // `load` changes identity every render; `deps` says when it means something new.
    load()
      .then((d) => {
        if (live) {
          setData(d);
          setError(null);
        }
      })
      .catch((e: unknown) => live && setError(e instanceof Error ? e : new Error(String(e))));
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [...deps, tick]);
  useEffect(() => {
    if (!every) return;
    const id = setInterval(() => document.visibilityState === "visible" && reload(), every);
    return () => clearInterval(id);
  }, [every, reload]);
  return { data, error, reload };
}

export const STATE_LABEL: Record<AdoptionState | "stale", string> = {
  confirmed: "Confirmed",
  applied: "Applied",
  delivered: "Delivered",
  pending: "Pending",
  rejected: "Rejected",
  failed: "Failed",
  stale: "Stale",
};

export function StateBadge({ state, stale }: { state: AdoptionState | null; stale?: boolean }) {
  if (stale) return <span className="badge badge-stale">Stale</span>;
  if (!state) return <span className="muted">—</span>;
  return <span className={`badge badge-${state}`}>{STATE_LABEL[state]}</span>;
}

/** Stacked bar of consumers by adoption state of the current version, with a text equivalent. */
export function AdoptionBar({ a, compact }: { a: Adoption; compact?: boolean }) {
  if (a.head_seq === null) return <span className="muted">Nothing published</span>;
  if (a.consumers === 0) return <span className="muted">#{a.head_seq} · no consumers yet</span>;
  const parts = [...STATES.map((s) => [s, a.states[s]] as const), ["stale", a.stale] as const].filter(([, n]) => n > 0);
  const label = `Version ${a.head_seq}: ${parts.map(([s, n]) => `${n} ${STATE_LABEL[s].toLowerCase()}`).join(", ")} of ${a.consumers}`;
  return (
    <div className="adoption">
      <div className="bar" role="img" aria-label={label}>
        {parts.map(([s, n]) => (
          <span key={s} className={`seg seg-${s}`} style={{ width: `${(n / a.consumers) * 100}%` }} />
        ))}
      </div>
      {!compact && (
        <div className="legend">
          {parts.map(([s, n]) => (
            <span key={s}>
              <i className={`dot seg-${s}`} aria-hidden="true" />
              {n} {STATE_LABEL[s].toLowerCase()}
            </span>
          ))}
        </div>
      )}
    </div>
  );
}

/** The current time, refreshed every 15 s, so relative times stay true without re-fetching. */
function useNow() {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = setInterval(() => setNow(Date.now()), 15_000);
    return () => clearInterval(id);
  }, []);
  return now;
}

export function relative(secs: number): string {
  if (secs < 5) return "just now";
  if (secs < 60) return `${secs}s ago`;
  if (secs < 3600) return `${Math.floor(secs / 60)}m ago`;
  if (secs < 86400) return `${Math.floor(secs / 3600)}h ago`;
  return `${Math.floor(secs / 86400)}d ago`;
}

export function Time({ at }: { at: string | null | undefined }) {
  const now = useNow();
  if (!at) return <span className="muted">—</span>;
  const d = new Date(at);
  const rel = relative(Math.max(0, Math.round((now - d.getTime()) / 1000)));
  return (
    <time dateTime={at} title={d.toLocaleString()}>
      {rel}
    </time>
  );
}

export function ErrorNote({ error }: { error: unknown }) {
  if (!error) return null;
  const msg = error instanceof Error ? error.message : String(error);
  return (
    <div className="note note-error" role="alert">
      {msg}
    </div>
  );
}

export function Loading({ what }: { what: string }) {
  return (
    <p className="muted" role="status">
      Loading {what}…
    </p>
  );
}

export function Page({ title, actions, children, crumbs }: { title: ReactNode; actions?: ReactNode; children: ReactNode; crumbs?: ReactNode }) {
  return (
    <>
      {crumbs && <nav aria-label="Breadcrumb" className="crumbs">{crumbs}</nav>}
      <div className="page-head">
        <h1>{title}</h1>
        {actions && <div className="actions">{actions}</div>}
      </div>
      {children}
    </>
  );
}

export function Shell() {
  const { user, logout } = useSession();
  const nav = useNavigate();
  return (
    <div className="shell">
      <a href="#main" className="skip">
        Skip to content
      </a>
      <header className="top">
        <Link to="/" className="brand" aria-label="Tallyset home">
          <img src="/favicon.svg" alt="" width="24" height="24" />
          Tallyset
        </Link>
        <nav aria-label="Main">
          <NavLink to="/" end>
            Overview
          </NavLink>
          <NavLink to="/audit">Audit</NavLink>
          {user?.is_admin && <NavLink to="/users">Users</NavLink>}
          <NavLink to="/account">Account</NavLink>
        </nav>
        <div className="who">
          <span>{user?.username}</span>
          <button
            type="button"
            className="btn btn-ghost"
            onClick={() => {
              void logout().then(() => nav("/"));
            }}
          >
            Sign out
          </button>
        </div>
      </header>
      <main id="main" tabIndex={-1}>
        <Outlet />
      </main>
    </div>
  );
}

export function describe(e: unknown): string {
  if (e instanceof ApiError) return e.message;
  return e instanceof Error ? e.message : String(e);
}

export function Json({ value }: { value: unknown }) {
  return <code className="json">{JSON.stringify(value)}</code>;
}

export function Changes({ changes }: { changes: Change[] }) {
  if (changes.length === 0) return <p className="muted">No differences.</p>;
  return (
    <ul className="changes">
      {changes.map((c) => (
        <li key={c.pointer} className={`change-${c.kind}`}>
          <span className="sigil" aria-hidden="true">
            {c.kind === "added" ? "+" : c.kind === "removed" ? "−" : "~"}
          </span>
          <code>{c.pointer || "/"}</code>{" "}
          {c.kind === "added" && (
            <>
              added: <Json value={c.after} />
            </>
          )}
          {c.kind === "removed" && (
            <>
              removed (was <Json value={c.before} />)
            </>
          )}
          {c.kind === "changed" && (
            <>
              <Json value={c.before} /> → <Json value={c.after} />
            </>
          )}
        </li>
      ))}
    </ul>
  );
}
