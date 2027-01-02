import init, { run } from "./pkg/logsift_web.js";

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const FILTERS = ["level", "field", "match", "pattern", "exclude", "without", "since", "until"];
const LABELS = { level: "level", field: "field", match: "matches", pattern: "only", exclude: "no match for", without: "without", since: "from", until: "until" };
let timer;
let last = null; // the latest output, for click handlers
let sample = ""; // which sample is shown, or none
let day = ""; // the day the log starts on, for filters like 14:15
let limit = 60;
let allPatterns = false;
let sourceName = "";
const opened = new Set(); // line numbers expanded in the table

/** "14:15" means that time in the log that is open, not today. */
const onTheDay = (v) => (/^\d\d:\d\d$/.test(v.trim()) && day ? `${day}T${v.trim()}:00Z` : v.trim() || null);

function options() {
  return {
    level: $("level").value || null,
    fields: $("field").value ? [$("field").value] : [],
    match: $("match").value ? [$("match").value] : [],
    exclude: $("exclude").value ? [$("exclude").value] : [],
    patterns: $("pattern").value ? [$("pattern").value] : [],
    not_patterns: $("without").value ? [$("without").value] : [],
    since: onTheDay($("since").value),
    until: onTheDay($("until").value),
    ignore_case: $("icase").checked,
    now_ms: Date.now(),
    limit,
    top: 200,
  };
}

function set(id, value) {
  $(id).value = value;
  render();
}

function cliLine(o) {
  const q = (v) => (/^[\w.:=\/-]+$/.test(v) ? v : `'${v.replace(/'/g, "'\\''")}'`);
  const parts = [`logsift search ${SAMPLES[sample]?.file ?? "app.log"}`];
  if (o.level) parts.push(`--level ${o.level}`);
  o.fields.forEach((f) => parts.push(`--field ${q(f)}`));
  o.match.forEach((m) => parts.push(`-e ${q(m)}`));
  o.exclude.forEach((m) => parts.push(`-v ${q(m)}`));
  o.patterns.forEach((p) => parts.push(`--pattern ${q(p)}`));
  o.not_patterns.forEach((p) => parts.push(`--not-pattern ${q(p)}`));
  if (o.since) parts.push(`--since ${q(o.since)}`);
  if (o.until) parts.push(`--until ${q(o.until)}`);
  if (o.ignore_case) parts.push("-i");
  return parts.join(" ") + "\n" + parts.join(" ").replace("search", "summary");
}

const hhmm = (t) => (t ? t.slice(11, 16) : "");
const clock = (t) => (t ? t.slice(11, 19) : "");
const total = (b) => b.errors + b.warnings + b.info + b.other;
const plural = (n, one, many) => `${n.toLocaleString()} ${n === 1 ? one : many}`;

function renderChart(out) {
  const all = out.activity;
  const hit = out.matched_activity;
  if (!all.length) {
    $("chart").innerHTML = `<p class="muted small">No timestamps in these lines, so there is nothing to chart.</p>`;
    $("span").textContent = "";
    return;
  }
  const W = 1000, top = 8, base = 190;
  const max = Math.max(1, ...all.map(total));
  const bw = W / all.length;
  const y = (n) => ((base - top) * n) / max;
  const since = onTheDay($("since").value), until = onTheDay($("until").value);
  const end = (b) => new Date(Date.parse(b.start) + b.minutes * 60000).toISOString().replace(".000Z", "Z");
  let svg = "";
  all.forEach((b, i) => {
    const m = hit[i];
    const x = i * bw;
    const inSel = since && Date.parse(b.start) >= Date.parse(since) && (!until || Date.parse(end(b)) <= Date.parse(until));
    let stack = "";
    let at = base;
    for (const [k, cls] of [["errors", "s-error"], ["warnings", "s-warn"], ["info", "s-info"], ["other", "s-other"]]) {
      const h = y(m[k]);
      if (h > 0) { at -= h; stack += `<rect class="${cls}" x="${x + 1}" y="${at}" width="${Math.max(1, bw - 2)}" height="${h}"/>`; }
    }
    const label = `${hhmm(b.start)}–${hhmm(end(b))} UTC: ${plural(total(b), "line", "lines")}, ${total(m)} matching, ${m.errors} errors`;
    svg += `<g class="bucket" data-i="${i}"><title>${esc(label)}</title><rect class="bg${inSel ? " sel" : ""}" x="${x}" y="${top - 6}" width="${bw}" height="${base - top + 6}"/>` +
      `<rect class="all" x="${x + 1}" y="${base - y(total(b))}" width="${Math.max(1, bw - 2)}" height="${y(total(b))}"/>${stack}</g>`;
  });
  $("chart").innerHTML = `<svg viewBox="0 0 ${W} ${base}" preserveAspectRatio="none" role="img" aria-label="Lines over time, errors in red. Click a bar to look at that window, shift-click to widen it.">${svg}</svg>` +
    `<div class="axis" aria-hidden="true">${[0, 0.25, 0.5, 0.75].map((f) => `<span>${hhmm(all[Math.floor(f * all.length)].start)}</span>`).join("")}<span>${hhmm(end(all[all.length - 1]))}</span></div>`;
  $("span").textContent = `UTC, ${all[0].minutes === 1 ? "a minute" : `${all[0].minutes} minutes`} per bar. Click a bar to look closer.`;
}

