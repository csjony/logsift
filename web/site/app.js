import init, { run } from "./pkg/logsift_web.js";

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const FILTERS = ["level", "field", "match", "exclude", "since", "until"];
const LABELS = { level: "level ≥", field: "field", match: "matches", exclude: "not", since: "since", until: "until" };
let timer;
let last = null; // the latest output, for click handlers
const opened = new Set(); // line numbers expanded in the table

function options() {
  return {
    level: $("level").value || null,
    fields: $("field").value ? [$("field").value] : [],
    match: $("match").value ? [$("match").value] : [],
    exclude: $("exclude").value ? [$("exclude").value] : [],
    since: $("since").value || null,
    until: $("until").value || null,
    ignore_case: $("icase").checked,
    now_ms: Date.now(),
    limit: 300,
    top: 8,
  };
}

function set(id, value) {
  $(id).value = value;
  if (id === "level") document.querySelectorAll("#levels button").forEach((b) => b.classList.toggle("on", b.dataset.level === value));
  render();
}

function cliLine(o) {
  const q = (v) => (/^[\w.:=\/-]+$/.test(v) ? v : `'${v.replace(/'/g, "'\\''")}'`);
  const parts = ["logsift search app.log"];
  if (o.level) parts.push(`--level ${o.level}`);
  o.fields.forEach((f) => parts.push(`--field ${q(f)}`));
  o.match.forEach((m) => parts.push(`-e ${q(m)}`));
  o.exclude.forEach((m) => parts.push(`-v ${q(m)}`));
  if (o.since) parts.push(`--since ${q(o.since)}`);
  if (o.until) parts.push(`--until ${q(o.until)}`);
  if (o.ignore_case) parts.push("-i");
  return parts.join(" ") + "\n" + parts.join(" ").replace("search", "summary");
}

const hhmm = (t) => (t ? t.slice(11, 16) : "");
const fmtTime = (t) => (t ? t.replace("T", " ").replace(/\.\d+/, "").replace(/Z|\+00:00/, "") : "");
const total = (b) => b.errors + b.warnings + b.info + b.other;
const plural = (n, one, many) => `${n.toLocaleString()} ${n === 1 ? one : many}`;

/** A pattern like "charge for order <n> failed" as a regex that finds its lines. */
function patternRegex(p) {
  const holes = { "<uuid>": "[0-9a-fA-F-]{36}", "<time>": "\\S+", "<ip>": "[\\d.:]+", "<email>": "\\S+@\\S+", "<url>": "https?://\\S+",
    "<hex>": "(?:0x)?[0-9a-fA-F]+", '"<str>"': '"[^"]*"', "<n>": "\\d+(?:\\.\\d+)?[a-z%]*" };
  return p.split(/(<uuid>|<time>|<ip>|<email>|<url>|<hex>|"<str>"|<n>)/)
    .map((part) => holes[part] ?? part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))
    .join("");
}

function renderChart(out) {
  const all = out.activity;
  const hit = out.matched_activity;
  if (!all.length) {
    $("chart").innerHTML = `<p class="muted small">No timestamps in these lines, so there is nothing to chart.</p>`;
    $("span").textContent = "";
    return;
  }
  const W = 1000, H = 170, top = 8, base = 148;
  const max = Math.max(1, ...all.map(total));
  const bw = W / all.length;
  const y = (n) => ((base - top) * n) / max;
  const since = $("since").value, until = $("until").value;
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
  const every = Math.max(1, Math.ceil(all.length / 8));
  all.forEach((b, i) => {
    if (i % every === 0) svg += `<text x="${i * bw + 2}" y="${H - 4}">${hhmm(b.start)}</text><line x1="${i * bw}" x2="${i * bw}" y1="${base}" y2="${base + 5}"/>`;
  });
  svg += `<line x1="0" x2="${W}" y1="${base}" y2="${base}"/>`;
  $("chart").innerHTML = `<svg viewBox="0 0 ${W} ${H}" preserveAspectRatio="none" role="img" aria-label="Lines over time">${svg}</svg>`;
  $("span").textContent = `${hhmm(all[0].start)} to ${hhmm(end(all[all.length - 1]))} UTC, ${all[0].minutes} min per bar`;
}

