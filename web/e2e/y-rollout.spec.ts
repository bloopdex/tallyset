// Progressive rollouts from the dashboard: start one from the publish form, watch it, pause, resume, abort.
// Uses its own project so the counts the other specs check stay as they are.
import { expect, test, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { PASSWORD, call, state } from "./server";

const APP = "/api/v1/projects/ledger/apps/api";

async function signIn(page: Page) {
  await page.goto("/");
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
}

test("a rollout started, paused, resumed and aborted from the dashboard", async ({ page }) => {
  const { token } = state();
  await call(token, "POST", "/api/v1/projects", { slug: "ledger" });
  await call(token, "POST", "/api/v1/projects/ledger/apps", { slug: "api" });
  await call(token, "POST", `${APP}/schemas`, { schema: { type: "object", properties: { timeout_ms: { type: "integer" } } }, message: "v1" });
  await call(token, "POST", `${APP}/envs/development/versions`, { content: '{"timeout_ms": 500}', message: "first" });
  const { token: fleet } = await call<{ token: string }>(token, "POST", `${APP}/envs/development/tokens`, { name: "fleet" });
  await call(fleet, "POST", "/dist/v1/register", { instance_id: "api-1", schema_version: 1 });

  await signIn(page);
  await page.goto("/p/ledger/api/development?tab=publish");
  await page.getByLabel("Document").fill('{"timeout_ms": 900}');
  await page.getByLabel("Message (why this change)").fill("slower");
  await page.getByLabel(/Roll out gradually/).check();
  await page.getByLabel("Steps (% of instances)").fill("50, 100");
  await page.getByLabel("Hold each step (minutes)").fill("60");
  await page.getByRole("button", { name: "Start rollout" }).click();

  // The rollouts tab: the new version to half of the eligible instances, the current version unchanged.
  await expect(page.getByRole("tab", { name: "Rollouts" })).toHaveAttribute("aria-selected", "true");
  const item = page.getByRole("listitem").filter({ hasText: "Rollout 1" });
  await expect(item).toContainText("running");
  await expect(item).toContainText("#2 from #1");
  await expect(item).toContainText("Step 1 of 2: 50% of eligible instances");
  await expect(item).toContainText("of 1 eligible instances told #2");
  await expect(page.locator(".env-summary")).toContainText("#1");
  const r = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"]).analyze();
  expect(r.violations.map((v) => `rollouts: ${v.id} (${v.nodes.length}) ${v.help}`)).toEqual([]);

  // Publishing directly is refused while it runs.
  await page.getByRole("tab", { name: "Publish" }).click();
  await page.getByLabel("Message (why this change)").fill("meanwhile");
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("rollout #1 is running here");

  await page.getByRole("tab", { name: "Rollouts" }).click();
  await item.getByRole("button", { name: "Pause" }).click();
  await expect(item).toContainText("paused");
  await item.getByRole("button", { name: "Resume" }).click();
  await expect(item).toContainText("running");
  await item.getByRole("button", { name: "Abort" }).click();
  await expect(item).toContainText("aborted");
  await expect(item).toContainText("Everyone returned to #1's content as #3");
  await expect(item.getByRole("button")).toHaveCount(0);
});

test("a maintainer starts a rollout in a protected environment and someone else approves it", async ({ page }) => {
  const { token } = state();
  await call(token, "POST", `${APP}/envs/production/versions`, { content: '{"timeout_ms": 500}', message: "first" });
  await call(token, "POST", "/api/v1/users", { username: "maint-mo", password: "a long enough password" });
  await call(token, "PUT", "/api/v1/projects/ledger/members/maint-mo", { role: "maintainer" });

  await page.goto("/");
  await page.getByLabel("Username").fill("maint-mo");
  await page.getByLabel("Password").fill("a long enough password");
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
  await page.goto("/p/ledger/api/production?tab=publish");
  await expect(page.getByRole("tab", { name: "Promote" })).toHaveCount(0);
  await expect(page.getByLabel(/Roll out gradually/)).toBeChecked();
  await expect(page.getByLabel(/Roll out gradually/)).toBeDisabled();
  await page.getByLabel("Document").fill('{"timeout_ms": 800}');
  await page.getByLabel("Message (why this change)").fill("needs approval");
  await page.getByRole("button", { name: "Start rollout" }).click();

  const item = page.getByRole("listitem").filter({ hasText: "needs approval" });
  await expect(item).toContainText("waiting for approval");
  // A maintainer cannot approve; an approver other than its creator does.
  await item.getByRole("button", { name: "Approve" }).click();
  await expect(item.getByRole("alert")).toBeVisible();
  const { rollouts } = await call<{ rollouts: { id: number }[] }>(token, "GET", `${APP}/envs/production/rollouts`);
  await call(token, "POST", `${APP}/envs/production/rollouts/${rollouts[0]!.id}/approve`, {});
  await expect(item).toContainText("running");
});
