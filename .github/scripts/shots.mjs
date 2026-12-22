// Takes the README screenshots of the demo page with Playwright.
// Usage: node shots.mjs <base-url> <out-dir>
import { chromium } from "playwright";

const [base, out] = process.argv.slice(2);
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1280, height: 900 }, colorScheme: "dark", deviceScaleFactor: 2 });
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));
page.on("console", (m) => m.type() === "error" && errors.push(m.text()));

await page.goto(base, { waitUntil: "networkidle" });
await page.waitForSelector("#hits tbody tr td.mono");
await page.screenshot({ path: `${out}/errors.png`, fullPage: false });
await page.evaluate(() => document.querySelector("#stats").closest("section").scrollIntoView());
await page.screenshot({ path: `${out}/summary.png`, fullPage: false });
await page.evaluate(() => window.scrollTo(0, 0));

await page.selectOption("#level", "");
await page.fill("#field", "service=payments");
await page.fill("#match", "failed");
await page.waitForTimeout(400);
await page.locator("#stats").scrollIntoViewIfNeeded();
await page.screenshot({ path: `${out}/payments.png`, fullPage: false });

await browser.close();
if (errors.length) {
  console.error(errors.join("\n"));
  process.exit(1);
}
