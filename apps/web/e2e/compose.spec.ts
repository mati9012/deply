import { expect, test } from "@playwright/test";
import {
  EMAIL,
  PASSWORD,
  collectProblems,
  expectNoHorizontalOverflow,
  snapshot,
} from "./support";

test("the owner deploys a Compose file", async ({ page }) => {
  const problems = collectProblems(page);
  const heading = (name: string | RegExp) => page.getByRole("heading", { name });
  const button = (name: string | RegExp) => page.getByRole("button", { name });

  await page.goto("/applications/new");
  await page.getByLabel("Email").fill(EMAIL);
  await page.getByLabel("Password").fill(PASSWORD);
  await button("Sign in").click();

  await test.step("shows what a file may not do", async () => {
    await page.getByLabel("Project name").fill("shop");
    await page.getByLabel("Name", { exact: true }).fill("web");
    await page.getByLabel("Repository", { exact: true }).fill("https://github.com/user/unsafe");
    await expect(page.getByLabel("Main service")).toBeHidden();
    await page.getByText("Docker Compose").click();
    await expect(page.getByRole("radio", { name: /Docker Compose/ })).toBeChecked();
    await expect(page.getByLabel("Main service")).toBeVisible();
    await page.getByLabel("Memory").selectOption("256");
    await snapshot(page, "compose-create");
    await button("Deploy").click();
    await expect(heading("The Compose file cannot be used.")).toBeVisible();
    await expect(page.getByText("web: privileged is not supported.", { exact: true })).toBeVisible();
    await snapshot(page, "compose-rejected");
  });

  await test.step("deploys several services", async () => {
    await page.getByRole("link", { name: "Change settings" }).click();
    await expect(page.getByRole("radio", { name: /Docker Compose/ })).toBeChecked();
    await page.getByLabel("Repository", { exact: true }).fill("user/shop");
    await page.getByLabel("Main service").fill("web");
    await button("Save").click();
    await expect(page.getByRole("status")).toBeVisible();
    await page.getByRole("link", { name: "Environment" }).click();
    await button("Add secret").click();
    await page.getByLabel("Secret name").fill("DB_PASSWORD");
    await page.getByLabel("Secret value").fill("browser-secret");
    await button("Save").click();
    await expect(page.getByText("DB_PASSWORD")).toBeVisible();
    await button("Deploy").click();
    await expect(heading("v0.1.1 is live")).toBeVisible({ timeout: 120_000 });
  });

  await test.step("shows the services and their logs", async () => {
    await page.goto("/applications");
    await page.getByRole("link", { name: "web", exact: true }).first().click();
    const services = page.getByRole("region", { name: "Services" });
    await expect(services.getByText("Main, has the address")).toBeVisible();
    await expect(services.getByText("Private, keeps data")).toBeVisible();
    await expect(services.getByText("Healthy")).toBeVisible();
    await snapshot(page, "compose-services");
    await page.getByRole("link", { name: "Logs" }).click();
    await expect(page.getByText("worker | hello").first()).toBeVisible();
    await expect(page.getByText(/db \| /).first()).toBeVisible();
    await expect(page.getByText("browser-secret")).toHaveCount(0);
  });

  await test.step("works in Polish on a phone", async () => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.getByRole("link", { name: "Overview" }).last().click();
    await button("Menu").click();
    await button("Polski").click();
    await button("Zamknij menu").click();
    await expect(page.getByRole("region", { name: "Usługi" })).toBeVisible();
    await expectNoHorizontalOverflow(page);
    await snapshot(page, "compose-phone-pl");
  });

  expect(problems).toEqual([]);
});
