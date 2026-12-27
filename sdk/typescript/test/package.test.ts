// The published entry points, as applications load them (run `npm run build` first). CommonJS
// applications (NestJS, Jest) need `require`; found by dogfooding.
import { createRequire } from "node:module";
import { expect, it } from "vitest";

it("loads through both require and import", async () => {
  const cjs = createRequire(import.meta.url)("@tallyset/sdk");
  const esm = await import("@tallyset/sdk");
  for (const m of [cjs, esm]) {
    expect(typeof m.Watcher).toBe("function");
    expect(typeof m.envSecrets.resolve).toBe("function");
  }
});
