/**
 * Tallyset TypeScript SDK (Node.js 20+).
 *
 * A `Watcher` keeps the application on the version the server wants it on, and reports per version
 * how far it got: `delivered` → `applied` → `confirmed`, or `rejected` (apply refused it; the old
 * configuration stays) or `failed` (the health check failed after applying; the previous
 * configuration is applied again). `secret://` references are resolved locally and never sent anywhere.
 *
 * Delivery is at-least-once and level-triggered: after an outage the watcher jumps straight to the
 * newest version, so `apply` must be idempotent. The wire protocol is in docs/sdk.md.
 */
import { createHash } from "node:crypto";
import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { isAbsolute, join, normalize, sep } from "node:path";

export type State = "pending" | "delivered" | "applied" | "confirmed" | "rejected" | "failed";
export type Json = null | boolean | number | string | Json[] | { [k: string]: Json };

/** What `GET /dist/v1/desired` returns. */
export interface Desired {
  version_id: number;
  seq: number;
  content_hash: string;
  schema_version: number;
  document: Json;
}

export interface Handler {
  /** Make `doc` (secrets resolved) the running configuration. Throwing rejects the version; the message is sent to
   * the server as the reason, so it must not contain secret values. */
  apply(doc: Json): void | Promise<void>;
  /** After `apply`: is the application healthy on it? Throwing marks the version failed. */
  confirm?(doc: Json): void | Promise<void>;
}

/** Resolves `secret://<provider>/<path>` for one provider. */
export interface SecretResolver {
  provider: string;
  resolve(path: string): string | Promise<string>;
}

/** `secret://env/NAME` → `process.env.NAME`. */
export const envSecrets: SecretResolver = {
  provider: "env",
  resolve(path) {
    const v = process.env[path];
    if (v === undefined) throw new Error(`environment variable \`${path}\` is not set`);
    return v;
  },
};

/** `secret://file/NAME` → the trimmed contents of `<dir>/NAME` (e.g. a mounted secrets volume). */
export function fileSecrets(dir: string): SecretResolver {
  return {
    provider: "file",
    async resolve(path) {
      const n = normalize(path);
      if (isAbsolute(path) || n.startsWith("..") || n.split(sep).includes("..")) throw new Error(`\`${path}\` must be a plain relative path`);
      try {
        return (await readFile(join(dir, n), "utf8")).trimEnd();
      } catch (e) {
        throw new Error(`cannot read secret file \`${path}\`: ${(e as NodeJS.ErrnoException).code ?? "error"}`);
      }
    },
  };
}

/** Replace every `secret://provider/path` string in `doc`. */
export async function resolveSecrets(doc: Json, resolvers: SecretResolver[]): Promise<Json> {
  if (typeof doc === "string" && doc.startsWith("secret://")) {
    const rest = doc.slice("secret://".length);
    const slash = rest.indexOf("/");
    if (slash <= 0) throw new Error(`malformed secret reference \`${doc}\``);
    const provider = rest.slice(0, slash);
    const r = resolvers.find((x) => x.provider === provider);
    if (!r) throw new Error(`no resolver for secret provider \`${provider}\``);
    return await r.resolve(rest.slice(slash + 1));
  }
  if (Array.isArray(doc)) return Promise.all(doc.map((d) => resolveSecrets(d, resolvers)));
  if (doc !== null && typeof doc === "object") {
    const out: { [k: string]: Json } = {};
    for (const [k, v] of Object.entries(doc)) out[k] = await resolveSecrets(v, resolvers);
    return out;
  }
  return doc;
}

export interface Options {
  /** Server base URL, e.g. `https://tallyset.internal:8470`. */
  server: string;
  /** Consumer token (`tsc_…`) for one application in one environment. */
  token: string;
  /** Stable identity of this instance (host name, pod name…). */
  instanceId: string;
  appVersion?: string;
  /** The schema version this build was written against. */
  schemaVersion?: number;
  labels?: Record<string, string>;
  /** Directory for the last-known-good cache; omit to disable it. */
  cacheDir?: string;
  /** Default: environment variables only. */
  secrets?: SecretResolver[];
  /** Long-poll seconds (server caps at 60). Default 25. */
  waitSeconds?: number;
  /** Longest pause between retries, in ms. Default 30 000. */
  maxBackoffMs?: number;
}

