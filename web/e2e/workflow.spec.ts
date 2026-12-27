import { expect, test, type Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { PASSWORD, call, instance, state } from "./server";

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

test("wrong password is refused with a message", async ({ page }) => {
  await page.goto("/");
  await axe(page, "login");
  await page.getByLabel("Username").fill("admin");
  await page.getByLabel("Password").fill("not the password at all");
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("alert")).toContainText("wrong username or password");
});

test("overview answers which instances run what, and why some do not", async ({ page }) => {
  await signIn(page);
  await expect(page.getByText(/4 consumers across 1 project/)).toBeVisible();
  await expect(page.getByText(/1 need attention/)).toBeVisible();
  await expect(page.getByRole("img", { name: /Version 1: 1 confirmed, 1 applied, 1 delivered, 1 rejected of 4/ })).toBeVisible();
  await axe(page, "overview");

  await page.getByRole("link", { name: "checkout in development" }).click();
  await expect(page.getByRole("heading", { name: /checkout in development/ })).toBeVisible();
  const rejected = page.getByRole("row", { name: /checkout-3/ });
  await expect(rejected).toContainText("Rejected");
  await expect(rejected).toContainText("pool size 3 is below the minimum of 4");
  await axe(page, "consumers");
  await page.getByRole("tab", { name: "Consumers" }).focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByRole("tab", { name: "Versions" })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByRole("tab", { name: "Versions" })).toBeFocused();
  await page.keyboard.press("ArrowLeft");

  await page.getByLabel("Show").selectOption("rejected");
  await expect(page.getByRole("row")).toHaveCount(2); // header + checkout-3

  await page.getByLabel("Show").selectOption("");
  await page.getByRole("link", { name: "checkout-3" }).click();
  await expect(page.getByRole("heading", { name: "checkout-3" })).toBeVisible();
  const log = page.getByRole("table").last();
  await expect(log).toContainText("Rejected");
  await expect(log).toContainText("pool size 3 is below the minimum");
  await axe(page, "consumer detail");
});

test("publish validates live, refuses stale edits, and consumers move to pending", async ({ page }) => {
  const { token } = state();
  await signIn(page);
  await page.goto("/p/shop/checkout/development?tab=publish");
  const editor = page.getByLabel("Document");
  await expect(editor).toHaveValue(/"timeout_ms": 2500/);
  await axe(page, "publish");

  // A secret field with a plain value: refused, and the value never appears in the diagnostics.
  const canary = "CANARY-plaintext-9f2c";
  await editor.fill(JSON.stringify({ timeout_ms: 50, api_key: canary }, null, 2));
  const validation = page.locator("#validation");
  await expect(validation).toContainText("Not valid");
  await expect(validation).toContainText("/timeout_ms");
  await expect(validation).toContainText("/api_key");
  await expect(validation).not.toContainText(canary);
  await expect(page.getByRole("button", { name: "Publish" })).toBeDisabled();

  await editor.fill(JSON.stringify({ timeout_ms: 4000, retries: 3, api_key: "secret://vault/checkout/api" }, null, 2));
  await expect(validation).toContainText("Valid.");
  await page.getByLabel("Message (why this change)").fill("slower upstream");
  await page.getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText("Current version").locator("..")).toContainText("#2");
  await expect(page.getByRole("img", { name: /Version 2: 4 pending of 4/ })).toBeVisible();

  // Someone else publishes while this editor is open: this publish is refused, not silently overwriting.
  await page.goto("/p/shop/checkout/development?tab=publish");
  await expect(editor).toHaveValue(/4000/);
  await call(token, "POST", "/api/v1/projects/shop/apps/checkout/envs/development/versions", {
    content: JSON.stringify({ timeout_ms: 4500, retries: 3, api_key: "secret://vault/checkout/api" }),
    message: "colleague's change",
  });
  await editor.fill(JSON.stringify({ timeout_ms: 5000, retries: 3, api_key: "secret://vault/checkout/api" }, null, 2));
  await expect(validation).toContainText("Valid.");
  await page.getByLabel("Message (why this change)").fill("my change");
  await page.getByRole("button", { name: "Publish" }).click();
  await expect(page.getByRole("alert")).toContainText("Someone published #3 while you were editing");
});

test("history shows masked diffs, and rollback publishes a new version that instances adopt", async ({ page }) => {
  const { consumer } = state();
  await signIn(page);
  await page.goto("/p/shop/checkout/development?tab=versions");
  await axe(page, "versions");
  await page.getByRole("button", { name: "#2", exact: true }).click();
  await expect(page.getByText("/timeout_ms")).toBeVisible();
  await expect(page.getByText("2500")).toBeVisible();
  await page.getByRole("button", { name: "#2", exact: true }).click();

  await page.getByRole("button", { name: "#1", exact: true }).click();
  await page.getByRole("button", { name: "Publish #1's content again" }).click();
  await expect(page.getByText("rollback to #1")).toBeVisible();

  // An instance picks the rollback up and confirms it.
  await instance(consumer, "checkout-1", ["delivered", "applied", "confirmed"]);
  await page.goto("/p/shop/checkout/development");
  await expect(page.getByRole("row", { name: /checkout-1/ })).toContainText("Confirmed");
  await expect(page.getByRole("row", { name: /checkout-1/ })).toContainText("#4");
});

test("tokens, audit, account and users pages work and are accessible", async ({ page }) => {
  await signIn(page);
  await page.goto("/p/shop/checkout/development?tab=tokens");
  await page.getByLabel("Token name").fill("canary-fleet");
  await page.getByRole("button", { name: "Create token" }).click();
  await expect(page.locator("code.token")).toHaveText(/^tsc_[0-9a-f]{64}$/);
  await axe(page, "tokens");

  await page.getByRole("link", { name: "Audit" }).click();
  await expect(page.getByRole("cell", { name: "version.rolled_back" })).toBeVisible();
  await axe(page, "audit");

  await page.getByRole("link", { name: "Users" }).click();
  await page.getByLabel("Username").fill("viewer-vic");
  await page.getByLabel("Initial password").fill("a long enough password");
  await page.getByRole("button", { name: "Create user" }).click();
  await expect(page.getByRole("cell", { name: "viewer-vic", exact: true })).toBeVisible();
  await axe(page, "users");

  await page.getByRole("link", { name: "Account" }).click();
  await axe(page, "account");
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByRole("button", { name: "Sign in" })).toBeVisible();
});

test("a viewer sees adoption but cannot publish", async ({ page }) => {
  const { token } = state();
  await call(token, "PUT", "/api/v1/projects/shop/members/viewer-vic", { role: "viewer" });
  await page.goto("/");
  await page.getByLabel("Username").fill("viewer-vic");
  await page.getByLabel("Password").fill("a long enough password");
  await page.getByRole("button", { name: "Sign in" }).click();
  await expect(page.getByRole("heading", { name: "Overview" })).toBeVisible();
  await page.goto("/p/shop/checkout/development");
  await expect(page.getByRole("tab", { name: "Consumers" })).toBeVisible();
  await expect(page.getByRole("tab", { name: "Publish" })).toHaveCount(0);
  await expect(page.getByRole("link", { name: "Users" })).toHaveCount(0);
});
