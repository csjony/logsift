import init, { run } from "./pkg/logsift_web.js";

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const ids = ["level", "field", "match", "exclude", "since", "until", "icase"];
let timer;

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

const fmtTime = (t) => (t ? t.replace("T", " ").replace(/\.\d+/, "").replace("Z", " UTC") : "");

function render() {
  const o = options();
  $("cli").textContent = cliLine(o);
  const logs = $("logs").value;
  $("linecount").textContent = `${logs.split("\n").filter((l) => l.trim()).length} lines`;
  let out;
  try {
    out = JSON.parse(run(logs, JSON.stringify(o)));
    $("err").textContent = "";
  } catch (e) {
    $("err").textContent = e.message || String(e);
    return;
  }
  const s = out.summary;
  const by = s.by_level || {};
  const peak = s.error_rate_peak;
  $("stats").innerHTML = [
    [out.matched, `of ${out.lines} lines match`],
    [by.error || 0, "errors"],
    [by.warn || 0, "warnings"],
    [peak ? `${peak.errors}` : "0", peak ? `errors in the worst minute, ${fmtTime(peak.minute).slice(11, 16)} UTC` : "no error peak"],
    [s.first ? fmtTime(s.first).slice(11, 16) + "–" + fmtTime(s.last).slice(11, 16) : "–", "time span (UTC)"],
  ].map(([b, t]) => `<div class="stat"><b>${esc(b)}</b><span>${esc(t)}</span></div>`).join("");
  const max = Math.max(1, ...s.top.map((t) => t.count));
  $("top").tBodies[0].innerHTML = s.top.map((t) =>
    `<tr><td style="width:90px">${t.count}<div class="bar"><i style="width:${(t.count / max) * 100}%"></i></div></td><td class="mono">${esc(t.pattern)}</td></tr>`).join("")
    || `<tr><td colspan="2" class="muted">Nothing matches.</td></tr>`;
  $("fields").tBodies[0].innerHTML = out.fields.slice(0, 12).map(([k, n]) => `<tr><td class="mono">${esc(k)}</td><td>${n}</td></tr>`).join("")
    || `<tr><td colspan="2" class="muted">No structured fields in the matching lines.</td></tr>`;
  $("shown").textContent = out.matched > out.hits.length ? `(first ${out.hits.length} of ${out.matched})` : `(${out.matched})`;
  $("hits").tBodies[0].innerHTML = out.hits.map((h) => {
    const r = h.record;
    return `<tr><td class="muted">${h.line}</td><td class="mono" style="white-space:nowrap">${esc(fmtTime(r.ts))}</td>` +
      `<td>${r.level ? `<span class="lvl ${r.level}">${r.level.toUpperCase()}</span>` : ""}</td>` +
      `<td class="muted">${r.format}</td><td class="mono">${esc(r.message)}</td></tr>`;
  }).join("") || `<tr><td colspan="5" class="muted">No lines match these filters.</td></tr>`;
}

const schedule = () => { clearTimeout(timer); timer = setTimeout(render, 120); };

async function loadSample() {
  $("logs").value = await (await fetch("sample.log")).text();
  render();
}

await init();
ids.forEach((id) => $(id).addEventListener("input", schedule));
$("logs").addEventListener("input", schedule);
$("filters").addEventListener("submit", (e) => e.preventDefault());
$("sample").addEventListener("click", loadSample);
$("file").addEventListener("change", async (e) => {
  const f = e.target.files[0];
  if (f) { $("logs").value = await f.text(); render(); }
});
await loadSample();
