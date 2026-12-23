import { expect, test } from "@playwright/test";
import {
  EMAIL,
  PASSWORD,
  collectProblems,
  environment,
  expectNoHorizontalOverflow,
  snapshot,
} from "./support";

test("the owner connects GitHub and picks a private repository", async ({ page }) => {
  const problems = collectProblems(page);
  const heading = (name: string | RegExp) => page.getByRole("heading", { name });
  const button = (name: string | RegExp) => page.getByRole("button", { name });
  const github = environment("DEPLY_E2E_GITHUB");

  await page.route(`${github}/settings/apps/new?**`, async (route) => {
    const request = route.request();
    const manifest = JSON.parse(new URLSearchParams(request.postData() ?? "").get("manifest") ?? "");
    const back = new URL(manifest.redirect_url);
    back.searchParams.set("code", "registration-code");
    back.searchParams.set("state", new URL(request.url()).searchParams.get("state") ?? "");
    await route.fulfill({
      contentType: "text/html",
      body: `<a href="${back.href.replaceAll("&", "&amp;")}">Create GitHub App</a>`,
    });
  });
  await page.route(`${github}/apps/deply-test/installations/new`, (route) =>
    route.fulfill({
      contentType: "text/html",
      body: `<a href="${environment("DEPLY_E2E_URL")}/github?installation_id=77&amp;setup_action=install">Install</a>`,
    }),
  );

  await page.goto("/applications/new");
  await page.getByLabel("Email").fill(EMAIL);
  await page.getByLabel("Password").fill(PASSWORD);
  await button("Sign in").click();

  await test.step("reads full links", async () => {
    const repository = page.getByLabel("Repository", { exact: true });
    const branch = page.getByLabel("Branch");
    for (const [link, name, expected] of [
      ["https://github.com/user/web", "user/web", "main"],
      ["https://github.com/user/my.app.git", "user/my.app", "main"],
      ["git@github.com:user/web.git", "user/web", "main"],
      ["github.com/user/web/tree/feature/login", "user/web", "feature/login"],
      ["https://github.com/user/web/issues?q=1", "user/web", "feature/login"],
    ] as const) {
      await repository.fill(link);
      await repository.blur();
      await expect(repository).toHaveValue(name);
      await expect(branch).toHaveValue(expected);
    }
    for (const link of ["https://evil.example/user/web", "gitlab.com/user/web", "web"]) {
      await repository.fill(link);
      await repository.blur();
      await expect(repository).toHaveValue(link);
      expect(await repository.evaluate((input: HTMLInputElement) => input.checkValidity())).toBe(
        false,
      );
    }
  });

  await test.step("connects GitHub", async () => {
    await page.getByRole("link", { name: "Connect GitHub" }).click();
    await expect(heading("Connect your GitHub account")).toBeVisible();
    await snapshot(page, "github-connect");
    await button("Connect GitHub").click();
    await page.getByRole("link", { name: "Create GitHub App" }).click();
    await page.getByRole("link", { name: "Install" }).click();
    await expect(heading("Connected to private")).toBeVisible();
    await expect(page.getByText("Deply can see 101 repositories.")).toBeVisible();
    await snapshot(page, "github-connected");
  });

  await test.step("deploys a private repository from the list", async () => {
    await page.goto("/applications/new");
    await page.getByLabel("Project name").fill("shop");
    await page.getByLabel("Name", { exact: true }).fill("web");
    await page.getByLabel("Branch").fill("other");
    const list = page.getByRole("region", { name: "Your repositories" });
    await expect(list.getByRole("button")).toHaveCount(101);
    await page.getByLabel("Repository", { exact: true }).fill("web");
    await expect(list.getByRole("button")).toHaveCount(1);
    await snapshot(page, "github-pick");
    await button(/private\/web/).click();
    await expect(page.getByLabel("Repository", { exact: true })).toHaveValue("private/web");
    await expect(page.getByLabel("Branch")).toHaveValue("main");
    await expect(list).toBeHidden();
    await page.getByLabel("Memory").selectOption("128");
    await button("Deploy").click();
    await expect(heading("v0.1.0 is live")).toBeVisible();
  });

  await test.step("works in Polish on a phone and disconnects", async () => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.goto("/github");
    await button("Menu").click();
    await button("Polski").click();
    await button("Zamknij menu").click();
    await expect(heading("Połączono z private")).toBeVisible();
    await expectNoHorizontalOverflow(page);
    await snapshot(page, "github-phone-pl");
    await button("Rozłącz").click();
    await expect(button("Połącz z GitHub")).toBeVisible();
    await expectNoHorizontalOverflow(page);
  });

  expect(problems).toEqual([]);
});
