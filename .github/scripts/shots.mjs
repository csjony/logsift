// Uses the demo page the way someone chasing an outage would, on a desktop and a phone, failing if
// anything is off, and takes the README's pictures: node shots.mjs <base-url> <out-dir>
import { chromium } from "playwright";
import { AxeBuilder } from "@axe-core/playwright";
import assert from "node:assert/strict";

const [base, out] = process.argv.slice(2);
const browser = await chromium.launch();

for (const [name, viewport] of [["desktop", { width: 1440, height: 900 }], ["phone", { width: 390, height: 844 }]]) {
  const context = await browser.newContext({ viewport, colorScheme: "dark", deviceScaleFactor: 2 });
  const page = await context.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  const top = () => page.evaluate(() => window.scrollTo(0, 0));
  const shot = async (file) => { if (name === "desktop") { await page.waitForTimeout(300); await page.screenshot({ path: `${out}/${file}.png` }); } };
  const count = async (level) => Number((await page.locator(`#levels button[data-level="${level}"] b`).innerText()).replace(/\D/g, ""));
  const sound = async (where) => {
    const { violations } = await new AxeBuilder({ page }).analyze();
    assert.deepEqual(violations.map((v) => `${v.id} ${v.nodes[0].target}`), [], where);
    assert.ok((await page.evaluate(() => document.documentElement.scrollWidth - innerWidth)) <= 0, `${where}: no sideways scroll`);
  };

  await page.goto(base, { waitUntil: "networkidle" });
  await page.locator("#hits tbody tr.line").first().waitFor();
  await sound("the sample");
  await shot("overview");

  // The red bars: click the worst one, then look at errors only.
  const worst = await page.evaluate(() => {
    const errs = [...document.querySelectorAll(".chart .bucket")].map((g) => [...g.querySelectorAll(".s-error")].reduce((n, r) => n + Number(r.getAttribute("height")), 0));
    return errs.indexOf(Math.max(...errs));
  });
  await page.locator(`.chart .bucket[data-i="${worst}"]`).click({ position: { x: 3, y: 100 } });
  await page.locator('#levels button[data-level="error"]').click();
  await page.locator("#active", { hasText: "errors" }).waitFor();
  await top();
  await shot("incident");

  // One line opened: its parsed fields and the raw text.
  await page.locator("#hits tbody tr.line").first().click();
  await page.locator("#hits tr.detail").waitFor();
  await sound("one line open");
  if (name === "desktop") await page.locator("#hits").screenshot({ path: `${out}/line.png` });

  // What the failing payments have in common, and a pattern's own count against the lines it finds.
  await page.locator("#reset").click();
  await page.locator('#fields button[data-field="service=payments"]').click();
  const first = page.locator("#patterns .pattern").first();
  const n = Number((await first.locator(".n").innerText()).replace(/\D/g, ""));
  await first.getByRole("button", { name: "Show only these lines" }).click();
  await page.locator("#active", { hasText: "only" }).waitFor();
  assert.equal(await count(""), n, "the button shows as many lines as the pattern has");
  await page.locator("#fields").scrollIntoViewIfNeeded();
  await shot("payments");

  // A time of day means that time in this log.
  await page.locator("#reset").click();
  const all = await count("");
  await page.getByText("More filters").click();
  await page.getByLabel("From", { exact: true }).fill("14:20");
  await page.getByLabel("Until").fill("14:26");
  await page.locator("#active", { hasText: "14:26" }).waitFor();
  const window_ = await count("");
  assert.ok(window_ > 0 && window_ < all / 5, `six minutes of ${all}: ${window_}`);
  assert.equal(await page.locator("#err").innerText(), "");
  await page.getByText("More filters").click();

  // The web server's hour: nginx, ssh and the kernel in one file, and what happened in the middle.
  await page.getByRole("button", { name: "a web server's log" }).click();
  await page.locator("#story", { hasText: "web server" }).waitFor();
  await page.getByRole("button", { name: /^Show all \d+ messages$/ }).click();
  await page.locator("#patterns", { hasText: "Failed password for root from <ip>" }).waitFor();
  await page.getByRole("button", { name: "Show me what happened" }).click();
  await page.locator("#patterns", { hasText: "Out of memory" }).waitFor();
  await sound("the web server");
  await top();
  await shot("server");

  assert.deepEqual(errors, []);
  console.log(`${name}: ${all} lines, ${n} in the first pattern, ${window_} in six minutes; no accessibility faults`);
  await context.close();
}
await browser.close();
