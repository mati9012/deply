import { expect, test } from "@playwright/test";
import {
  EMAIL,
  PASSWORD,
  collectProblems,
  expectNoHorizontalOverflow,
  snapshot,
} from "./support";

test("the owner connects domains", async ({ page, context }) => {
  const problems = collectProblems(page);
  const button = (name: string) => page.getByRole("button", { name, exact: true });
  await context.grantPermissions(["clipboard-read", "clipboard-write"]);

  await page.goto("/domains");
  await page.getByLabel("Email").fill(EMAIL);
  await page.getByLabel("Password").fill(PASSWORD);
  await button("Sign in").click();
  await expect(page.getByRole("row", { name: /shop\.example\.test/ })).toContainText(
    "Live with HTTPS",
  );
  await page.getByRole("link", { name: "shop.example.test" }).click();
  await expect(page.getByRole("region", { name: "shop.example.test" })).toContainText(
    "It renews by itself.",
  );

  await page.getByLabel("Address").fill("https://Blog.Example.test/about");
  await button("Add domain").click();
  const waiting = page.getByRole("region", { name: "blog.example.test" });
  await expect(waiting).toContainText("Waiting for DNS");
  await expect(waiting).toContainText("203.0.113.10");
  await expect(waiting.locator("[aria-current=step]")).toContainText("Not found yet");
  await waiting.getByRole("button", { name: "Copy" }).click();
  await expect(waiting.getByRole("button", { name: "Copied" })).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe("203.0.113.10");
  await snapshot(page, "domains");

  await page.getByLabel("Address").fill("blog.example.test");
  await button("Add domain").click();
  await expect(page.getByRole("alert")).toContainText("already in use");
  await waiting.getByRole("button", { name: "Check now" }).click();
  await expect(waiting.getByRole("button", { name: "Check now" })).toBeEnabled();
  await page.setViewportSize({ width: 390, height: 844 });
  await expectNoHorizontalOverflow(page);
  await snapshot(page, "phone-domains");
  await waiting.getByRole("button", { name: "Remove domain" }).click();
  await expect(waiting).toBeHidden();

  await page.goto("/applications/new");
  await expect(page.getByLabel("Address")).toBeVisible();
  await expectNoHorizontalOverflow(page);
  expect(problems).toEqual([]);
});
