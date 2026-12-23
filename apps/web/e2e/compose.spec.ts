import { expect, test } from "@playwright/test";
import {
  EMAIL,
  PASSWORD,
  collectProblems,
  expectNoHorizontalOverflow,
  snapshot,
} from "./support";

const ENV_FILE = [
  "\uFEFF# comment",
  "PLAIN=one two # note",
  "export HASH=a#b=c",
  "SINGLE='a \\n $B # c'",
  'DOUBLE="x\\ny \\"z\\"" # note',
  'KEY="-----BEGIN-----',
  "line=2",
  '-----END-----"',
  "EMPTY=",
  "PLAIN=last",
  "PORT=80",
  "not a variable",
  "",
].join("\r\n");
const ENV_VALUES = [
  ["PLAIN", "last"],
  ["HASH", "a#b=c"],
  ["SINGLE", "a \\n $B # c"],
  ["DOUBLE", 'x\ny "z"'],
  ["KEY", "-----BEGIN-----\nline=2\n-----END-----"],
  ["EMPTY", ""],
] as const;

test("the owner deploys a Compose file", async ({ page }) => {
  const problems = collectProblems(page);
  const heading = (name: string | RegExp) => page.getByRole("heading", { name });
  const button = (name: string | RegExp) => page.getByRole("button", { name });

  await page.goto("/applications/new");
  await page.getByLabel("Email").fill(EMAIL);
  await page.getByLabel("Password").fill(PASSWORD);
  await button("Sign in").click();

  await test.step("shows what cannot work", async () => {
    await page.getByLabel("Project name").fill("shop");
    await page.getByLabel("Name", { exact: true }).fill("web");
    await page.getByLabel("Repository", { exact: true }).fill("https://github.com/user/broken");
    await expect(page.getByLabel("Main service")).toBeHidden();
    await page.getByText("Docker Compose").click();
    await expect(page.getByRole("radio", { name: /Docker Compose/ })).toBeChecked();
    await expect(page.getByLabel("Main service")).toBeVisible();
    await page.getByLabel("Memory").selectOption("256");
    await page.getByLabel("Upload .env file").setInputFiles({
      name: ".env.production",
      mimeType: "text/plain",
      buffer: Buffer.from(ENV_FILE),
    });
    await expect(page.getByLabel(/^(Secret|Variable) name$/)).toHaveCount(ENV_VALUES.length);
    for (const [position, [name, value]] of ENV_VALUES.entries()) {
      await expect(page.getByLabel(/^(Secret|Variable) name$/).nth(position)).toHaveValue(name);
      await expect(page.getByLabel(/^(Secret|Variable) value$/).nth(position)).toHaveValue(value);
    }
    await expect(page.getByLabel("Variable name")).toHaveCount(1);
    await expect(page.getByText("Skipped: not a variable, PORT")).toBeVisible();
    await snapshot(page, "compose-create");
    for (let left = ENV_VALUES.length; left > 0; left -= 1) {
      await button("Remove").first().click();
    }
    await button("Deploy").click();
    await expect(heading("The Compose file cannot be used.")).toBeVisible();
    await expect(page.getByText("web.depends_on: waits for a service that is not started.", { exact: true })).toBeVisible();
    await snapshot(page, "compose-rejected");
  });

  await test.step("deploys several services", async () => {
    await page.getByRole("link", { name: "Change settings" }).click();
    await expect(page.getByRole("radio", { name: /Docker Compose/ })).toBeChecked();
    await page.getByLabel("Repository", { exact: true }).fill("user/shop");
    await page.getByLabel("Main service").fill("web");
    await button("Add address").click();
    await page.getByLabel("Service with an address").fill("worker");
    await page.getByLabel("Port of the service").fill("4000");
    await snapshot(page, "compose-addresses");
    await button("Save").click();
    await expect(page.getByRole("status")).toBeVisible();
    await page.getByRole("link", { name: "Environment" }).click();
    const upload = (text: string) =>
      page.getByLabel("Upload .env file").first().setInputFiles({
        name: ".env",
        mimeType: "text/plain",
        buffer: Buffer.from(text),
      });
    await upload("# nothing\n");
    await expect(page.getByRole("alert")).toContainText("no variables");
    await upload("DB_PASSWORD=old-secret\nLOG_LEVEL=\n");
    await button("Save all").click();
    await expect(page.getByRole("form", { name: "DB_PASSWORD" })).toBeVisible();
    await expect(page.getByLabel("Value of LOG_LEVEL")).toHaveValue("");
    await upload("PORT=1\nDB_PASSWORD='browser-secret'\nLOG_LEVEL=debug\nbad-name=x\n");
    const review = page.getByRole("form", { name: "Upload .env file" });
    await expect(review).toContainText("Will be replaced: DB_PASSWORD, LOG_LEVEL");
    await expect(review).toContainText("Skipped: bad-name, PORT");
    await expect(review).not.toContainText("browser-secret");
    await snapshot(page, "env-review");
    await button("Save all").click();
    await expect(review).toBeHidden();
    await expect(page.getByLabel("Value of LOG_LEVEL")).toHaveValue("debug");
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
    await expect(
      services.getByRole("link", { name: "worker.web.shop.localhost" }),
    ).toBeVisible();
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
