// The published entry points, as applications load them (run `npm run build` first). CommonJS
// applications (NestJS, Jest) need `require`; found by dogfooding.
import { createRequire } from "node:module";
import { expect, it } from "vitest";

// By name and at run time: the built package, not the sources (typechecking runs before the build).
const name = "@tallyset/sdk";

it("loads through both require and import", async () => {
  const cjs = createRequire(import.meta.url)(name);
  const esm = (await import(name)) as typeof cjs;
  for (const m of [cjs, esm]) {
    expect(typeof m.Watcher).toBe("function");
    expect(typeof m.envSecrets.resolve).toBe("function");
  }
});
