import { execFileSync } from "node:child_process";
import { createHmac } from "node:crypto";
import { expect, test } from "@playwright/test";
import {
  EMAIL,
  PASSWORD,
  collectProblems,
  environment,
  expectNoHorizontalOverflow,
  snapshot,
} from "./support";

function website(content: string, build = "true"): string {
  return `FROM mirror.gcr.io/library/busybox:1.37@sha256:5b0da975d434fb4475a57a353c505122dffbe8b066b7414a3a4391e20bc41028
RUN ${build} && mkdir /www && echo ok > /www/health && echo ${content} > /www/index.html
CMD echo ready; echo "warning: token $API_TOKEN"; echo "error: no mail server" >&2; exec httpd -f -p 3000 -h /www
`;
}

function publish(dockerfile: string) {
  const container = environment("DEPLY_E2E_GIT");
  execFileSync("docker", ["exec", "--interactive", container, "publish", "user/web", "main"], {
    input: dockerfile,
  });
}

function codeAfter(secret: string, steps: number): string {
  const bits = [...secret]
    .map((letter) => "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(letter))
    .map((value) => value.toString(2).padStart(5, "0"))
    .join("");
  const key = Buffer.from((bits.match(/.{8}/g) ?? []).map((byte) => Number.parseInt(byte, 2)));
  const step = Buffer.alloc(8);
  step.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30_000) + steps));
  const digest = createHmac("sha1", key).update(step).digest();
  const number = digest.readUInt32BE((digest[19] ?? 0) & 15) & 0x7fffffff;
  return String(number % 1_000_000).padStart(6, "0");
}

