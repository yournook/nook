import { expect, test } from "@playwright/test";

test.beforeEach(async ({ page }) => {
  await page.goto("/login");
});

test("shows the form", async ({ page }) => {
  await expect(page).toHaveTitle(/Sign in/);
  await expect(page.getByLabel("Password")).toBeVisible();
});

test.describe("with an account", () => {
  test.use({ storageState: "user.json" });

  test("goes to the start page", async ({ page }) => {
    await test.step("sign in", async () => {
      await page.getByRole("button", { name: "Sign in" }).click();
    });
    await expect(page).toHaveURL("/");
  });

  test("can sign out", async ({ page }) => {
    await page.getByRole("link", { name: "Sign out" }).click();
    await expect(page).toHaveURL("/login");
  });
});
