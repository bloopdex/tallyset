// Schema impact, promotion between environments, and publishing against running consumers' schemas.
// Uses its own project so the counts the other specs check stay as they are.
import { expect, test, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { PASSWORD, call, state } from "./server";

const APP = "/api/v1/projects/billing/apps/api";
const SCHEMA = {
  type: "object",
  additionalProperties: false,
  required: ["timeout_ms"],
  properties: {
    timeout_ms: { type: "integer", minimum: 1, maximum: 5000 },
    url: { type: "string", "x-tallyset-scope": "environment" },
  },
};

async function signIn(page: Page) {
  await page.goto("/");
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
}

async function axe(page: Page, where: string) {
  const r = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"]).analyze();
  expect(r.violations.map((v) => `${where}: ${v.id} (${v.nodes.length}) ${v.help}`)).toEqual([]);
}

test("schema impact, promotion and consumer compatibility", async ({ page }) => {
  const { token } = state();
  await call(token, "POST", "/api/v1/projects", { slug: "billing" });
  await call(token, "POST", "/api/v1/projects/billing/apps", { slug: "api" });
  await call(token, "POST", `${APP}/schemas`, { schema: SCHEMA, message: "v1" });
  const publish = (env: string, doc: unknown) => call(token, "POST", `${APP}/envs/${env}/versions`, { content: JSON.stringify(doc), message: "seed" });
  await publish("production", { timeout_ms: 4000, url: "https://prod" });
  await publish("staging", { timeout_ms: 900, url: "https://staging" });
  const { token: fleet } = await call<{ token: string }>(token, "POST", `${APP}/envs/production/tokens`, { name: "fleet" });
  await call(fleet, "POST", "/dist/v1/register", { instance_id: "api-1", schema_version: 1 });

  await signIn(page);

  // A tighter maximum: explained as breaking, and production's current configuration would be invalid.
  await page.goto("/p/billing/api");
  await page.getByText("Push a new schema version").click();
  const tighter = { ...SCHEMA, properties: { ...SCHEMA.properties, timeout_ms: { type: "integer", minimum: 1, maximum: 1000 } } };
  await page.getByLabel("JSON Schema (2020-12, as JSON)").fill(JSON.stringify(tighter, null, 2));
  const impact = page.locator("#schema-impact");
  await expect(impact).toContainText("Breaking");
  await expect(impact).toContainText("/properties/timeout_ms/maximum");
  await expect(impact).toContainText("production #1: would be invalid");
  await expect(impact).toContainText("staging #1: still valid");
  await axe(page, "schema impact");

  // Promote staging into production: shared fields move, the environment-scoped URL stays.
  await page.goto("/p/billing/api/production?tab=promote");
  await expect(page.getByRole("heading", { name: /staging #1 → production \(now #1\)/ })).toBeVisible();
  await expect(page.getByText("Kept from production")).toContainText("/url");
  await expect(page.getByRole("list", { name: "Running instances" })).toContainText("1 running instance built for schema v1 (api-1) accept it");
  await axe(page, "promote");
  await page.getByLabel("Message (why this change)").fill("ship the faster timeout");
  await page.getByRole("button", { name: "Promote to production" }).click();
  await expect(page.getByText("Current version").locator("..")).toContainText("#2");
  await page.goto("/p/billing/api/production?tab=versions");
  await expect(page.getByText("from staging #1")).toBeVisible();
  const v2 = await call<{ document: unknown }>(token, "GET", `${APP}/envs/production/versions/2`);
  expect(v2.document).toEqual({ timeout_ms: 900, url: "https://prod" });

  // Schema v2 adds a field; the running instance (built for v1) would refuse a document that uses it.
  await call(token, "POST", `${APP}/schemas`, {
    schema: { ...SCHEMA, properties: { ...SCHEMA.properties, region: { type: "string" } } },
    message: "v2: region",
  });
  await page.goto("/p/billing/api/production?tab=publish");
  const editor = page.getByLabel("Document");
  await expect(editor).toHaveValue(/"timeout_ms": 900/);
  await editor.fill(JSON.stringify({ timeout_ms: 900, url: "https://prod", region: "eu" }, null, 2));
  const validation = page.locator("#validation");
  await expect(validation).toContainText("Valid.");
  await expect(validation).toContainText("1 running instance built for schema v1 (api-1) would refuse it");
  await page.getByLabel("Message (why this change)").fill("add region");
  const button = page.getByRole("button", { name: "Publish", exact: true });
  await expect(button).toBeDisabled();
  await axe(page, "publish with incompatible consumers");
  await page.getByLabel(/Publish anyway/).check();
  await expect(button).toBeEnabled();
  await button.click();
  await expect(page.getByText("Current version").locator("..")).toContainText("#3");
});
