import { expect, test } from "@playwright/test";
import {
  EMAIL,
  PASSWORD,
  collectProblems,
  environment,
  expectNoHorizontalOverflow,
  snapshot,
} from "./support";

test("the owner manages logins to private registries", async ({ page }) => {
  const problems = collectProblems(page);
  const button = (name: string) => page.getByRole("button", { name });
  const registry = environment("DEPLY_E2E_REGISTRY");
  const save = async (host: string, password: string) => {
    await page.getByLabel("Registry address").fill(host);
    await page.getByLabel("User name").fill("robot");
    await page.getByLabel("Password or token").fill(password);
    await button("Save login").click();
    await expect(page.getByLabel("Password or token")).toHaveValue("");
  };

  await page.goto("/registries");
  await page.getByLabel("Email").fill(EMAIL);
  await page.getByLabel("Password").fill(PASSWORD);
  await button("Sign in").click();

  await save("docker.io", "token");
  await save(registry, environment("DEPLY_E2E_REGISTRY_PASSWORD"));
  await expect(page.getByRole("listitem")).toHaveCount(2);
  await snapshot(page, "registries");
  await expectNoHorizontalOverflow(page);
  await button("Remove docker.io").click();
  await expect(page.getByRole("listitem")).toHaveCount(1);
  await expect(page.getByRole("listitem")).toContainText(registry);

  expect(problems).toEqual([]);
});