export interface Status {
  running: { versionId: number; seq: number; contentHash: string; source: "server" | "cache" } | null;
  last: { versionId: number; state: State } | null;
  lastError: string | null;
  connected: boolean;
}

type Poll = { kind: "new"; desired: Desired } | { kind: "same" } | { kind: "not_registered" };

export class Watcher {
  private readonly opts: Required<Omit<Options, "appVersion" | "schemaVersion" | "cacheDir">> & Pick<Options, "appVersion" | "schemaVersion" | "cacheDir">;
  private running: Desired | null = null;
  private have: number | null = null;
  private fromCache = false;
  private stopped = false;
  private abort = new AbortController();
  private loop: Promise<void> | null = null;
  private readonly state: Status = { running: null, last: null, lastError: null, connected: false };

  constructor(
    options: Options,
    private readonly handler: Handler,
  ) {
    this.opts = {
      secrets: [envSecrets],
      waitSeconds: 25,
      maxBackoffMs: 30_000,
      labels: {},
      ...options,
      server: options.server.replace(/\/+$/, ""),
    };
  }

  /** Apply the cached last-known-good version (if any), then start watching in the background. */
  async start(): Promise<void> {
    if (this.loop) return;
    const cached = this.opts.cacheDir ? await readCache(this.opts.cacheDir, this.opts.instanceId) : null;
    if (cached) {
      try {
        await this.handler.apply(await resolveSecrets(cached.document, this.opts.secrets));
        this.running = cached;
        this.have = cached.version_id;
        this.fromCache = true;
        this.state.running = { versionId: cached.version_id, seq: cached.seq, contentHash: cached.content_hash, source: "cache" };
      } catch {
        /* an unusable cache is ignored; the server decides */
      }
    }
    this.loop = this.run();
  }

  status(): Status {
    return structuredClone(this.state);
  }

  /** Stop watching; resolves when the background loop has ended. */
  async stop(): Promise<void> {
    this.stopped = true;
    this.abort.abort();
    await this.loop;
  }

  private async run() {
    let registered = false;
    let backoff = 500;
    while (!this.stopped) {
      try {
        const p: Poll = registered ? await this.poll() : (await this.register(), { kind: "same" });
        registered = p.kind !== "not_registered";
        backoff = 500;
        this.state.connected = true;
        this.state.lastError = null;
        if (registered && this.fromCache && this.running) {
          this.fromCache = false;
          await this.report(this.running, "confirmed", "running from the local last-known-good cache");
        }
        if (p.kind === "new") await this.adopt(p.desired);
      } catch (e) {
        if (this.stopped) break;
        this.state.connected = false;
        this.state.lastError = e instanceof Error ? e.message : String(e);
        await this.sleep(backoff * (1 + Math.random() / 2));
        backoff = Math.min(backoff * 2, this.opts.maxBackoffMs);
      }
    }
  }

  private sleep(ms: number) {
    return new Promise<void>((ok) => {
      const t = setTimeout(ok, ms);
      this.abort.signal.addEventListener("abort", () => (clearTimeout(t), ok()), { once: true });
    });
  }

