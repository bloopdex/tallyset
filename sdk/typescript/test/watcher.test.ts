// The TypeScript SDK against the real `tallyset` binary (build it first: cargo build -p tallyset-cli).
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { Watcher, fileSecrets, readCache, resolveSecrets, writeCache, type Json } from "../src/index.js";

const root = resolve(import.meta.dirname, "..", "..", "..");
const PORT = 18490 + Math.floor(Math.random() * 100);
const BASE = `http://127.0.0.1:${PORT}`;
let child: ChildProcess;
let data: string;
let admin: string;

function binary() {
  const exe = process.platform === "win32" ? ".exe" : "";
  for (const p of ["release", "debug"]) {
    const f = join(root, "target", p, `tallyset${exe}`);
    if (existsSync(f)) return f;
  }
  throw new Error("cargo build -p tallyset-cli first");
}

async function call<T = Record<string, unknown>>(method: string, path: string, body?: unknown, token = admin): Promise<T> {
  const r = await fetch(`${BASE}${path}`, {
    method,
    headers: { authorization: `Bearer ${token}`, "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const t = await r.text();
  if (!r.ok) throw new Error(`${method} ${path}: ${r.status} ${t}`);
  return (t ? JSON.parse(t) : null) as T;
}

let app = 0;
/** A fresh application (so tests do not share state) and a consumer token for its development environment. */
async function fresh(): Promise<{ token: string; publish: (doc: Json) => Promise<void>; consumer: (id: string) => Promise<Record<string, unknown> | undefined> }> {
  const slug = `app${++app}`;
  await call("POST", "/api/v1/projects/p/apps", { slug });
  await call("POST", `/api/v1/projects/p/apps/${slug}/schemas`, {
    schema: { type: "object", properties: { port: { type: "integer" }, pw: { type: "string", "x-tallyset-secret": true } } },
    message: "s",
  });
  const { token } = await call<{ token: string }>("POST", `/api/v1/projects/p/apps/${slug}/envs/development/tokens`, { name: "t" });
  const env = `/api/v1/projects/p/apps/${slug}/envs/development`;
  return {
    token,
    publish: async (doc) => void (await call("POST", `${env}/versions`, { content: JSON.stringify(doc), message: "m" })),
    consumer: async (id) => (await call<{ consumers: Record<string, unknown>[] }>("GET", `${env}/consumers`)).consumers.find((c) => c.instance_id === id),
  };
}

async function eventually(what: string, f: () => Promise<boolean> | boolean) {
  const end = Date.now() + 20_000;
  while (!(await f())) {
    if (Date.now() > end) throw new Error(`timed out: ${what}`);
    await new Promise((r) => setTimeout(r, 50));
  }
}

beforeAll(async () => {
  data = mkdtempSync(join(tmpdir(), "tallyset-ts-"));
  const env = { ...process.env, TALLYSET_PASSWORD: "a password long enough" };
  execFileSync(binary(), ["admin", "bootstrap", "--data", data], { env });
  admin = execFileSync(binary(), ["admin", "token", "--data", data, "--username", "admin"], { env }).toString().trim();
  child = spawn(binary(), ["serve", "--listen", `127.0.0.1:${PORT}`, "--data", data], { stdio: "ignore", env: { ...process.env, TALLYSET_LOG: "warn" } });
  await eventually("server up", async () => fetch(`${BASE}/healthz`).then((r) => r.ok, () => false));
  await call("POST", "/api/v1/projects", { slug: "p" });
}, 60_000);

afterAll(async () => {
  child?.kill();
  await new Promise((r) => setTimeout(r, 300));
  rmSync(data, { recursive: true, force: true });
});

describe("Watcher", () => {
  it("applies, confirms, follows new versions", async () => {
    const a = await fresh();
    await a.publish({ port: 1 });
    const seen: Json[] = [];
    const w = new Watcher({ server: BASE, token: a.token, instanceId: "w1", waitSeconds: 2 }, { apply: (d) => void seen.push(d) });
    await w.start();
    await eventually("v1 confirmed", async () => (await a.consumer("w1"))?.head_state === "confirmed");
    await a.publish({ port: 2 });
    await eventually("v2 confirmed", async () => (await a.consumer("w1"))?.running_seq === 2);
    expect(seen).toEqual([{ port: 1 }, { port: 2 }]);
    expect(w.status().running?.seq).toBe(2);
    await w.stop();
  });

  it("reports rejection and failed health checks, and reverts", async () => {
    const a = await fresh();
    await a.publish({ port: 1 });
    const seen: Json[] = [];
    const w = new Watcher(
      { server: BASE, token: a.token, instanceId: "w", waitSeconds: 2 },
      {
        apply(d) {
          if ((d as { port: number }).port === 2) throw new Error("port 2 is reserved");
          seen.push(d);
        },
        confirm(d) {
          if ((d as { port: number }).port === 3) throw new Error("health check failed");
        },
      },
    );
    await w.start();
    await eventually("v1", async () => (await a.consumer("w"))?.head_state === "confirmed");
    await a.publish({ port: 2 });
    await eventually("rejected", async () => (await a.consumer("w"))?.head_state === "rejected");
    expect((await a.consumer("w"))?.head_reason).toBe("port 2 is reserved");
    await a.publish({ port: 3 });
    await eventually("failed", async () => (await a.consumer("w"))?.head_state === "failed");
    await eventually("reverted", () => JSON.stringify(seen.at(-1)) === JSON.stringify({ port: 1 }));
    expect((await a.consumer("w"))?.running_seq).toBe(1);
    await w.stop();
  });

  it("resolves secrets locally and never caches resolved values", async () => {
    const a = await fresh();
    const secrets = mkdtempSync(join(tmpdir(), "ts-secrets-"));
    const cache = mkdtempSync(join(tmpdir(), "ts-cache-"));
    writeFileSync(join(secrets, "db"), "CANARY-ts-hunter2\n");
    await a.publish({ port: 1, pw: "secret://file/db" });
    const seen: Json[] = [];
    const w = new Watcher({ server: BASE, token: a.token, instanceId: "s", waitSeconds: 2, cacheDir: cache, secrets: [fileSecrets(secrets)] }, { apply: (d) => void seen.push(d) });
    await w.start();
    await eventually("confirmed", async () => (await a.consumer("s"))?.head_state === "confirmed");
    expect(seen[0]).toEqual({ port: 1, pw: "CANARY-ts-hunter2" });
    for (const f of readdirSync(cache)) {
      const text = readFileSync(join(cache, f), "utf8");
      expect(text).not.toContain("CANARY");
      expect(text).toContain("secret://file/db");
    }
    await w.stop();
  });

  it("starts from the cache when the server is unreachable", async () => {
    const cache = mkdtempSync(join(tmpdir(), "ts-cache-"));
    await writeCache(cache, "offline", { version_id: 9, seq: 4, content_hash: "sha256:x", schema_version: 1, document: { port: 7 } });
    const seen: Json[] = [];
    const w = new Watcher({ server: "http://127.0.0.1:9", token: "tsc_x", instanceId: "offline", cacheDir: cache, maxBackoffMs: 200 }, { apply: (d) => void seen.push(d) });
    await w.start();
    expect(seen).toEqual([{ port: 7 }]);
    expect(w.status().running?.source).toBe("cache");
    await eventually("error recorded", () => w.status().lastError !== null);
    expect(w.status().connected).toBe(false);
    await w.stop();
  });
});

describe("helpers", () => {
  it("resolves nested references and names unknown providers", async () => {
    const r = [{ provider: "v", resolve: (p: string) => `val-${p}` }];
    expect(await resolveSecrets({ a: "secret://v/x/y", b: ["secret://v/z", 1] }, r)).toEqual({ a: "val-x/y", b: ["val-z", 1] });
    await expect(resolveSecrets("secret://aws/k", r)).rejects.toThrow("aws");
    await expect(resolveSecrets("secret://nope", r)).rejects.toThrow("malformed");
  });

  it("file secrets refuse path escapes", async () => {
    const f = fileSecrets(tmpdir());
    await expect(Promise.resolve(f.resolve("../etc/passwd"))).rejects.toThrow("plain relative path");
    await expect(Promise.resolve(f.resolve("/etc/passwd"))).rejects.toThrow("plain relative path");
  });

  it("a tampered cache is ignored", async () => {
    const dir = mkdtempSync(join(tmpdir(), "ts-cache-"));
    await writeCache(dir, "i", { version_id: 1, seq: 1, content_hash: "h", schema_version: 1, document: { port: 1 } });
    expect((await readCache(dir, "i"))?.document).toEqual({ port: 1 });
    const file = join(dir, readdirSync(dir)[0]!);
    writeFileSync(file, readFileSync(file, "utf8").replace('\\"port\\":1', '\\"port\\":2'));
    expect(await readCache(dir, "i")).toBeNull();
  });
});
