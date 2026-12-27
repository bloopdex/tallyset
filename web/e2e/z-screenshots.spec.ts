// Documentation screenshots (docs/images). Runs only with TALLYSET_SCREENSHOTS=1; named to run after workflow.spec.ts,
// whose counts it would change.
import { expect, test } from "@playwright/test";
import { join } from "node:path";
import { PASSWORD, instance, state } from "./server";

const out = join(import.meta.dirname, "..", "..", "docs", "images");

test.skip(!process.env.TALLYSET_SCREENSHOTS, "set TALLYSET_SCREENSHOTS=1 to refresh docs/images");

test("screenshots", async ({ page }) => {
  const { consumer } = state();
  // A small fleet in a realistic mix of states.
  for (const [id, states, reason] of [
    ["checkout-5", ["delivered", "applied", "confirmed"]],
    ["checkout-6", ["delivered", "applied", "confirmed"]],
    ["checkout-7", ["delivered", "applied", "failed"], "health check: p99 latency 2.4 s above the 1 s budget"],
    ["checkout-8", ["delivered", "applied"]],
  ] as [string, string[], string?][]) {
    await instance(consumer, id, states, reason);
  }
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/");
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
  await page.screenshot({ path: join(out, "overview.png") });
  await page.goto("/p/shop/checkout/development");
  await expect(page.getByRole("row", { name: /checkout-7/ })).toBeVisible();
  await page.screenshot({ path: join(out, "consumers.png"), fullPage: true });
  await page.goto("/p/shop/checkout/development?tab=publish");
  await page.getByLabel("Document").fill('{\n  "timeout_ms": 50,\n  "api_key": "plain"\n}');
  await expect(page.locator("#validation")).toContainText("Not valid");
  await page.screenshot({ path: join(out, "publish.png"), fullPage: true });
});