/** The level buttons, each with how many lines the other filters leave at that level or above. */
function renderLevels(logs, o) {
  const s = JSON.parse(run(logs, JSON.stringify({ ...o, level: null, limit: 0 }))).summary.by_level || {};
  const n = (...levels) => levels.reduce((t, l) => t + (s[l] || 0), 0);
  const errors = n("error", "fatal"), warnings = errors + n("warn");
  const everything = Object.values(s).reduce((t, x) => t + x, 0);
  $("levels").innerHTML = [["", "All lines", everything], ["warn", "Warnings and errors", warnings], ["error", "Errors", errors]]
    .map(([v, label, count]) => `<button type="button" class="${v}" data-level="${v}" aria-pressed="${$("level").value === v}">${label} <b>${count.toLocaleString()}</b></button>`).join("");
}

/** One sentence on what the log holds, with a way straight to the trouble. */
function renderStory(logs) {
  const whole = JSON.parse(run(logs, JSON.stringify({ now_ms: Date.now(), limit: 0, top: 1 })));
  const s = whole.summary;
  day = s.first?.slice(0, 10) ?? "";
  const errors = (s.by_level?.error || 0) + (s.by_level?.fatal || 0);
  const what = SAMPLES[sample]?.what ?? esc(sourceName);
  const peak = s.error_rate_peak;
  $("story").innerHTML = `This is ${what}: <b>${plural(whole.lines, "line", "lines")}</b>, ${errors ? `<b>${plural(errors, "error", "errors")}</b>` : "no errors"}.` +
    (peak ? ` They peak at ${hhmm(peak.minute)}. <button type="button" id="peak">Show me what happened</button>` : "") +
    (sample ? ` Or open <button type="button" id="other">${SAMPLES[SAMPLES[sample].other].link}</button>.` : "");
  $("other")?.addEventListener("click", () => loadSample(SAMPLES[sample].other));
  $("peak")?.addEventListener("click", () => {
    const at = Date.parse(peak.minute);
    $("since").value = new Date(at - 3 * 60000).toISOString().replace(".000Z", "Z");
    $("until").value = new Date(at + 4 * 60000).toISOString().replace(".000Z", "Z");
    set("level", "error");
  });
}

/** A filter as people read it: "14:20", "errors", not a full timestamp. */
function shown(id) {
  const v = $(id).value;
  if (id === "level") return v === "error" ? "errors" : "warnings and errors";
  return id === "since" || id === "until" ? v.replace(/^\d{4}-\d\d-\d\dT(\d\d:\d\d):00Z$/, "$1") : v;
}

function renderActive() {
  const chips = FILTERS.filter((id) => $(id).value).map((id) =>
    `<span class="pill">${LABELS[id]} <b title="${esc($(id).value)}">${esc(shown(id))}</b><button type="button" data-clear="${id}" aria-label="Remove this filter">×</button></span>`);
  if (chips.length || $("icase").checked) chips.push(`<button type="button" id="reset">Clear all</button>`);
  $("active").innerHTML = chips.join("");
}

function render() {
  const o = options();
  $("cli").textContent = cliLine(o);
  const logs = $("logs").value;
  let out;
  try {
    out = JSON.parse(run(logs, JSON.stringify(o)));
    $("err").textContent = "";
  } catch (e) {
    $("err").textContent = e.message || String(e);
    return;
  }
  last = out;
  renderActive();
  renderLevels(logs, o);
  renderChart(out);
  const s = out.summary;
  const few = 8;
  $("patterns").innerHTML = s.top.slice(0, allPatterns ? undefined : few).map((t, i) =>
    `<div class="pattern"><div class="n">${t.count.toLocaleString()}</div>` +
    `<div class="p">${t.level ? `<span class="lvl ${t.level}">${t.level.toUpperCase()}</span>` : ""}${esc(t.pattern)}</div>` +
    `<div class="acts"><button type="button" data-only="${i}" aria-label="Show only these lines">Only these</button><button type="button" data-hide="${i}" aria-label="Hide these lines">Hide</button></div></div>`,
  ).join("") || `<p class="muted">Nothing matches.</p>`;
  $("more-patterns").hidden = s.top.length <= few;
  $("more-patterns").textContent = allPatterns ? "Show the worst only" : `Show all ${s.top.length} messages`;

  // A field whose values are nearly all different (a request id) gets no chips: one line each says nothing.
  const fields = s.fields.filter((f) => f.top.length).slice(0, 7);
  $("fields").innerHTML = fields.map((f) => {
    const idLike = f.capped || (f.distinct > 20 && f.top[0][1] <= 2);
    const head = `<div class="fh"><b>${esc(f.name)}</b><span>${idLike ? "different on nearly every line" : plural(f.lines, "line", "lines")}</span></div>`;
    const chips = idLike ? "" : `<div class="values">${f.top.map(([v, n]) => `<button type="button" data-field="${esc(f.name)}=${esc(v)}">${esc(v)}<small>${n}</small></button>`).join("")}</div>`;
    return `<div class="field">${head}${chips}</div>`;
  }).join("") || `<p class="muted">No structured fields in the matching lines.</p>`;

  $("shown").textContent = out.matched > out.hits.length ? `The first ${out.hits.length} of ${out.matched.toLocaleString()}. Click one for its fields.` : out.matched ? `${plural(out.matched, "line", "lines")}. Click one for its fields.` : "";
  $("more").hidden = out.matched <= out.hits.length;
  $("hits").tBodies[0].innerHTML = out.hits.map((h) => {
    const r = h.record;
    const row = `<tr class="line${opened.has(h.line) ? " open" : ""}" data-line="${h.line}"><td>${esc(clock(r.ts))}</td>` +
      `<td>${r.level ? `<span class="lvl ${r.level}">${r.level.toUpperCase()}</span>` : ""}</td><td class="msg">${esc(r.message)}</td></tr>`;
    if (!opened.has(h.line)) return row;
    const kv = Object.entries(r.fields || {}).map(([k, v]) => `<button type="button" data-field="${esc(k)}=${esc(v)}"><i>${esc(k)}=</i>${esc(v)}</button>`).join("");
    return row + `<tr class="detail"><td colspan="3"><div class="kv">${kv || `<span class="muted">Nothing but the message in this one.</span>`}</div><pre>${esc(h.raw)}</pre></td></tr>`;
  }).join("") || `<tr><td colspan="3">No lines match these filters.</td></tr>`;
}

