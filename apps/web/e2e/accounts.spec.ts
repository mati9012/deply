import { type Page, expect, test } from "@playwright/test";
import {
  EMAIL,
  PASSWORD,
  codeAfter,
  collectProblems,
  environment,
  expectNoHorizontalOverflow,
  snapshot,
} from "./support";

const FRIEND = "friend@example.test";
const FRIEND_PASSWORD = "a friendly horse staple";
const PHONE = { width: 390, height: 844 };

const heading = (page: Page, name: string) => page.getByRole("heading", { level: 1, name });
const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });

async function signIn(page: Page, email: string, password: string) {
  await page.getByLabel("Email").fill(email);
  await page.getByLabel("Password").fill(password);
  await button(page, "Sign in").click();
}

test("the owner gives another person access", async ({ page, browser }) => {
  const problems = collectProblems(page);
  await page.goto("/accounts");
  await signIn(page, EMAIL, PASSWORD);

  await test.step("creates the account with the password of the owner", async () => {
    await expect(heading(page, "Accounts")).toBeVisible();
    await page.getByLabel("Email").fill(FRIEND);
    await page.getByLabel("Password for this person").fill(FRIEND_PASSWORD);
    await page.getByLabel("Your password").fill("wrong horse battery staple");
    await button(page, "Create account").click();
    await expect(page.getByRole("alert")).toContainText("password is wrong");
    await page.getByLabel("Your password").fill(PASSWORD);
    await button(page, "Create account").click();
    await expect(page.getByRole("status")).toContainText(FRIEND);
    await expect(page.getByText("Has not turned on two-factor login yet")).toBeVisible();
    await snapshot(page, "accounts");
  });

  const context = await browser.newContext({ baseURL: environment("DEPLY_E2E_URL"), locale: "en-US" });
  const friend = await context.newPage();
  const friendProblems = collectProblems(friend);
  await test.step("the person has to turn on two-factor login", async () => {
    await friend.goto("/applications");
    await signIn(friend, FRIEND, FRIEND_PASSWORD);
    await expect(heading(friend, "One more step")).toBeVisible();
    await expect(friend.getByRole("navigation")).toHaveCount(0);
    await friend.getByLabel("Password").fill(FRIEND_PASSWORD);
    await button(friend, "Turn on").click();
    const secret = await friend.locator("code").innerText();
    await friend.setViewportSize(PHONE);
    await expectNoHorizontalOverflow(friend);
    await snapshot(friend, "phone-required-two-factor");
    await friend.setViewportSize({ width: 1280, height: 720 });
    await friend.getByLabel("Code from the app").fill(codeAfter(secret, 0));
    await button(friend, "Confirm").click();
    await expect(friend.getByRole("navigation")).toBeVisible();
  });

  await test.step("the person sees no settings of the owner", async () => {
    await expect(friend.getByRole("link", { name: "Accounts" })).toHaveCount(0);
    await friend.goto("/account");
    await expect(friend.getByText("The owner of this server requires it.")).toBeVisible();
    await expect(button(friend, "Turn off")).toHaveCount(0);
    await friend.goto("/github");
    await expect(friend.getByText("works only for your account")).toBeVisible();
  });

  await test.step("removes the account", async () => {
    await page.reload();
    await expect(page.getByText("Two-factor login is on", { exact: true })).toBeVisible();
    await button(page, `Remove ${FRIEND}`).click();
    await page.setViewportSize(PHONE);
    await expectNoHorizontalOverflow(page);
    await snapshot(page, "phone-accounts-remove");
    await button(page, "Remove account").click();
    await expect(page.getByText(FRIEND)).toHaveCount(0);
    await friend.reload();
    await expect(heading(friend, "Sign in")).toBeVisible();
  });
  await context.close();
  expect([...problems, ...friendProblems]).toEqual([]);
});
