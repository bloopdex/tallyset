// Starts the real `tallyset` binary on a fresh data directory, creates the administrator through the CLI, and seeds
// one application whose instances report through the real distribution API. Nothing is mocked.
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";

export const PORT = Number(process.env.TALLYSET_E2E_PORT ?? 18470);
export const BASE = `http://127.0.0.1:${PORT}`;
export const PASSWORD = "e2e password that is long enough";
const root = resolve(import.meta.dirname, "..", "..");
const STATE = join(import.meta.dirname, ".state.json");

export interface State {
  token: string;
  consumer: string;
  data: string;
}

function binary(): string {
  const exe = process.platform === "win32" ? ".exe" : "";
  for (const profile of ["release", "debug"]) {
    const p = join(root, "target", profile, `tallyset${exe}`);
    if (existsSync(p)) return p;
  }
  throw new Error("build the CLI first: cargo build -p tallyset-cli");
}

export async function call<T = unknown>(token: string, method: string, path: string, body?: unknown): Promise<T> {
  const res = await fetch(`${BASE}${path}`, {
    method,
    headers: { authorization: `Bearer ${token}`, ...(body === undefined ? {} : { "content-type": "application/json" }) },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  if (!res.ok && res.status !== 204) throw new Error(`${method} ${path}: ${res.status} ${text}`);
  return (text ? JSON.parse(text) : undefined) as T;
}

export const SCHEMA = {
  $schema: "https://json-schema.org/draft/2020-12/schema",
  type: "object",
  required: ["timeout_ms"],
  additionalProperties: false,
  properties: {
    timeout_ms: { type: "integer", minimum: 100, maximum: 60000 },
    retries: { type: "integer", minimum: 0, maximum: 10 },
    api_key: { type: "string", "x-tallyset-secret": true },
  },
};

interface Desired {
  version_id: number;
  content_hash: string;
}

/** An instance: register, fetch, and report states, as an SDK would. */
export async function instance(consumer: string, id: string, states: string[], reason?: string) {
  await call(consumer, "POST", "/dist/v1/register", { instance_id: id, app_version: "1.4.2", schema_version: 1, labels: { region: "eu" } });
  if (states.length === 0) return;
  const d = await call<Desired>(consumer, "GET", `/dist/v1/desired?instance=${id}`);
  for (const state of states) {
    await call(consumer, "POST", "/dist/v1/report", { instance_id: id, version_id: d.version_id, content_hash: d.content_hash, state, reason });
  }
}

let child: ChildProcess | undefined;

export default async function globalSetup() {
  const data = mkdtempSync(join(tmpdir(), "tallyset-e2e-"));
  const env = { ...process.env, TALLYSET_PASSWORD: PASSWORD };
  execFileSync(binary(), ["admin", "bootstrap", "--data", data], { env, stdio: "pipe" });
  const token = execFileSync(binary(), ["admin", "token", "--data", data, "--username", "admin", "--name", "e2e"], { env }).toString().trim();
  child = spawn(binary(), ["serve", "--listen", `127.0.0.1:${PORT}`, "--data", data, "--web", join(root, "web", "dist")], {
    stdio: ["ignore", "pipe", "pipe"],
    env: { ...process.env, TALLYSET_LOG: "warn" },
  });
  let log = "";
  child.stderr!.on("data", (b: Buffer) => (log += b.toString()));
  const deadline = Date.now() + 30_000;
  for (;;) {
    try {
      if ((await fetch(`${BASE}/healthz`)).ok) break;
    } catch {
      /* not yet */
    }
    if (Date.now() > deadline) throw new Error(`server did not start:\n${log}`);
    await new Promise((r) => setTimeout(r, 100));
  }

  await call(token, "POST", "/api/v1/projects", { slug: "shop", name: "Shop" });
  await call(token, "POST", "/api/v1/projects/shop/apps", { slug: "checkout" });
  await call(token, "POST", "/api/v1/projects/shop/apps/checkout/schemas", { schema: SCHEMA, message: "initial schema" });
  const doc = { timeout_ms: 2500, retries: 3, api_key: "secret://vault/checkout/api" };
  await call(token, "POST", "/api/v1/projects/shop/apps/checkout/envs/development/versions", {
    content: JSON.stringify(doc),
    message: "first configuration",
    expected_seq: 0,
  });
  const { token: consumer } = await call<{ token: string }>(token, "POST", "/api/v1/projects/shop/apps/checkout/envs/development/tokens", { name: "fleet" });
  await instance(consumer, "checkout-1", ["delivered", "applied", "confirmed"]);
  await instance(consumer, "checkout-2", ["delivered", "applied"]);
  await instance(consumer, "checkout-3", ["delivered", "rejected"], "pool size 3 is below the minimum of 4 for this host");
  await instance(consumer, "checkout-4", ["delivered"]);

  writeFileSync(STATE, JSON.stringify({ token, consumer, data } satisfies State));
  return async () => {
    child?.kill();
    await new Promise((r) => setTimeout(r, 500));
    rmSync(data, { recursive: true, force: true });
    rmSync(STATE, { force: true });
  };
}

export function state(): State {
  return JSON.parse(readFileSync(STATE, "utf8")) as State;
}