const schedule = () => { clearTimeout(timer); timer = setTimeout(render, 120); };

const SAMPLES = {
  shop: { file: "sample.log", what: "an hour of a made-up shop's logs", link: "the shop's log", other: "server" },
  server: { file: "server.log", what: "an hour of a made-up web server: nginx, ssh and the kernel in one file", link: "a web server's log", other: "shop" },
};

function useLogs(text, source, which = "") {
  $("logs").value = text;
  opened.clear();
  limit = 60;
  allPatterns = false;
  sample = which;
  sourceName = source;
  $("sample").hidden = sample !== "";
  FILTERS.forEach((id) => ($(id).value = ""));
  renderStory(text);
  render();
}

async function loadSample(which = "shop") {
  useLogs(await (await fetch(SAMPLES[which].file)).text(), "", which);
}

// Wiring.
await init();
["field", "match", "exclude", "since", "until", "icase"].forEach((id) => $(id).addEventListener("input", schedule));
$("logs").addEventListener("input", () => {
  sample = "";
  sourceName = "your edited log";
  $("sample").hidden = false;
  renderStory($("logs").value);
  schedule();
});
$("filters").addEventListener("submit", (e) => e.preventDefault());
$("levels").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) set("level", b.dataset.level); });
$("more").addEventListener("click", () => { limit += 200; render(); });
$("more-patterns").addEventListener("click", () => { allPatterns = !allPatterns; render(); });
$("copy").addEventListener("click", async () => {
  await navigator.clipboard.writeText($("cli").textContent);
  $("copy").textContent = "Copied";
  setTimeout(() => ($("copy").textContent = "Copy"), 1500);
});
$("sample").addEventListener("click", () => loadSample());
$("file").addEventListener("change", async (e) => {
  const f = e.target.files[0];
  if (f) useLogs(await f.text(), f.name);
  e.target.value = "";
});
$("active").addEventListener("click", (e) => {
  if (e.target.id === "reset") {
    FILTERS.forEach((id) => ($(id).value = ""));
    $("icase").checked = false;
    return set("level", "");
  } const b = e.target.closest("[data-clear]"); if (b) set(b.dataset.clear, ""); });
$("patterns").addEventListener("click", (e) => {
  const b = e.target.closest("button");
  if (!b || !last) return;
  const t = last.summary.top[Number(b.dataset.only ?? b.dataset.hide)];
  if (b.dataset.only !== undefined) {
    if (["warn", "error"].includes(t.level)) $("level").value = t.level;
    set("pattern", t.pattern);
  }
  else set("without", t.pattern);
});
document.addEventListener("click", (e) => {
  const b = e.target.closest("[data-field]");
  if (b) { e.stopPropagation(); set("field", b.dataset.field); }
}, true);
$("hits").addEventListener("click", (e) => {
  const tr = e.target.closest("tr.line");
  if (!tr) return;
  const n = Number(tr.dataset.line);
  opened.has(n) ? opened.delete(n) : opened.add(n);
  render();
});
$("chart").addEventListener("click", (e) => {
  const g = e.target.closest(".bucket");
  if (!g || !last) return;
  const b = last.activity[Number(g.dataset.i)];
  const end = new Date(Date.parse(b.start) + b.minutes * 60000).toISOString().replace(".000Z", "Z");
  const start = b.start.replace("+00:00", "Z");
  if (e.shiftKey && $("since").value) {
    if (Date.parse(start) < Date.parse($("since").value)) $("since").value = start;
    else $("until").value = end;
  } else {
    $("since").value = start;
    $("until").value = end;
  }
  render();
});
await loadSample();