function renderActive(o) {
  const chips = FILTERS.filter((id) => $(id).value).map((id) =>
    `<span class="pill">${LABELS[id]} <b>${esc($(id).value)}</b><button type="button" data-clear="${id}" aria-label="Remove">×</button></span>`);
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
  renderActive(o);
  renderChart(out);
  const s = out.summary;
  const by = s.by_level || {};
  const peak = s.error_rate_peak;
  const errors = (by.error || 0) + (by.fatal || 0);
  $("stats").innerHTML = [
    ["", out.matched.toLocaleString(), `of ${plural(out.lines, "line", "lines")} match`],
    [errors ? "bad" : "", errors, plural(errors, "error", "errors").replace(/^[\d,]+ /, "")],
    [by.warn ? "warn" : "", by.warn || 0, "warnings"],
    [peak ? "bad" : "", peak ? peak.errors : 0, peak ? `errors at the peak, ${hhmm(peak.minute)} UTC` : "no error peak"],
    ["", s.first ? `${hhmm(s.first)}–${hhmm(s.last)}` : "–", "time span (UTC)"],
  ].map(([cls, b, t]) => `<div class="stat ${cls}"><b>${esc(b)}</b><span>${esc(t)}</span></div>`).join("");

  const max = Math.max(1, ...s.top.map((t) => t.count));
  $("patterns").innerHTML = s.top.map((t, i) =>
    `<div class="pattern"><div class="n">${t.count.toLocaleString()}<div class="bar"><i style="width:${(t.count / max) * 100}%"></i></div></div>` +
    `<div class="p">${t.level ? `<span class="lvl ${t.level}">${t.level.toUpperCase()}</span>` : ""}${esc(t.pattern)}</div>` +
    `<div class="acts"><button type="button" data-only="${i}" title="Show only these lines">Only</button><button type="button" data-hide="${i}" title="Hide these lines">Hide</button></div></div>`,
  ).join("") || `<p class="muted">Nothing matches.</p>`;

  // A field whose values are nearly all different (a request id) gets no chips: one line each says nothing.
  const fields = s.fields.filter((f) => f.top.length).slice(0, 7);
  $("fields").innerHTML = fields.map((f) => {
    const idLike = f.capped || (f.distinct > 20 && f.top[0][1] <= 2);
    const head = `<div class="fh"><b>${esc(f.name)}</b><span class="muted">${plural(f.lines, "line", "lines")}, ${f.capped ? `${f.distinct}+` : f.distinct} ${f.distinct === 1 ? "value" : "values"}${idLike ? ", an id" : ""}</span></div>`;
    const chips = idLike ? "" : `<div class="values">${f.top.map(([v, n]) => `<button type="button" data-field="${esc(f.name)}=${esc(v)}">${esc(v)}<small>${n}</small></button>`).join("")}</div>`;
    return `<div class="field">${head}${chips}</div>`;
  }).join("") || `<p class="muted">No structured fields in the matching lines.</p>`;

  $("shown").textContent = out.matched > out.hits.length ? `first ${out.hits.length} of ${out.matched.toLocaleString()}` : `${out.matched}`;
  $("hits").tBodies[0].innerHTML = out.hits.map((h) => {
    const r = h.record;
    const row = `<tr class="line${opened.has(h.line) ? " open" : ""}" data-line="${h.line}"><td class="muted">${h.line}</td>` +
      `<td class="mono" style="white-space:nowrap">${esc(fmtTime(r.ts))}</td>` +
      `<td>${r.level ? `<span class="lvl ${r.level}">${r.level.toUpperCase()}</span>` : ""}</td><td class="msg">${esc(r.message)}</td></tr>`;
    if (!opened.has(h.line)) return row;
    const kv = Object.entries(r.fields || {}).map(([k, v]) => `<button type="button" data-field="${esc(k)}=${esc(v)}"><i>${esc(k)}=</i>${esc(v)}</button>`).join("");
    return row + `<tr class="detail"><td></td><td colspan="3"><div class="kv">${kv || `<span class="muted small">No fields: a ${r.format} line.</span>`}</div><pre>${esc(h.raw)}</pre></td></tr>`;
  }).join("") || `<tr><td colspan="4" class="muted">No lines match these filters.</td></tr>`;
}

const schedule = () => { clearTimeout(timer); timer = setTimeout(render, 120); };

function useLogs(text, source) {
  $("logs").value = text;
  opened.clear();
  $("source").textContent = `${source}: ${plural(text.split("\n").filter((l) => l.trim()).length, "line", "lines")}`;
  render();
}

async function loadSample() {
  useLogs(await (await fetch("sample.log")).text(), "Sample: a shop's API, payments and workers, one hour");
}

// Wiring.
await init();
["field", "match", "exclude", "since", "until", "icase"].forEach((id) => $(id).addEventListener("input", schedule));
$("logs").addEventListener("input", () => { $("source").textContent = "Your edited lines"; schedule(); });
$("filters").addEventListener("submit", (e) => e.preventDefault());
$("levels").addEventListener("click", (e) => { const b = e.target.closest("button"); if (b) set("level", b.dataset.level); });
$("reset").addEventListener("click", () => { FILTERS.forEach((id) => ($(id).value = "")); $("icase").checked = false; set("level", ""); });
$("sample").addEventListener("click", loadSample);
$("file").addEventListener("change", async (e) => {
  const f = e.target.files[0];
  if (f) useLogs(await f.text(), f.name);
});
$("active").addEventListener("click", (e) => { const b = e.target.closest("[data-clear]"); if (b) set(b.dataset.clear, ""); });
$("patterns").addEventListener("click", (e) => {
  const b = e.target.closest("button");
  if (!b || !last) return;
  const t = last.summary.top[Number(b.dataset.only ?? b.dataset.hide)];
  if (b.dataset.only !== undefined) set("match", patternRegex(t.pattern));
  else set("exclude", patternRegex(t.pattern));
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
