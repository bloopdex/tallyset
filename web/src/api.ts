// The control-plane API (`/api/v1`), as the dashboard uses it. The session cookie is HttpOnly; the CSRF token
// it pairs with is kept in memory and sent on every state-changing request.

export const STATES = ["confirmed", "applied", "delivered", "pending", "rejected", "failed"] as const;
export type AdoptionState = (typeof STATES)[number];

export type Counts = Record<AdoptionState, number>;

export interface Adoption {
  head_seq: number | null;
  consumers: number;
  stale: number;
  states: Counts;
}

export interface Version {
  id: number;
  seq: number;
  content_hash: string;
  schema_version: number;
  parent_seq: number | null;
  rollback_of_seq: number | null;
  promoted_from?: { environment: string; seq: number };
  author: string;
  message: string;
  warnings: Violation[];
  created_at: string;
  is_head: boolean;
  document?: unknown;
}

export interface Violation {
  pointer: string;
  keyword: string;
  message: string;
}

export interface Consumer {
  id: number;
  instance_id: string;
  app_version: string | null;
  schema_version: number | null;
  labels: Record<string, string>;
  first_seen: string;
  last_seen: string;
  running_seq: number | null;
  head_state: AdoptionState | null;
  head_reason: string | null;
  head_updated_at: string | null;
  stale: boolean;
}

export interface Change {
  pointer: string;
  kind: "added" | "removed" | "changed";
  before?: unknown;
  after?: unknown;
}

export interface Report {
  violations: Violation[];
  warnings: Violation[];
}

/** A document checked against a schema version that running consumers declared. */
export interface ConsumerCheck {
  schema_version: number;
  consumers: number;
  /** Instance ids, sorted; at most 20. */
  instances?: string[];
  compatible: boolean | null;
  report?: Report;
}

export type Verdict = "compatible" | "review" | "breaking";

export interface SchemaImpact {
  verdict: Verdict;
  changes: { pointer: string; verdict: Verdict; message: string }[];
  environments: { environment: string; seq: number; valid: boolean; report: Report }[];
  compared_to?: number | null;
}

export interface Promotion {
  from: { environment: string; seq: number };
  to: { environment: string; seq: number | null };
  schema_version: number;
  unchanged: boolean;
  kept: string[];
  left_out: string[];
  valid: boolean;
  report: Report;
  consumer_checks: ConsumerCheck[];
  changes: Change[];
}

export const refusing = (checks: ConsumerCheck[] | undefined) => (checks ?? []).filter((c) => c.compatible === false);

export interface Token {
  id: number;
  name: string;
  prefix: string;
  created_by: string;
  created_at: string;
  expires_at: string | null;
  revoked_at: string | null;
  last_used_at: string | null;
}

export class ApiError extends Error {
  constructor(
    public status: number,
    public code: string,
    message: string,
    public details?: Record<string, unknown>,
  ) {
    super(message);
  }
}

let csrf: string | null = null;
export function setCsrf(token: string | null) {
  csrf = token;
}

export async function api<T>(method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = { accept: "application/json" };
  if (body !== undefined) headers["content-type"] = "application/json";
  if (method !== "GET" && csrf) headers["x-csrf-token"] = csrf;
  const res = await fetch(`/api/v1${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    credentials: "same-origin",
  });
  if (res.status === 204) return undefined as T;
  const data: unknown = await res.json().catch(() => null);
  if (!res.ok) {
    const e = (data as { error?: { code?: string; message?: string; details?: Record<string, unknown> } } | null)?.error;
    throw new ApiError(res.status, e?.code ?? "http", e?.message ?? `HTTP ${res.status}`, e?.details);
  }
  return data as T;
}

/** Path to an application, or to one of its environments. */
export function appPath(project: string, app: string, env?: string) {
  const base = `/projects/${encodeURIComponent(project)}/apps/${encodeURIComponent(app)}`;
  return env ? `${base}/envs/${encodeURIComponent(env)}` : base;
}

/** Share of consumers that confirmed the current version (stale ones count as not confirmed). */
export function confirmedShare(a: Adoption): number {
  return a.consumers === 0 ? 0 : a.states.confirmed / a.consumers;
}

/** The states that need an operator's attention. */
export function problems(a: Adoption): number {
  return a.states.rejected + a.states.failed + a.stale;
}

export type RolloutState = "pending_approval" | "scheduled" | "running" | "paused" | "completed" | "aborted" | "rolled_back";

export interface Rollout {
  id: number;
  state: RolloutState;
  message: string;
  version: { id: number; seq: number };
  baseline: { id: number; seq: number };
  restored_seq: number | null;
  step: number;
  percent: number;
  steps: number[];
  policy: { hold_seconds: number; max_failure_ratio: number; min_confirmed: number; on_failure: "pause" | "rollback" };
  selector: Record<string, string>;
  start_at: string | null;
  created_by: string;
  approved_by: string | null;
  created_at: string;
  ended_at: string | null;
  // For an ended rollout, as it stood when it ended.
  health: { targeted: number; confirmed: number; failed: number; eligible: number; active: number } | null;
  next: { decision: string; hold_remaining_seconds: number } | null;
  consumer_checks?: ConsumerCheck[];
  events?: { at: string; actor: string | null; action: string; step: number; percent: number }[];
}
