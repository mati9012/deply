import { expect, test } from "@playwright/test";
import {
  EMAIL,
  PASSWORD,
  collectProblems,
  expectNoHorizontalOverflow,
  snapshot,
} from "./support";

test("the owner manages databases", async ({ page }) => {
  const problems = collectProblems(page);
  const heading = (name: string) => page.getByRole("heading", { level: 1, name });
  const button = (name: string | RegExp) => page.getByRole("button", { name, exact: true });

  await page.goto("/databases");
  await page.getByLabel("Email").fill(EMAIL);
  await page.getByLabel("Password").fill(PASSWORD);
  await button("Sign in").click();

  await test.step("creates a database", async () => {
    await page.getByRole("link", { name: "Create database" }).click();
    await page.getByLabel("Project").selectOption("shop");
    await page.getByLabel("Name", { exact: true }).fill("audit-db");
    await snapshot(page, "database-create");
    await button("Create database").click();
    await expect(heading("audit-db")).toBeVisible();
    await expect(page.getByText("Running", { exact: true })).toBeVisible();
    await expect(page.getByText("No backups yet.")).toBeVisible();
    await button("Back up now").click();
    await expect(page.getByText("Manual")).toBeVisible();
    await expect(button("Back up now")).toBeEnabled();
  });

  await test.step("connects an application", async () => {
    await button("Connect web").click();
    await expect(button("Disconnect web")).toBeVisible();
    await page.getByRole("link", { name: "Databases" }).click();
    await page.getByRole("link", { name: "shop-db" }).click();
    await button("Connect web").click();
    await expect(
      page.getByRole("alert").filter({ hasText: "already has DATABASE_URL" }),
    ).toBeVisible();
    await page.getByRole("link", { name: "web", exact: true }).click();
    await expect(page.getByRole("region", { name: "Traffic" })).toContainText("audit-db");
    await snapshot(page, "database-traffic");
    await page.getByRole("link", { name: "Environment" }).click();
    await expect(page.getByText("Set by audit-db, updates by itself")).toBeVisible();
    await expect(page.getByText("Restart application?")).toBeVisible();
    await snapshot(page, "database-environment");
  });

  await test.step("restores a backup", async () => {
    await page.goto("/databases");
    await page.getByRole("link", { name: "audit-db" }).click();
    await page.getByRole("button", { name: /^Restore backup from/ }).click();
    await expect(page.getByRole("dialog")).toContainText("The current data is backed up first");
    await snapshot(page, "database-restore");
    await button("Restore backup").click();
    await expect(page.getByRole("dialog")).toBeHidden();
    await expect(page.getByText("Before a restore")).toBeVisible();
    await expect(page.getByText("Running", { exact: true })).toBeVisible();
    await expect(page.getByRole("alert")).toBeHidden();
    await expect(page.getByRole("img", { name: /of available storage used/ })).toBeVisible();
    await snapshot(page, "database");
  });

  await test.step("works in Polish and on a phone", async () => {
    await button("Polski").click();
    await expect(page.getByText("Połączone aplikacje")).toBeVisible();
    await page.setViewportSize({ width: 390, height: 844 });
    await expectNoHorizontalOverflow(page);
    await snapshot(page, "phone-database-pl");
    await page.goto("/");
    await expect(page.getByRole("row", { name: /audit-db/ })).toContainText("Działa");
    await expect(page.getByText(/3 aplikacje i 2 bazy danych/)).toBeVisible();
    await expectNoHorizontalOverflow(page);
    await page.setViewportSize({ width: 1360, height: 770 });
    await snapshot(page, "overview-databases-pl");
    await page.goto("/databases/new");
    await expect(heading("Utwórz bazę danych")).toBeVisible();
  });

  await test.step("deletes a database that no application uses", async () => {
    await page.goto("/databases");
    await page.getByRole("link", { name: "audit-db" }).click();
    await button("Usuń").click();
    await page.getByLabel("Wpisz audit-db, aby potwierdzić").fill("audit-db");
    await button("Usuń na zawsze").click();
    await expect(page.getByRole("alert")).toContainText("Najpierw rozłącz");
    await button("Anuluj").click();
    await button("Rozłącz web").click();
    await expect(button("Połącz web")).toBeVisible();
    await button("Usuń").click();
    await page.getByLabel("Wpisz audit-db, aby potwierdzić").fill("audit-db");
    await button("Usuń na zawsze").click();
    await expect(heading("Bazy danych")).toBeVisible();
    await expect(page.getByRole("link", { name: "audit-db" })).toBeHidden();
  });

  expect(problems).toEqual([]);
});