  private async request(method: string, path: string, body?: unknown): Promise<{ status: number; data: unknown }> {
    const res = await fetch(`${this.opts.server}${path}`, {
      method,
      headers: {
        authorization: `Bearer ${this.opts.token}`,
        "user-agent": "tallyset-sdk-typescript/0.1.0",
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
      signal: AbortSignal.any([this.abort.signal, AbortSignal.timeout((this.opts.waitSeconds + 30) * 1000)]),
    });
    const text = await res.text();
    return { status: res.status, data: text ? JSON.parse(text) : null };
  }

  private async register() {
    const r = await this.request("POST", "/dist/v1/register", {
      instance_id: this.opts.instanceId,
      app_version: this.opts.appVersion,
      schema_version: this.opts.schemaVersion,
      labels: this.opts.labels,
    });
    if (r.status !== 200) throw new Error(`register: HTTP ${r.status} ${message(r.data)}`);
  }

  private async poll(): Promise<Poll> {
    const have = this.have === null ? "" : `&have=${this.have}`;
    const r = await this.request("GET", `/dist/v1/desired?instance=${encodeURIComponent(this.opts.instanceId)}${have}&wait=${this.opts.waitSeconds}`);
    if (r.status === 200) return { kind: "new", desired: r.data as Desired };
    if (r.status === 204) return { kind: "same" };
    if (r.status === 409 && (r.data as { error?: { code?: string } } | null)?.error?.code === "not_registered") return { kind: "not_registered" };
    throw new Error(`desired: HTTP ${r.status} ${message(r.data)}`);
  }

  private async report(d: Desired, state: State, reason?: string) {
    const body = { instance_id: this.opts.instanceId, version_id: d.version_id, content_hash: d.content_hash, state, reason };
    // Reports are idempotent on the server: retrying a lost one is safe.
    for (let attempt = 0; attempt < 3; attempt++) {
      try {
        const r = await this.request("POST", "/dist/v1/report", body);
        if (r.status === 200 || r.status === 404 || r.status === 409) break;
      } catch {
        if (this.stopped) return;
      }
      await this.sleep(300 * (attempt + 1));
    }
    this.state.last = { versionId: d.version_id, state };
  }

  private async adopt(d: Desired) {
    await this.report(d, "delivered");
    this.have = d.version_id;
    if (this.running && this.running.content_hash === d.content_hash) {
      // Same bytes as what runs (a rollback to them): nothing to apply.
      await this.report(d, "applied");
      await this.report(d, "confirmed", "content unchanged");
      return this.becameRunning(d);
    }
    let doc: Json;
    try {
      doc = await resolveSecrets(d.document, this.opts.secrets);
      await this.handler.apply(doc);
    } catch (e) {
      return this.report(d, "rejected", e instanceof Error ? e.message : String(e));
    }
    await this.report(d, "applied");
    try {
      await this.handler.confirm?.(doc);
    } catch (e) {
      await this.report(d, "failed", e instanceof Error ? e.message : String(e));
      if (this.running) {
        try {
          await this.handler.apply(await resolveSecrets(this.running.document, this.opts.secrets));
        } catch {
          /* the previous configuration could not be re-applied either; the failure is already reported */
        }
      }
      return;
    }
    await this.report(d, "confirmed");
    await this.becameRunning(d);
  }

  private async becameRunning(d: Desired) {
    this.running = d;
    this.have = d.version_id;
    this.state.running = { versionId: d.version_id, seq: d.seq, contentHash: d.content_hash, source: "server" };
    if (this.opts.cacheDir) {
      try {
        await writeCache(this.opts.cacheDir, this.opts.instanceId, d);
      } catch (e) {
        this.state.lastError = `cache: ${e instanceof Error ? e.message : String(e)}`;
      }
    }
  }
}

function message(data: unknown): string {
  return (data as { error?: { message?: string } } | null)?.error?.message ?? "";
}

function cachePath(dir: string, instance: string) {
  return join(dir, `tallyset-lkg-${encodeURIComponent(instance)}.ts.json`);
}

const sha256 = (s: string) => createHash("sha256").update(s).digest("hex");

/** The cache holds the desired version with its references (never resolved secrets) and a checksum of itself. */
export async function readCache(dir: string, instance: string): Promise<Desired | null> {
  try {
    const { desired, sum } = JSON.parse(await readFile(cachePath(dir, instance), "utf8")) as { desired: string; sum: string };
    if (sha256(desired) !== sum) return null;
    return JSON.parse(desired) as Desired;
  } catch {
    return null;
  }
}

export async function writeCache(dir: string, instance: string, d: Desired): Promise<void> {
  await mkdir(dir, { recursive: true });
  const desired = JSON.stringify(d);
  const path = cachePath(dir, instance);
  await writeFile(`${path}.tmp`, JSON.stringify({ desired, sum: sha256(desired) }));
  await rename(`${path}.tmp`, path);
}
