import { type Page, test } from "@playwright/test";
import { NOW, RESPONSES, SOCKETS } from "./sample-data";

const DIRECTORY = "../../docs/images";
const API = "/api/v1";
const SCREENS = {
  overview: "/",
  application: "/applications/web",
  deployment: "/deployments/web-21",
  logs: "/applications/web/logs",
  database: "/databases/shop-db",
  domains: "/domains",
};

async function answerWithSampleData(page: Page) {
  await page.route(`**${API}/**`, (route) => {
    const path = new URL(route.request().url()).pathname.replace(API, "");
    if (!(path in RESPONSES)) {
      throw new Error(`there is no sample data for ${path}`);
    }
    const isNextPage = Number(new URL(route.request().url()).searchParams.get("after")) > 0;
    return route.fulfill({ json: isNextPage ? [] : RESPONSES[path] });
  });
  await page.routeWebSocket(`**${API}/**`, (socket) => {
    const messages = SOCKETS[new URL(socket.url()).pathname.replace(API, "")];
    if (messages) {
      setTimeout(() => socket.send(JSON.stringify(messages)), 100);
    }
  });
}

for (const [language, locale] of [
  ["en", "en-GB"],
  ["pl", "pl-PL"],
] as const) {
  test.describe(language, () => {
    test.use({ locale });
    for (const [name, path] of Object.entries(SCREENS)) {
      test(name, async ({ page }) => {
        await page.clock.setFixedTime(NOW);
        await answerWithSampleData(page);
        await page.goto(path);
        await page.getByRole("heading", { level: 1 }).waitFor();
        await page.waitForLoadState("networkidle");
        await page.waitForTimeout(500);
        await page.screenshot({ path: `${DIRECTORY}/${name}.${language}.png` });
      });
    }
  });
}
