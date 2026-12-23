import { expect, test } from "@playwright/test";
import {
  EMAIL,
  PASSWORD,
  collectProblems,
  expectNoHorizontalOverflow,
  snapshot,
} from "./support";

test("the owner backs up an application", async ({ page }) => {
  const problems = collectProblems(page);
  const button = (name: string | RegExp) => page.getByRole("button", { name, exact: true });

  await page.goto("/applications");
  await page.getByLabel("Email").fill(EMAIL);
  await page.getByLabel("Password").fill(PASSWORD);
  await button("Sign in").click();
  await page.getByRole("link", { name: "web", exact: true }).click();
  await page.getByRole("link", { name: "Backups" }).click();
  await expect(page.getByText("A backup contains: files kept next to")).toBeVisible();
  await expect(page.getByText("/tmp/deply-e2e-outside")).toBeVisible();

  await test.step("makes and downloads a backup", async () => {
    const before = await page.getByText("Manual").count();
    await button("Back up now").click();
    await expect(page.getByText("Manual")).toHaveCount(before + 1);
    await expect(button("Back up now")).toBeEnabled({ timeout: 60_000 });
    const download = page.waitForEvent("download");
    await page
      .getByRole("link", { name: /^Download backup from/ })
      .first()
      .click();
    const file = await download;
    expect(file.suggestedFilename()).toMatch(/^web-.*\.tar$/);
    expect(await file.failure()).toBeNull();
    await snapshot(page, "application-backups");
  });

  await test.step("restores it", async () => {
    await page
      .getByRole("button", { name: /^Restore backup from/ })
      .first()
      .click();
    await expect(page.getByRole("dialog")).toContainText("The application is stopped until");
    await button("Restore backup").click();
    await expect(page.getByRole("dialog")).toBeHidden();
    await expect(page.getByText("The backup is being restored.")).toBeVisible();
    await expect(page.getByText("The backup is being restored.")).toBeHidden({ timeout: 90_000 });
    await expect(page.getByRole("alert")).toBeHidden();
  });

  await test.step("works in Polish and on a phone", async () => {
    await button("Polski").click();
    await expect(page.getByRole("heading", { name: "Kopie zapasowe" })).toBeVisible();
    await page.setViewportSize({ width: 390, height: 844 });
    await expectNoHorizontalOverflow(page);
    await snapshot(page, "phone-application-backups-pl");
  });

  expect(problems).toEqual([]);
});
