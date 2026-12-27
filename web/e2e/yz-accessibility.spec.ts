// Every page, in the light and the dark color scheme, against WCAG 2.1 AA (axe). Runs after the other
// specs, so the pages hold their data: adoption, versions, schema impact, rollouts.
import { expect, test } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { PASSWORD } from "./server";

const PAGES = [
  "/",
  "/p/shop",
  "/p/shop/checkout",
  "/p/shop/checkout/development",
  "/p/shop/checkout/development?tab=versions",
  "/p/shop/checkout/development?tab=publish",
  "/p/shop/checkout/development?tab=tokens",
  "/p/billing/api/production?tab=promote",
  "/p/ledger/api/development?tab=rollouts",
  "/p/ledger/api/production?tab=rollouts",
  "/audit",
  "/account",
  "/users",
  "/no-such-page",
];

for (const scheme of ["light", "dark"] as const) {
  test(`every page meets WCAG 2.1 AA in the ${scheme} scheme`, async ({ page }) => {
    await page.emulateMedia({ colorScheme: scheme });
    await page.goto("/");
    await page.getByLabel("Username").fill("admin");
    await page.getByLabel("Password").fill(PASSWORD);
    await page.getByRole("button", { name: "Sign in" }).click();
    await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
    const problems: string[] = [];
    for (const path of PAGES) {
      await page.goto(path);
      await page.waitForLoadState("networkidle");
      await expect(page.getByText("Loading", { exact: false })).toHaveCount(0);
      const r = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"]).analyze();
      problems.push(...r.violations.map((v) => `${path}: ${v.id} (${v.nodes.length}) ${v.help} ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`));
    }
    expect(problems).toEqual([]);
  });
}
