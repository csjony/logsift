// Takes the README screenshots of the demo page with Playwright, clicking
// through it the way someone chasing the sample's payment outage would.
// Usage: node shots.mjs <base-url> <out-dir>
import { chromium } from "playwright";

const [base, out] = process.argv.slice(2);
const browser = await chromium.launch();
const page = await browser.newPage({ viewport: { width: 1440, height: 900 }, colorScheme: "dark", deviceScaleFactor: 2 });
const errors = [];
page.on("pageerror", (e) => errors.push(e.message));
page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
const shot = async (name) => { await page.waitForTimeout(300); await page.screenshot({ path: `${out}/${name}.png` }); };

await page.goto(base, { waitUntil: "networkidle" });
await page.waitForSelector("#hits tbody tr.line");
await shot("overview");

// The red bars: click the worst one, then the pattern behind it.
const worst = await page.evaluate(() => {
  const bars = [...document.querySelectorAll(".chart .bucket")];
  const errs = bars.map((g) => [...g.querySelectorAll(".s-error")].reduce((n, r) => n + Number(r.getAttribute("height")), 0));
  return errs.indexOf(Math.max(...errs));
});
await page.locator(`.chart .bucket[data-i="${worst}"]`).click();
await page.locator('#levels button[data-level="error"]').click();
await page.waitForTimeout(200);
await page.evaluate(() => window.scrollTo(0, 0));
await shot("incident");

// One line opened: its parsed fields and the raw text.
await page.locator("#hits tbody tr.line").first().click();
await page.locator("#hits tr.detail").waitFor();
await page.waitForTimeout(200);
await page.locator("#hits").screenshot({ path: `${out}/line.png` });

// Field values: what the failing payments have in common.
await page.locator("#reset").click();
await page.locator('#fields button[data-field="service=payments"]').click();
await page.locator('#patterns .pattern').first().locator("button", { hasText: "Only" }).click();
await page.waitForTimeout(200);
await page.locator("#fields").scrollIntoViewIfNeeded();
await shot("payments");

await browser.close();
if (errors.length) {
  console.error(errors.join("\n"));
  process.exit(1);
}