test("the owner sets up the server and manages an application", async ({ page, context }) => {
  const problems = collectProblems(page);
  const heading = (name: string | RegExp) => page.getByRole("heading", { level: 1, name });
  const button = (name: string) => page.getByRole("button", { name, exact: true });

  await test.step("creates the account only with a valid code", async () => {
    await page.goto("/");
    await expect(heading("Sign in")).toBeVisible();
    await page.getByRole("link", { name: "First time here?" }).click();
    await page.getByLabel("Setup code").fill("0000-0000-0000");
    await page.getByLabel("Email").fill(EMAIL);
    await page.getByLabel("Password").fill(PASSWORD);
    await button("Create account").click();
    await expect(page.getByRole("alert")).toContainText("wrong or expired");
    await snapshot(page, "setup");
    await page.getByLabel("Setup code").fill(environment("DEPLY_E2E_CODE"));
    await button("Create account").click();
    await expect(heading("Deploy your first application")).toBeVisible();
  });

  await test.step("deploys the first version with live progress", async () => {
    publish(website("first", "echo compiling && sleep 3"));
    await page.getByRole("link", { name: "Create application" }).click();
    await page.getByLabel("Project name").fill("shop");
    await page.getByLabel("Name", { exact: true }).fill("web");
    await page.getByLabel("Repository", { exact: true }).fill("user/web");
    await page.getByLabel("Memory").selectOption("128");
    await button("Add variable").click();
    await page.getByLabel("Variable name").fill("LOG_LEVEL");
    await page.getByLabel("Variable value").fill("info");
    await button("Add secret").click();
    await page.getByLabel("Secret name").fill("API_TOKEN");
    await page.getByLabel("Secret value").fill("first-secret-value");
    await snapshot(page, "create");
    await button("Deploy").click();
    await expect(heading("Deploying v0.1.0")).toBeVisible();
    await expect(page.getByRole("log")).toContainText("compiling");
    await expect(heading("v0.1.0 is live")).toBeVisible();
    await expect(page.getByRole("log")).toContainText("Deployment is live.");
    const popup = context.waitForEvent("page");
    await page.getByRole("link", { name: "Open web" }).click();
    await expect((await popup).locator("body")).toHaveText("first");
    await (await popup).close();
  });

  await test.step("explains a failed deployment", async () => {
    publish(website("broken", "echo missing library && exit 7"));
    await page.getByRole("link", { name: "web", exact: true }).click();
    await button("Deploy").click();
    await expect(heading("v0.1.1 failed to deploy")).toBeVisible();
    await expect(page.getByRole("heading", { name: "The image could not be built." })).toBeVisible();
    await expect(page.locator("pre")).toContainText("missing library");
    await expect(page.getByText("v0.1.0 stayed live the whole time.")).toBeVisible();
    await snapshot(page, "failed");
  });

  await test.step("cancels a deployment", async () => {
    publish(website("slow", "sleep 120"));
    await button("Try again").click();
    await expect(page.getByText("Clone and build image")).toBeVisible();
    await expect(page.locator("[aria-current=step]")).toContainText("Clone and build image");
    await snapshot(page, "progress");
    await button("Cancel deployment").click();
    await expect(heading("Deployment cancelled")).toBeVisible();
  });

  await test.step("restores an earlier version", async () => {
    publish(website("second"));
    await button("Deploy again").click();
    await expect(heading("v0.1.3 is live")).toBeVisible();
    await page.getByRole("link", { name: "web", exact: true }).click();
    await page.getByRole("link", { name: "Rollback" }).click();
    await expect(page.getByRole("row", { name: /v0\.1\.3/ })).toContainText("Serving traffic");
    await snapshot(page, "history");
    await button("Restore").click();
    await expect(page.getByRole("dialog")).toContainText("Restore version v0.1.0?");
    await snapshot(page, "restore");
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toBeHidden();
    await button("Restore").click();
    await button("Restore v0.1.0").click();
    await expect(heading("v0.1.0 is live")).toBeVisible();
  });

  await test.step("stops, starts and changes the application", async () => {
    await page.getByRole("link", { name: "web", exact: true }).click();
    await expect(page.getByText("Running")).toBeVisible();
    await button("Stop").click();
    await expect(page.getByText("Stopped")).toBeVisible();
    await button("Start").click();
    await expect(page.getByText("Running")).toBeVisible();
    await expect(page.getByRole("img", { name: /CPU over the last hour/ })).toBeVisible();
    await snapshot(page, "application");
    await page.getByRole("link", { name: "Settings" }).click();
    await button("Deploy on push").click();
    await expect(page.getByText("New commits deploy themselves")).toBeVisible();
    await snapshot(page, "deploy-on-push");
    await button("Stop deploying on push").click();
    await expect(page.getByText("New commits wait for you")).toBeVisible();
    await page.getByLabel("Port").fill("8000");
    await button("Save").click();
    await expect(page.getByRole("status")).toContainText("Saved");
    await page.reload();
    await expect(page.getByLabel("Port")).toHaveValue("8000");
  });

  await test.step("shows live logs without secrets", async () => {
    await page.getByRole("link", { name: "Logs" }).click();
    const output = page.getByRole("log");
    await expect(page.getByText("Following live output from v0.1.0")).toBeVisible();
    await expect(output).toContainText("warning: token ••••••");
    await expect(output).toContainText("no mail server");
    await snapshot(page, "logs");
    await button("Errors").click();
    await expect(output).not.toContainText("ready");
    await expect(output).toContainText("no mail server");
    await button("All").click();
    await page.getByLabel("Search logs").fill("nothing like this");
    await expect(output).toContainText("No lines match");
    await page.getByLabel("Search logs").fill("");
    await button("Pause").click();
    await expect(page.getByText(/^Paused at/)).toBeVisible();
    await button("Resume").click();
  });

  await test.step("changes variables and replaces secrets", async () => {
    await page.getByRole("link", { name: "Environment" }).click();
    const secret = page.getByRole("form", { name: "API_TOKEN" });
    await expect(secret).toContainText("Saved today");
    await expect(page.getByLabel("Value of LOG_LEVEL")).toHaveValue("info");
    await page.getByLabel("Value of LOG_LEVEL").fill("debug");
    await button("Save").click();
    await expect(page.getByText("Restart application?")).toBeVisible();
    await secret.getByRole("button", { name: "Replace" }).click();
    await page.getByLabel("Value of API_TOKEN").fill("second\nsecret");
    await snapshot(page, "environment");
    await button("Save").click();
    await expect(secret).toContainText("Saved today");
    await button("Add secret").click();
    await page.getByLabel("Secret name").fill("API_TOKEN");
    await expect(page.getByRole("alert")).toContainText("already exists");
    await button("Cancel").click();
    await button("Restart now").click();
    await expect(page.getByText("Restart application?")).toBeHidden();
    await secret.getByRole("button", { name: "Remove" }).click();
    await expect(secret).toBeHidden();
  });

  await test.step("works in Polish and on a phone", async () => {
    await button("Polski").click();
    await expect(page.locator("html")).toHaveAttribute("lang", "pl");
    await page.getByRole("link", { name: "Przegląd" }).first().click();
    await expect(heading("Wszystko działa")).toBeVisible();
    await snapshot(page, "overview-pl");
    await page.setViewportSize({ width: 390, height: 844 });
    await expectNoHorizontalOverflow(page);
    await page.getByRole("link", { name: "web", exact: true }).click();
    await expect(heading("web")).toBeVisible();
    await expectNoHorizontalOverflow(page);
    await snapshot(page, "phone-pl");
    await page.getByRole("link", { name: "Logi" }).click();
    await expect(page.getByRole("log")).toContainText("ready");
    await expectNoHorizontalOverflow(page);
    await page.getByRole("link", { name: "Środowisko" }).click();
    await expect(heading("web")).toBeVisible();
    await expect(page.getByLabel("Wartość LOG_LEVEL")).toHaveValue("debug");
    await expectNoHorizontalOverflow(page);
    await snapshot(page, "phone-environment-pl");
    await button("Menu").click();
    await page.getByRole("link", { name: "Wdrożenia", exact: true }).first().click();
    await expect(heading("Wdrożenia")).toBeVisible();
    await expectNoHorizontalOverflow(page);
  });

  let secret = "";
  await test.step("turns on two-factor login", async () => {
    await button("Menu").click();
    await page.getByRole("link", { name: EMAIL }).click();
    const twoFactor = page.getByRole("region", { name: "Logowanie dwuskładnikowe" });
    await twoFactor.getByLabel("Hasło").fill(PASSWORD);
    await button("Włącz").click();
    await expect(page.getByRole("img", { name: /^Kod QR/ })).toBeVisible();
    secret = (await page.locator("code").textContent()) ?? "";
    await snapshot(page, "two-factor");
    await expectNoHorizontalOverflow(page);
    await page.getByLabel("Kod z aplikacji").fill(codeAfter(secret, 0));
    await button("Potwierdź").click();
    await expect(page.getByText("Logowanie dwuskładnikowe jest włączone")).toBeVisible();
  });

  const newPassword = "an even better horse staple";
  await test.step("changes the password", async () => {
    const form = page.getByRole("region", { name: "Zmień hasło" });
    await form.getByLabel("Obecne hasło").fill("not the right password");
    await form.getByLabel("Nowe hasło").fill(newPassword);
    await form.getByLabel("Kod z aplikacji").fill(codeAfter(secret, 1));
    await button("Zmień hasło").click();
    await expect(form.getByRole("alert")).toContainText("Hasło jest nieprawidłowe");
    await form.getByLabel("Obecne hasło").fill(PASSWORD);
    await button("Zmień hasło").click();
    await expect(form.getByRole("status")).toContainText("Hasło jest zmienione");
    await expectNoHorizontalOverflow(page);
  });

  await test.step("signs out and in again", async () => {
    await button("Menu").click();
    await button("Wyloguj").click();
    await expect(heading("Zaloguj się")).toBeVisible();
    await expectNoHorizontalOverflow(page);
    await page.getByLabel("E-mail").fill(EMAIL);
    await page.getByLabel("Hasło").fill("not the right password");
    await button("Zaloguj się").click();
    await expect(page.getByRole("alert")).toContainText("nieprawidłowe");
    await page.getByLabel("Hasło").fill(newPassword);
    await button("Zaloguj się").click();
    await page.getByLabel("Kod z aplikacji").fill("12345");
    await button("Zaloguj się").click();
    await expect(heading("Zaloguj się")).toBeVisible();
    await expect(async () => {
      await page.getByLabel("Kod z aplikacji").fill(codeAfter(secret, 1));
      await button("Zaloguj się").click();
      await expect(heading("Twoje konto")).toBeVisible({ timeout: 2_000 });
    }).toPass({ intervals: [10_000], timeout: 50_000 });
  });

  await test.step("deletes the application only after its name is typed", async () => {
    await page.goto("/applications");
    await page.getByRole("link", { name: "web", exact: true }).click();
    await page.getByRole("link", { name: "Ustawienia" }).click();
    await button("Usuń").click();
    await expect(button("Usuń na zawsze")).toBeDisabled();
    await page.getByLabel("Wpisz web, aby potwierdzić").fill("web");
    await expectNoHorizontalOverflow(page);
    await snapshot(page, "phone-delete-pl");
    await button("Usuń na zawsze").click();
    await expect(heading("Aplikacje")).toBeVisible();
    await expect(page.getByRole("link", { name: "web", exact: true })).toBeHidden();
  });

  expect(problems).toEqual([]);
});
