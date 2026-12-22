import { type Page, expect } from "@playwright/test";

export const EMAIL = "owner@example.test";
export const PASSWORD = "correct horse battery staple";

export function environment(name: string): string {
  const value = process.env[name];
  if (!value) {
    throw new Error(`${name} is not set`);
  }
  return value;
}

export function collectProblems(page: Page): string[] {
  const problems: string[] = [];
  page.on("pageerror", (error) => problems.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error" && !message.text().includes("status of 40")) {
      problems.push(message.text());
    }
  });
  return problems;
}

export async function expectNoHorizontalOverflow(page: Page) {
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(overflow).toBe(0);
}

export async function snapshot(page: Page, name: string) {
  const directory = process.env.DEPLY_E2E_SCREENSHOTS;
  if (directory) {
    await page.screenshot({ path: `${directory}/${name}.png`, fullPage: true });
  }
}
