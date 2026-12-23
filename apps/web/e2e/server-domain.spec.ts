import { expect, test } from "@playwright/test";
import {
  EMAIL,
  PASSWORD,
  collectProblems,
  expectNoHorizontalOverflow,
  snapshot,
} from "./support";

test("the owner manages addresses under the server domain", async ({ page }) => {
  const problems = collectProblems(page);
  const button = (name: string) => page.getByRole("button", { name, exact: true });

  await page.goto("/domains");
  await page.getByLabel("Email").fill(EMAIL);
  await page.getByLabel("Password").fill(PASSWORD);
  await button("Sign in").click();
  const server = page.getByRole("region", { name: "Server domain" });
  await expect(server).toContainText("Ready");
  await expect(server.getByLabel("Server domain")).toHaveValue("firma.test");
  await expect(server).toContainText("The panel is private");
  await button("Make the panel public").click();
  await expect(server.getByRole("alert")).toContainText("Turn on two-factor login");
  await snapshot(page, "server-domain");

  await page.getByRole("link", { name: "web.firma.test", exact: true }).click();
  const visibility = page.getByRole("region", { name: "Visibility" });
  await expect(visibility.getByRole("heading", { name: "Public" })).toBeVisible();
  await expect(button("Remove domain")).toHaveCount(0);
  await button("Hide from the internet").click();
  await expect(visibility.getByRole("heading", { name: "Not public" })).toBeVisible();
  await expect(page.getByRole("region", { name: "web.firma.test" })).toHaveCount(0);
  await button("Make public").click();
  await expect(
    page.getByRole("region", { name: "web.firma.test", exact: true }),
  ).toContainText("Live with HTTPS", { timeout: 30_000 });
  await snapshot(page, "visibility");

  await page.getByRole("link", { name: "Environment" }).click();
  const addresses = page.getByRole("region", { name: "Addresses" });
  await expect(addresses).toContainText("DEPLY_URL_API");
  await expect(addresses).toContainText("https://api-web.firma.test");
  await snapshot(page, "address-variables");

  await page.goto("/applications/new");
  await page.getByLabel("Name", { exact: true }).fill("notes");
  const isPublic = page.getByLabel("Public at notes.firma.test right after deployment");
  await expect(isPublic).toBeChecked();
  await expect(page.getByRole("complementary").last()).toContainText("notes.firma.test");
  await isPublic.uncheck();
  await expect(page.getByRole("complementary").last()).not.toContainText("notes.firma.test");

  await page.goto("/domains");
  await server.getByLabel("Server domain").fill("https://Other.test/");
  await button("Save domain").click();
  await expect(server).toContainText("Waiting for DNS");
  await expect(server).toContainText("*.other.test");
  await expect(page.getByRole("link", { name: "web.other.test", exact: true })).toBeVisible();
  await page.setViewportSize({ width: 390, height: 844 });
  await expectNoHorizontalOverflow(page);
  await snapshot(page, "phone-server-domain");
  await button("Remove server domain").click();
  await expect(server).toContainText("Every address under this domain stops working.");
  await button("Remove and hide the applications").click();
  await expect(server.getByLabel("Server domain")).toHaveValue("");
  await snapshot(page, "test-address");
  await button("Use the test address").click();
  await expect(server.getByLabel("Server domain")).toHaveValue("203-0-113-10.sslip.io");
  await expectNoHorizontalOverflow(page);
  expect(problems).toEqual([]);
});
