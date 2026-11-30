"use strict";

// Go Live dashboard. Values arrive in °C and µg/m³; conversion to °F and US AQI
// happens only for display. Health bands always apply to the stored value.

const MINUTE = 60_000, HOUR = 60 * MINUTE, DAY = 24 * HOUR;
const STALE_MS = 10 * MINUTE;      // no reading for this long: say so
const VIEWS = ["live", "trends", "daily", "data"];

const state = {
  meta: null,
  metrics: {},          // key -> metric meta
  devices: [],
  device: localStorage.getItem("device") || "",
  units: localStorage.getItem("units") || "auto",
  receiver: localStorage.getItem("receiver") || "all",   // all, desktop, phones or a phone id
  phones: [],           // paired phones, in pairing order (removed ones too, for names)
  me: null,             // { admin, tailnet, phone } for this browser
  scanner: null,
  latest: null,         // latest reading of the selected device
  recent: [],           // the selected device's readings over the last hour
  view: "live",
  trends: { metric: localStorage.getItem("trends.metric") || "pm25", range: localStorage.getItem("trends.range") || "24h", back: 0 },
  daily: { metric: localStorage.getItem("daily.metric") || "pm25", day: null, data: null },
  charts: [],           // uPlot instances to resize and destroy
};

// ---- small helpers -------------------------------------------------------

function el(tag, attrs, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v == null || v === false) continue;
    if (k === "class") e.className = v;
    else if (k === "style") e.style.cssText = v;
    else if (k.startsWith("on")) e.addEventListener(k.slice(2), v);
    else e.setAttribute(k, v === true ? "" : v);
  }
  for (const c of children.flat()) {
    if (c == null || c === false) continue;
    e.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return e;
}

function svg(tag, attrs) {
  const e = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(attrs || {})) e.setAttribute(k, v);
  return e;
}

function css(name) {
  return getComputedStyle(document.documentElement).getPropertyValue(name).trim();
}

async function api(path) {
  const res = await fetch(path, { cache: "no-store" });
  if (!res.ok) throw new Error(`${path}: ${res.status} ${await res.text()}`);
  return res.json();
}

/** A request that may need admin: sends the admin token if one is saved. Through
 *  Tailscale as an admin, the server needs no token. */
async function adminApi(path, method = "GET", body) {
  const headers = {};
  const token = localStorage.getItem("token");
  if (token) headers.Authorization = `Bearer ${token}`;
  if (body !== undefined && !(body instanceof Blob)) { headers["Content-Type"] = "application/json"; body = JSON.stringify(body); }
  const res = await fetch(path, { method, headers, body, cache: "no-store" });
  const text = await res.text();
  let json = null;
  try { json = JSON.parse(text); } catch { /* not JSON */ }
  if (!res.ok) throw new Error(json?.error || `${res.status} ${text}`);
  return json;
}

function q(params) {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v != null && v !== "") p.set(k, v);
  return p.toString();
}

const fmtTime = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const fmtDateTime = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
const fmtDay = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric", year: "numeric" });
const fmtMonth = new Intl.DateTimeFormat(undefined, { month: "short" });

function ago(ms) {
  const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (s < 60) return `${s} s ago`;
  if (s < 3600) return `${Math.round(s / 60)} min ago`;
  if (s < 86400) return `${(s / 3600).toFixed(s < 36000 ? 1 : 0)} h ago`;
  return `${Math.round(s / 86400)} d ago`;
}

function duration(ms) {
  const m = Math.round(ms / MINUTE);
  if (m < 60) return `${m} min`;
  const h = Math.floor(m / 60), r = m % 60;
  return r ? `${h} h ${r} min` : `${h} h`;
}

/** Parses "YYYY-MM-DD" as local midnight. */
function localDate(s) {
  const [y, m, d] = s.split("-").map(Number);
  return new Date(y, m - 1, d);
}

function isoDate(d) {
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
}

// ---- units, bands --------------------------------------------------------

// US AQI from PM2.5 as the Go computes it, from shared/spec.json's segments
// (/api/meta's aqi_pm25, as metric.rs and Go Live use them).
function aqiFromPm25(pm) {
  if (!(pm >= 0)) return 0;
  for (const [hi, aLo, aHi, lo, from] of state.meta.aqi_pm25) {
    if (pm <= hi) return Math.trunc((aHi - aLo) / (hi - lo) * (pm - from) + aLo);
  }
  return 500;
}

/** The longest step between bucket starts drawn as one line (shared/spec.json, as Go Live draws it). */
function gapMs(bucket) {
  return Math.max(state.meta.gap.buckets * bucket, state.meta.gap.min_ms);
}

function currentDevice() {
  return state.devices.find(d => d.address === state.device) || null;
}

/** The units shown: the Go's own setting, or the override. */
function units() {
  if (state.units === "metric") return { f: false, aqi: false };
  if (state.units === "imperial") return { f: true, aqi: true };
  const d = currentDevice();
  return { f: !!(d && d.fahrenheit), aqi: !!(d && d.pm_us_aqi) };
}

function display(metric, v, u = units()) {
  if (v == null) return null;
  if (metric === "temperature" && u.f) return v * 9 / 5 + 32;
  if (metric === "pm25" && u.aqi) return aqiFromPm25(v);
  return v;
}

function unitOf(metric, u = units()) {
  if (metric === "temperature" && u.f) return "°F";
  if (metric === "pm25" && u.aqi) return "US AQI";
  return state.metrics[metric].unit;
}

function fmt(metric, v, u = units()) {
  if (v == null || Number.isNaN(v)) return "—";
  // Halves round away from zero, as on the server and the phone (Intl alone
  // would round 23.45, stored as 23.4499…, down).
  const dec = state.metrics[metric].decimals, p = 10 ** dec, d = display(metric, v, u);
  const rounded = (Math.sign(d) * Math.round(Math.abs(d) * p) / p) || 0;
  return rounded.toLocaleString(undefined, { maximumFractionDigits: dec, minimumFractionDigits: dec });
}

function withUnit(metric, v, u = units()) {
  const unit = unitOf(metric, u);
  const n = fmt(metric, v, u);
  return unit.startsWith("°") || unit === "%" ? `${n}${unit}` : `${n} ${unit}`;
}

function bandOf(metric, v) {
  if (v == null) return null;
  return state.metrics[metric].bands.find(b => b.up_to == null || v <= b.up_to) || null;
}

function bandPill(band) {
  if (!band) return null;
  return el("span", { class: "band", style: `--c:${band.color}` }, band.label);
}

/** White or near-black text for a label inside a fill. */
function inkOn(hex) {
  const c = [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255).map(x => x <= 0.03928 ? x / 12.92 : ((x + 0.055) / 1.055) ** 2.4);
  const L = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
  return (1.05) / (L + 0.05) >= 3.6 ? "#ffffff" : "#0b0b0b";
}

// ---- receivers -----------------------------------------------------------

// Who heard a reading: this machine's scanner (phone id null) or a paired phone.
// Colours follow the receiver, never its rank: the desktop takes slot 1 and
// phones the next slots in pairing order, so a filter never repaints them.

function phoneById(id) {
  return state.phones.find(p => p.id === id) || null;
}

function receiverName(id) {
  if (id == null) return "Desktop";
  return phoneById(id)?.name ?? `Phone ${id}`;
}

function receiverColor(id) {
  if (id == null) return css("--rx-1");
  const i = state.phones.findIndex(p => p.id === id);
  // More phones than slots share the last one rather than cycling back.
  return css(`--rx-${Math.min(state.meta.receiver_slots, (i < 0 ? state.phones.length : i) + 2)}`);
}

/** The colour of a bucket heard by `rx` ([[id, count], …]): its receiver's, or Mixed. */
function bucketColor(rx) {
  return rx.length === 1 ? receiverColor(rx[0][0]) : css("--rx-mixed");
}

function receiverParam() {
  return state.receiver === "all" ? null : state.receiver;
}

/** "Heard here", or "Via Pixel 8 · synced 4 min ago". */
function viaBadge(r) {
  if (!r) return null;
  if (r.phone_id == null) return el("span", { class: "via", style: `--c:${receiverColor(null)}` }, "Heard here");
  const p = phoneById(r.phone_id);
  return el("span", { class: "via", style: `--c:${receiverColor(r.phone_id)}` },
    `Via ${receiverName(r.phone_id)}${p?.last_push ? ` · synced ${ago(p.last_push)}` : ""}`);
}

/** A legend for the receivers in a set of buckets, with Mixed when buckets share. */
function receiverLegend(points) {
  const ids = [], seen = new Set();
  let mixed = false;
  for (const p of points) {
    const rx = p[5] || [];
    if (rx.length > 1) mixed = true;
    for (const [id] of rx) if (!seen.has(id)) { seen.add(id); ids.push(id); }
  }
  if (!ids.some(id => id != null)) return null;   // all the desktop's: nothing to tell apart
  ids.sort((a, b) => (a ?? -1) - (b ?? -1));
  const item = (color, label) => el("span", {}, el("span", { class: "swatch", style: `background:${color}` }), label);
  return el("div", { class: "rx-legend" }, "Heard by",
    ids.map(id => item(receiverColor(id), receiverName(id))),
    mixed ? item(css("--rx-mixed"), "Mixed") : null);
}

/** "Desktop", "Pixel 8", or "Desktop 4 · Pixel 8 1". */
function receiverWords(rx) {
  if (!rx || !rx.length) return "";
  if (rx.length === 1) return receiverName(rx[0][0]);
  return rx.map(([id, n]) => `${receiverName(id)} ${n}`).join(" · ");
}

function receiverFilter(onchange) {
  if (!state.phones.length) return null;
  const opts = [["all", "Everyone"], ["desktop", "Desktop"]];
  if (state.phones.length > 1) opts.push(["phones", "Any phone"]);
  for (const p of state.phones) opts.push([String(p.id), p.revoked_at ? `${p.name} (removed)` : p.name]);
  return el("label", {}, "Heard by", el("select", {
    onchange: e => { state.receiver = e.target.value; localStorage.setItem("receiver", state.receiver); onchange(); },
  }, opts.map(([v, l]) => el("option", { value: v, selected: v === state.receiver }, l))));
}

// ---- tooltip -------------------------------------------------------------

const tip = document.getElementById("tooltip");

function showTip(x, y, children) {
  tip.replaceChildren(...children.filter(Boolean));
  tip.hidden = false;
  const r = tip.getBoundingClientRect();
  let left = x + 14, top = y + 14;
  if (left + r.width > innerWidth - 8) left = x - r.width - 14;
  if (top + r.height > innerHeight - 8) top = y - r.height - 14;
  tip.style.left = `${Math.max(8, left)}px`;
  tip.style.top = `${Math.max(8, top)}px`;
}

function hideTip() { tip.hidden = true; }

// ---- status header -------------------------------------------------------

function renderStatus() {
  const s = document.getElementById("status");
  const parts = [];
  if (state.scanner) {
    const cls = state.scanner.state === "scanning" ? "on" : state.scanner.state === "starting" ? "" : "bad";
    parts.push(el("span", {}, el("span", { class: `pulse ${cls}`, "aria-hidden": "true" }), state.scanner.detail));
  }
  const d = currentDevice();
  if (state.latest) {
    const stale = Date.now() - state.latest.time > STALE_MS;
    const via = state.latest.phone_id != null ? ` via ${receiverName(state.latest.phone_id)}` : "";
    parts.push(el("span", { class: stale ? "warn" : "" }, stale ? `⚠ No new reading since ${ago(state.latest.time)}${via}` : `Measured ${ago(state.latest.time)}${via}`));
  }
  if (d && d.last_rssi != null && d.last_heard && Date.now() - d.last_heard < STALE_MS) parts.push(el("span", {}, `${d.last_rssi} dBm`));
  s.replaceChildren(...parts);
}

// ---- filters -------------------------------------------------------------

function deviceLabel(d) {
  return d.name ? `${d.name} (${d.address.slice(-5)})` : d.address;
}

function commonFilters() {
  const out = [];
  if (state.devices.length > 1) {
    const sel = el("select", { onchange: e => { state.device = e.target.value; localStorage.setItem("device", state.device); reloadDevice(); } },
      state.devices.map(d => el("option", { value: d.address, selected: d.address === state.device }, deviceLabel(d))));
    out.push(el("label", {}, "Go", sel));
  }
  const u = el("select", { onchange: e => { state.units = e.target.value; localStorage.setItem("units", state.units); render(); } },
    el("option", { value: "auto", selected: state.units === "auto" }, "As the Go shows"),
    el("option", { value: "metric", selected: state.units === "metric" }, "°C · µg/m³"),
    el("option", { value: "imperial", selected: state.units === "imperial" }, "°F · US AQI"));
  out.push(el("label", {}, "Units", u));
  return out;
}

function metricSelect(current, onchange) {
  return el("label", {}, "Metric", el("select", { onchange: e => onchange(e.target.value) },
    state.meta.metrics.map(m => el("option", { value: m.key, selected: m.key === current }, m.label))));
}

function segmented(options, current, onchange) {
  return el("div", { class: "seg", role: "group" }, options.map(([value, label]) =>
    el("button", { type: "button", "aria-pressed": String(value === current), onclick: () => onchange(value) }, label)));
}

// ---- sparkline -----------------------------------------------------------

/** A last-hour line in the de-emphasis ink, the latest point in the accent. */
function sparkline(container, points, metric) {
  container.replaceChildren();
  const w = container.clientWidth, h = container.clientHeight;
  if (!w || points.length < 2) return;
  const now = Date.now(), from = now - HOUR;
  const vals = points.map(p => display(metric, p[1]));
  let lo = Math.min(...vals), hi = Math.max(...vals);
  if (hi - lo < 1e-9) { lo -= 1; hi += 1; }
  const pad = 5;
  const x = t => ((t - from) / HOUR) * (w - 2 * pad) + pad;
  const y = v => h - pad - ((v - lo) / (hi - lo)) * (h - 2 * pad);
  const s = svg("svg", { width: w, height: h, role: "img", "aria-label": `Last hour: ${fmt(metric, Math.min(...points.map(p => p[1])))} to ${fmt(metric, Math.max(...points.map(p => p[1])))} ${unitOf(metric)}` });
  let d = "";
  points.forEach((p, i) => {
    const gap = i === 0 || p[0] - points[i - 1][0] > state.meta.gap.min_ms;
    d += `${gap ? "M" : "L"}${x(p[0]).toFixed(1)},${y(vals[i]).toFixed(1)}`;
  });
  s.append(svg("path", { d, fill: "none", stroke: css("--ink-2"), "stroke-width": 2, "stroke-linejoin": "round", "stroke-linecap": "round", opacity: 0.7 }));
  const last = points[points.length - 1];
  s.append(svg("circle", { cx: x(last[0]), cy: y(vals[vals.length - 1]), r: 4, fill: css("--accent"), stroke: css("--surface"), "stroke-width": 2 }));
  container.append(s);
}

// ---- live view -----------------------------------------------------------

function renderLive() {
  const root = document.getElementById("view-live");
  const r = state.latest;
  if (!r) {
    root.replaceChildren(el("div", { class: "card empty-state" },
      el("h2", {}, "Waiting for the Go"),
      el("p", {}, "No readings yet. Readings appear here as soon as the server hears the Go's broadcast (custom firmware with BTHome)."),
      state.scanner ? el("p", {}, state.scanner.detail) : null));
    return;
  }
  const series = m => state.recent.filter(x => x[m] != null).map(x => [x.time, x[m]]);
  const tile = (m, hero) => {
    const meta = state.metrics[m];
    const v = r[m];
    const band = bandOf(m, v);
    const spark = el("div", { class: "spark" });
    const node = el("div", { class: hero ? "card hero" : "card tile", style: band ? `--c:${band.color}` : "" },
      el("div", {},
        el("div", { class: "label" }, hero ? `${meta.label} · now` : meta.label, hero ? viaBadge(r) : null),
        el("div", { class: "value" }, fmt(m, v), el("span", { class: "unit" }, unitOf(m))),
        bandPill(band),
        m === "temperature" ? correctionNote() : null,
        hero && meta.guidance ? el("p", { class: "guidance" }, meta.guidance) : null),
      hero ? el("div", {}, el("div", { class: "label" }, "Last hour"), spark) : spark);
    requestAnimationFrame(() => sparkline(spark, series(m), m));
    return node;
  };
  const others = ["pm1", "pm10", "co2", "temperature", "humidity", "battery"];
  root.replaceChildren(tile("pm25", true), el("div", { class: "live-grid" }, others.map(m => tile(m, false))));
}

/** The Go's own temperature correction, as a phone last read it; the Go applies it before broadcasting. */
function correctionNote() {
  const c = currentDevice()?.correction;
  if (!c) return null;
  const u = units();
  const offset = u.f ? c.intercept * 9 / 5 : c.intercept;
  const text = !c.custom ? "Uncorrected on the Go"
    : `Corrected on the Go by ${offset > 0 ? "+" : ""}${offset.toFixed(1)}${u.f ? "°F" : "°C"}${c.scale !== 1 ? ` (×${c.scale.toFixed(3)})` : ""}`;
  return el("div", { class: "muted", style: "font-size:12px", title: `Checked ${fmtDateTime.format(c.checked_at)} by a phone` }, text);
}

// ---- uPlot charts --------------------------------------------------------

function destroyCharts() {
  for (const c of state.charts) c.destroy();
  state.charts = [];
}

window.addEventListener("resize", () => {
  for (const c of state.charts) {
    const host = c.root.parentElement;
    if (host) c.setSize({ width: host.clientWidth, height: c.height });
  }
  if (state.view === "live") renderLive();
});

/** Y range: PM and battery start at zero, CO₂ shows outdoor air (~420 ppm). */
function yRange(metric) {
  return (u, lo, hi) => {
    if (lo == null || hi == null) return [0, 1];
    let floor = lo, ceil = hi;
    const pad = Math.max((hi - lo) * 0.1, metric === "temperature" ? 0.5 : 1);
    if (["pm25", "pm1", "pm10", "battery"].includes(metric)) floor = 0;
    else if (metric === "co2") floor = Math.min(lo - pad, 400);
    else floor = lo - pad;
    ceil = hi + pad;
    if (metric === "battery" || metric === "humidity") ceil = Math.min(ceil, 100);
    return [floor, ceil];
  };
}

/**
 * A trend chart: the bucket average as a line, the min–max range as a wash,
 * and the metric's health bands faintly behind. points: [start, avg, min, max, count].
 */
function trendChart(host, metric, points, win, height) {
  const u0 = units(), bucket = win.bucket;
  const xs = [], avg = [], mins = [], maxs = [], counts = [], starts = [], rxs = [];
  points.forEach((p, i) => {
    if (i > 0 && p[0] - points[i - 1][0] > gapMs(bucket)) {
      xs.push((points[i - 1][0] + bucket) / 1000); avg.push(null); mins.push(null); maxs.push(null); counts.push(0); starts.push(null); rxs.push(null);
    }
    xs.push((p[0] + bucket / 2) / 1000);
    avg.push(display(metric, p[1], u0)); mins.push(display(metric, p[2], u0)); maxs.push(display(metric, p[3], u0));
    counts.push(p[4]); starts.push(p[0]); rxs.push(p[5] || []);
  });
  // A strip above the plot says who heard each bucket, once a phone is among them.
  const strip = rxs.some(rx => rx && rx.some(([id]) => id != null));
  // A point with no neighbour draws no line, so mark it with a dot.
  const isolated = avg.flatMap((v, i) => v != null && avg[i - 1] == null && avg[i + 1] == null ? [i] : []);
  const accent = css("--accent"), wash = css("--accent-wash"), ink2 = css("--ink-2"), grid = css("--grid"), axis = css("--axis");
  const bands = state.metrics[metric].bands;
  const axisStyle = { stroke: ink2, grid: { stroke: grid, width: 1 }, ticks: { stroke: axis, width: 1, size: 4 }, font: "12px system-ui, sans-serif" };

  const drawBands = u => {
    if (!bands.length) return;
    const ctx = u.ctx, { left, top, width, height: h } = u.bbox;
    const dpr = uPlot.pxRatio;
    let lower = -Infinity;
    ctx.save();
    ctx.font = `${11 * dpr}px system-ui, sans-serif`;
    ctx.textAlign = "right";
    for (const b of bands) {
      const lo = Math.max(display(metric, lower === -Infinity ? 0 : lower, u0), u.scales.y.min);
      const hi = b.up_to == null ? u.scales.y.max : Math.min(display(metric, b.up_to, u0), u.scales.y.max);
      lower = b.up_to ?? Infinity;
      if (hi <= lo) continue;
      const y1 = u.valToPos(hi, "y", true), y0 = u.valToPos(lo, "y", true);
      ctx.globalAlpha = 0.09;
      ctx.fillStyle = b.color;
      ctx.fillRect(left, y1, width, y0 - y1);
      if (y0 - y1 > 16 * dpr) {
        ctx.globalAlpha = 1;
        ctx.fillStyle = ink2;
        ctx.fillText(b.label, left + width - 6 * dpr, y1 + 13 * dpr);
      }
      if (lower === Infinity) break;
    }
    ctx.restore();
  };

  const drawStrip = u => {
    if (!strip) return;
    const ctx = u.ctx, dpr = uPlot.pxRatio, { left, top, width } = u.bbox;
    const y = top - 9 * dpr, h = 5 * dpr;
    // Runs of neighbouring buckets with the same colour draw as one block,
    // with a 2px gap where the receiver changes or the data stops.
    const runs = [];
    rxs.forEach((rx, i) => {
      if (!rx || !rx.length) return;
      const color = bucketColor(rx), from = starts[i], to = starts[i] + bucket;
      const last = runs[runs.length - 1];
      if (last && last.color === color && last.to === from) last.to = to;
      else runs.push({ color, from, to });
    });
    ctx.save();
    for (const r of runs) {
      const x0 = Math.max(left, u.valToPos(r.from / 1000, "x", true));
      const x1 = Math.min(left + width, u.valToPos(r.to / 1000, "x", true));
      if (x1 <= x0) continue;
      ctx.fillStyle = r.color;
      ctx.fillRect(x0, y, Math.max(dpr, x1 - x0 - (x1 - x0 > 6 * dpr ? 2 * dpr : 0)), h);
    }
    ctx.restore();
  };

  const opts = {
    width: host.clientWidth,
    height,
    padding: [strip ? 18 : 12, 8, 0, 0],
    legend: { show: false },
    cursor: { drag: { x: false, y: false }, points: { size: 9, width: 2, stroke: css("--surface"), fill: accent }, y: false },
    // The whole selected window, however much of it has data: uPlot can't size
    // a time axis from a single point and spreads it over years.
    scales: { x: { time: true, range: () => [win.from / 1000, win.to / 1000] }, y: { range: yRange(metric) } },
    axes: [
      { ...axisStyle },
      { ...axisStyle, size: 52, values: (u, ticks) => ticks.map(v => v.toLocaleString(undefined, { maximumFractionDigits: (ticks[1] - ticks[0]) < 1 ? 1 : 0 })) },
    ],
    series: [
      {},
      { label: "Average", stroke: accent, width: 2, points: { show: false, size: 8, fill: accent, filter: () => isolated.length ? isolated : null }, spanGaps: false },
      { label: "Min", stroke: "transparent", points: { show: false }, spanGaps: false },
      { label: "Max", stroke: "transparent", points: { show: false }, spanGaps: false },
    ],
    bands: [{ series: [3, 2], fill: wash }],
    hooks: {
      drawClear: [drawBands],
      draw: [drawStrip],
      setCursor: [u => {
        const i = u.cursor.idx;
        if (i == null || avg[i] == null || u.cursor.left < 0) return hideTip();
        const rect = u.over.getBoundingClientRect();
        const start = starts[i];
        const when = bucket >= DAY ? fmtDay.format(start) : `${fmtDateTime.format(start)} – ${fmtTime.format(start + bucket)}`;
        const raw = points.find(p => p[0] === start);
        showTip(rect.left + u.cursor.left, rect.top + u.cursor.top, [
          el("div", { class: "t" }, when),
          el("div", { class: "row" }, el("span", { class: "key", style: `--k:${accent}` }), el("strong", {}, withUnit(metric, raw[1], u0)), el("span", { class: "muted" }, "average")),
          el("div", { class: "muted" }, `Range ${fmt(metric, raw[2], u0)}–${fmt(metric, raw[3], u0)} · ${raw[4]} reading${raw[4] === 1 ? "" : "s"}`),
          bandPill(bandOf(metric, raw[1])),
          strip && raw[5] ? el("div", { class: "row muted" }, el("span", { class: "key", style: `--k:${bucketColor(raw[5])}` }),
            raw[5].length === 1 && raw[5][0][0] == null ? "Heard by the desktop" : raw[5].length === 1 ? `Via ${receiverName(raw[5][0][0])}` : receiverWords(raw[5])) : null,
        ]);
      }],
    },
  };
  host.replaceChildren();
  const chart = new uPlot(opts, [xs, avg, mins, maxs], host);
  chart.over.addEventListener("mouseleave", hideTip);
  state.charts.push(chart);
  return chart;
}

function bucketWords(ms) {
  if (ms >= DAY) return "day";
  if (ms >= HOUR) return ms === HOUR ? "hour" : `${ms / HOUR} hours`;
  return ms === MINUTE ? "minute" : `${ms / MINUTE} minutes`;
}

/** Average, low and high over a set of buckets. */
function summarize(points) {
  let sum = 0, n = 0, lo = Infinity, hi = -Infinity;
  for (const p of points) { sum += p[1] * p[4]; n += p[4]; lo = Math.min(lo, p[2]); hi = Math.max(hi, p[3]); }
  return n ? { avg: sum / n, min: lo, max: hi, n } : null;
}

function summaryRow(metric, s) {
  if (!s) return null;
  const item = (k, v) => el("div", {}, el("span", { class: "k" }, k), el("span", { class: "v" }, v));
  return el("div", { class: "summary" },
    item("Average", withUnit(metric, s.avg)), item("Lowest", withUnit(metric, s.min)), item("Highest", withUnit(metric, s.max)),
    item("Readings", s.n.toLocaleString()));
}

function bucketTable(metric, points, bucket) {
  const u0 = units();
  const heardBy = state.phones.length > 0;
  return el("details", { class: "table" }, el("summary", {}, "Show as a table"),
    el("div", { class: "table-wrap" }, el("table", {},
      el("thead", {}, el("tr", {}, el("th", {}, "Time"), el("th", {}, `Average (${unitOf(metric)})`), el("th", {}, "Lowest"), el("th", {}, "Highest"), el("th", {}, "Readings"),
        state.metrics[metric].bands.length ? el("th", {}, "Band") : null, heardBy ? el("th", {}, "Heard by") : null)),
      el("tbody", {}, points.slice().reverse().map(p => el("tr", {},
        el("td", {}, bucket >= DAY ? fmtDay.format(p[0]) : fmtDateTime.format(p[0])),
        el("td", {}, fmt(metric, p[1], u0)), el("td", {}, fmt(metric, p[2], u0)), el("td", {}, fmt(metric, p[3], u0)), el("td", {}, p[4]),
        state.metrics[metric].bands.length ? el("td", {}, bandOf(metric, p[1])?.label ?? "") : null,
        heardBy ? el("td", {}, receiverWords(p[5])) : null))))));
}

// ---- trends view ---------------------------------------------------------

let trendsTimer = null;

const RANGE_NAMES = { "1h": "the last hour", "4h": "the last 4 hours", "24h": "the last 24 hours", "7d": "the last 7 days", "30d": "the last 30 days", "1y": "the last year" };
const fmtShortDay = new Intl.DateTimeFormat(undefined, { month: "short", day: "numeric", year: "numeric" });

/** ‹ the period shown › : steps whole spans back and forward; the label returns to now. */
function periodNav(win) {
  const { range, back } = state.trends;
  const go = b => { state.trends.back = Math.max(0, b); renderTrends(true); };
  const long = win.to - win.from > DAY;
  const label = back === 0 ? `Showing ${RANGE_NAMES[range] || range}`
    : long ? `${fmtShortDay.format(win.from)} – ${fmtShortDay.format(win.to - 1)}`
    : `${fmtDateTime.format(win.from)} – ${fmtDateTime.format(win.to)}`;
  return el("div", { class: "period" },
    el("button", { class: "seg-btn", type: "button", "aria-label": "Earlier", onclick: () => go(back + 1) }, "‹"),
    el("button", { class: "period-label", type: "button", title: back ? "Back to now" : null, disabled: back === 0, onclick: () => go(0) }, label),
    el("button", { class: "seg-btn", type: "button", "aria-label": "Later", disabled: back === 0, onclick: () => go(back - 1) }, "›"));
}

async function renderTrends(keepFrame) {
  const root = document.getElementById("view-trends");
  const { metric, range, back } = state.trends;
  const meta = state.metrics[metric];
  const chartHost = root.querySelector(".chart");
  if (keepFrame && chartHost) chartHost.classList.add("loading");
  let data;
  try {
    data = await api(`api/series?${q({ metric, range, back: back || null, device: state.device, receiver: receiverParam() })}`);
  } catch (e) {
    root.replaceChildren(el("div", { class: "card" }, el("p", { class: "result error" }, String(e))));
    return;
  }
  if (state.view !== "trends" || state.trends.metric !== metric || state.trends.range !== range || state.trends.back !== back) return;
  destroyCharts();
  const host = el("div", { class: "chart" });
  const s = summarize(data.points);
  const card = el("div", { class: "card" },
    el("div", { class: "chart-head" },
      el("h2", {}, `${meta.label} (${unitOf(metric)})`),
      el("span", { class: "sub" }, `Average per ${bucketWords(data.window.bucket)}; the shaded wash is the range of readings`)),
    periodNav(data.window),
    summaryRow(metric, s),
    receiverLegend(data.points),
    data.points.length ? host : el("p", { class: "empty-state" }, "No readings in this range."),
    meta.guidance ? el("p", { class: "sub", style: "margin-top:12px" }, meta.guidance) : null,
    data.points.length ? bucketTable(metric, data.points, data.window.bucket) : null);
  root.replaceChildren(card);
  if (data.points.length) trendChart(host, metric, data.points, data.window, Math.max(280, Math.min(420, innerHeight - 380)));
}

function scheduleTrendsRefresh() {
  clearInterval(trendsTimer);
  trendsTimer = setInterval(() => {
    if (state.view === "trends" && !document.hidden && state.trends.back === 0) renderTrends(true);
  }, 60_000);
}

// ---- daily view ----------------------------------------------------------

async function loadDaily() {
  const { metric } = state.daily;
  const data = await api(`api/daily?${q({ metric, device: state.device, receiver: receiverParam() })}`);
  if (state.daily.metric !== metric) return null;
  state.daily.data = data;
  if (!state.daily.day || !data.days.some(d => d.date === state.daily.day)) {
    state.daily.day = data.days.length ? data.days[data.days.length - 1].date : null;
  }
  return data;
}

/** Colour of a day: its band for metrics with bands, else a one-hue ramp over the year's range. */
function dayColorFn(metric, days) {
  const bands = state.metrics[metric].bands;
  if (bands.length) return d => bandOf(metric, d.avg).color;
  const ramp = [1, 2, 3, 4, 5, 6, 7].map(i => css(`--seq-${i}`));
  const avgs = days.map(d => d.avg);
  const lo = Math.min(...avgs), hi = Math.max(...avgs);
  const step = (hi - lo) / ramp.length || 1;
  const fn = d => ramp[Math.min(ramp.length - 1, Math.floor((d.avg - lo) / step))];
  fn.scale = { lo, hi, ramp };
  return fn;
}

function calendar(metric, data, onSelect) {
  const days = new Map(data.days.map(d => [d.date, d]));
  const color = dayColorFn(metric, data.days);
  const cell = 13, gap = 2, left = 30, top = 18;
  const first = localDate(data.from), last = localDate(data.to);
  const start = new Date(first); start.setDate(start.getDate() - start.getDay()); // back to Sunday
  const weeks = Math.ceil(((last - start) / DAY + 1) / 7);
  const width = left + weeks * (cell + gap), height = top + 7 * (cell + gap);
  const s = svg("svg", { width, height, role: "grid", "aria-label": `Daily average ${state.metrics[metric].label}, one square per day` });
  ["Mon", "Wed", "Fri"].forEach((name, i) => {
    const t = svg("text", { x: 0, y: top + (2 * i + 1) * (cell + gap) + cell - 2 }); t.textContent = name; s.append(t);
  });
  let lastMonth = -1;
  for (let d = new Date(start), i = 0; d <= last; d.setDate(d.getDate() + 1), i++) {
    const week = Math.floor(i / 7), dow = d.getDay();
    const x = left + week * (cell + gap), y = top + dow * (cell + gap);
    if (d < first) continue;
    if (d.getDate() <= 7 && dow === 0 && d.getMonth() !== lastMonth) {
      lastMonth = d.getMonth();
      const t = svg("text", { x, y: 11 }); t.textContent = fmtMonth.format(d); s.append(t);
    }
    const key = isoDate(d);
    const day = days.get(key);
    const r = svg("rect", { x, y, width: cell, height: cell, rx: 3, fill: day ? color(day) : css("--empty"), class: day ? "day" : "" });
    if (day) {
      r.setAttribute("tabindex", "0");
      r.setAttribute("aria-label", `${fmtDay.format(localDate(key))}: average ${withUnit(metric, day.avg)}`);
      if (key === state.daily.day) r.classList.add("selected");
      const show = ev => {
        const b = bandOf(metric, day.avg);
        const box = r.getBoundingClientRect();
        showTip(ev.clientX ?? box.right, ev.clientY ?? box.bottom, [
          el("div", { class: "t" }, fmtDay.format(localDate(key))),
          el("div", { class: "row" }, el("strong", {}, withUnit(metric, day.avg)), el("span", { class: "muted" }, "average")),
          el("div", { class: "muted" }, `Range ${fmt(metric, day.min)}–${fmt(metric, day.max)} · ${duration(day.measured_ms)} measured`),
          bandPill(b)]);
      };
      r.addEventListener("pointermove", show);
      r.addEventListener("focus", show);
      r.addEventListener("pointerleave", hideTip);
      r.addEventListener("blur", hideTip);
      r.addEventListener("click", () => onSelect(key));
      r.addEventListener("keydown", e => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); onSelect(key); } });
    }
    s.append(r);
  }
  const legend = el("div", { class: "legend" });
  if (color.scale) {
    legend.append(el("span", {}, `Daily average: ${withUnit(metric, color.scale.lo)}`,
      el("span", { class: "ramp" }, color.scale.ramp.map(c => el("span", { style: `background:${c}` }))), withUnit(metric, color.scale.hi)));
  } else {
    legend.append(el("span", {}, "Daily average:"));
    for (const b of state.metrics[metric].bands) legend.append(el("span", {}, el("span", { class: "swatch", style: `background:${b.color}` }), b.label));
  }
  legend.append(el("span", {}, el("span", { class: "swatch", style: `background:${css("--empty")}` }), "No readings"));
  return el("div", {}, el("div", { class: "calendar" }, s), legend);
}

function bandBar(metric, day) {
  const bands = state.metrics[metric].bands;
  if (!bands.length || !day.measured_ms) return null;
  const parts = bands.map((b, i) => ({ b, ms: day.band_ms[i] })).filter(p => p.ms > 0);
  return el("div", {},
    el("div", { class: "segbar", role: "img", "aria-label": parts.map(p => `${p.b.label} ${duration(p.ms)}`).join(", ") },
      parts.map(p => {
        const share = p.ms / day.measured_ms;
        const seg = el("div", { style: `flex:${p.ms} 1 0;background:${p.b.color};color:${inkOn(p.b.color)}` }, share >= 0.09 ? `${Math.round(share * 100)}%` : "");
        seg.addEventListener("pointermove", ev => showTip(ev.clientX, ev.clientY, [
          el("div", { class: "row" }, el("strong", {}, duration(p.ms)), el("span", { class: "muted" }, `${Math.round(share * 100)}%`)), bandPill(p.b)]));
        seg.addEventListener("pointerleave", hideTip);
        return seg;
      })),
    el("div", { class: "legend", style: "margin-top:4px" }, parts.map(p => el("span", {}, el("span", { class: "swatch", style: `background:${p.b.color}` }), `${p.b.label} · ${duration(p.ms)}`))));
}

/** How long each receiver's readings covered, when a phone is among them. */
function dayReceivers(day) {
  const rx = day.receiver_ms || [];
  if (!rx.some(([id]) => id != null)) return null;
  return el("div", { class: "rx-legend", style: "margin:6px 0 8px" }, "Heard by",
    rx.slice().sort((a, b) => (a[0] ?? -1) - (b[0] ?? -1)).map(([id, ms]) =>
      el("span", {}, el("span", { class: "swatch", style: `background:${receiverColor(id)}` }), `${receiverName(id)} · ${duration(ms)}`)));
}

async function renderDayDetail(container, metric) {
  const data = state.daily.data;
  const day = data && data.days.find(d => d.date === state.daily.day);
  if (!day) { container.replaceChildren(); return; }
  const host = el("div", { class: "chart" });
  container.replaceChildren(el("div", { class: "card" },
    el("div", { class: "day-head" }, el("h2", {}, fmtDay.format(localDate(day.date))), el("span", { class: "sub" }, `${duration(day.measured_ms)} measured · ${day.count.toLocaleString()} readings`)),
    summaryRow(metric, { avg: day.avg, min: day.min, max: day.max, n: day.count }),
    state.metrics[metric].bands.length ? el("h2", { style: "font-size:14px;margin-top:6px" }, "Time in each band") : null,
    bandBar(metric, day),
    el("h2", { style: "font-size:14px;margin:14px 0 6px" }, "Through the day"),
    dayReceivers(day),
    host));
  const series = await api(`api/series?${q({ metric, from: day.start, to: day.end, bucket: 5 * MINUTE, device: state.device, receiver: receiverParam() })}`);
  if (state.daily.day !== day.date || state.daily.metric !== metric) return;
  destroyCharts();
  if (series.points.length) trendChart(host, metric, series.points, series.window, 240);
}

function dailyTable(metric, data) {
  const bands = state.metrics[metric].bands;
  const viaPhone = d => (d.receiver_ms || []).reduce((ms, [id, t]) => id == null ? ms : ms + t, 0);
  const phones = data.days.some(d => viaPhone(d) > 0);
  return el("details", { class: "table" }, el("summary", {}, "Show as a table"),
    el("div", { class: "table-wrap" }, el("table", {},
      el("thead", {}, el("tr", {}, el("th", {}, "Day"), el("th", {}, `Average (${unitOf(metric)})`), el("th", {}, "Lowest"), el("th", {}, "Highest"), el("th", {}, "Measured"),
        phones ? el("th", {}, "Via phone") : null, bands.map(b => el("th", {}, b.label)))),
      el("tbody", {}, data.days.slice().reverse().map(d => el("tr", {},
        el("td", {}, fmtDay.format(localDate(d.date))), el("td", {}, fmt(metric, d.avg)), el("td", {}, fmt(metric, d.min)), el("td", {}, fmt(metric, d.max)),
        el("td", {}, duration(d.measured_ms)), phones ? el("td", {}, viaPhone(d) ? duration(viaPhone(d)) : "–") : null,
        bands.map((b, i) => el("td", {}, d.band_ms[i] ? duration(d.band_ms[i]) : "–"))))))));
}

async function renderDaily() {
  const root = document.getElementById("view-daily");
  const { metric } = state.daily;
  let data;
  try {
    data = await loadDaily();
  } catch (e) {
    root.replaceChildren(el("div", { class: "card" }, el("p", { class: "result error" }, String(e))));
    return;
  }
  if (!data || state.view !== "daily") return;
  const meta = state.metrics[metric];
  const detail = el("div", { style: "margin-top:16px" });
  const select = key => {
    state.daily.day = key;
    root.querySelectorAll("rect.day.selected").forEach(r => r.classList.remove("selected"));
    root.querySelector(`rect[aria-label^="${CSS.escape(fmtDay.format(localDate(key)))}"]`)?.classList.add("selected");
    renderDayDetail(detail, metric);
  };
  root.replaceChildren(
    el("div", { class: "card" },
      el("h2", {}, `${meta.label}, day by day`),
      el("p", { class: "sub" }, meta.bands.length
        ? "Each square is a day, coloured by its average's band. The PM bands are defined on 24-hour averages, so this is the view they were made for."
        : "Each square is a day, darker for a higher average."),
      data.days.length ? calendar(metric, data, select) : el("p", { class: "empty-state" }, "No readings in the last year."),
      data.days.length ? dailyTable(metric, data) : null),
    detail);
  renderDayDetail(detail, metric);
}

// ---- data view -----------------------------------------------------------

const isAndroid = /Android/i.test(navigator.userAgent);

/** The phone's model, where the browser will say (Chrome on Android), for its name. */
async function phoneModel() {
  try {
    const v = await navigator.userAgentData?.getHighEntropyValues(["model"]);
    if (v?.model) return v.model;
  } catch { /* not offered */ }
  return isAndroid ? "Phone" : "";
}

async function loadMe() {
  try { state.me = await adminApi("api/me"); } catch { state.me = { admin: false, tailnet: false, phone: null }; }
}

async function loadPhones() {
  state.phones = await api("api/phones");
  if (state.receiver !== "all" && !["desktop", "phones"].includes(state.receiver) && !phoneById(Number(state.receiver))) {
    state.receiver = "all";
  }
}

/** For a browser without admin: how to get it. */
function adminCard() {
  const token = el("input", { type: "password", placeholder: "Admin token", autocomplete: "off", size: 34, value: localStorage.getItem("token") || "" });
  const result = el("div", { class: "result" });
  const save = el("button", { class: "btn", type: "button" }, "Use token");
  save.addEventListener("click", async () => {
    localStorage.setItem("token", token.value.trim());
    await loadMe();
    if (state.me.admin) renderData();
    else { result.className = "result error"; result.textContent = "That isn't the admin token."; }
  });
  return el("div", { class: "card" },
    el("h2", {}, "Admin"),
    el("p", { class: "sub" }, state.me?.tailnet
      ? "Your Tailscale login isn't in the server's admins. Add it to admins in the server's config, or use the admin token, to pair phones and import."
      : "Pairing phones and importing need admin. Open this page at the server's Tailscale address (https://…ts.net) as an admin and no token is needed; otherwise use the admin token, which ",
      state.me?.tailnet ? null : el("code", {}, "golive-server token"), state.me?.tailnet ? null : " prints."),
    el("div", { class: "form-row" }, token, save), result);
}

/** The pairing link as a QR code, and on a phone a button that opens it. */
function pairingPanel(reply, onDone) {
  const img = el("img", { alt: `QR code to pair ${reply.phone.name}`, src: `data:image/svg+xml;charset=utf-8,${encodeURIComponent(reply.qr)}` });
  const done = el("button", { class: "btn secondary", type: "button", onclick: onDone }, "Done");
  return el("div", { class: "pairing" },
    isAndroid ? null : img,
    el("div", { class: "steps" },
      isAndroid
        ? el("p", {}, el("a", { class: "btn big", href: reply.url }, "Open in Go Live"))
        : el("p", {}, `Scan this with ${reply.phone.name}: in Go Live, Settings → Server sync → Scan pairing code, or with the phone's camera.`),
      el("p", { class: "muted" }, isAndroid
        ? "Go Live asks you to confirm, then sends its readings here every 15 minutes, or when you tap Sync now."
        : "Go Live asks to confirm, then sends its readings here every 15 minutes, or on Sync now."),
      el("p", { class: "muted" }, "This code is the phone's key to the server: don't share it. Pair the phone again for a new one; the old one then stops working."),
      isAndroid ? el("details", {}, el("summary", { class: "muted" }, "Show the QR code instead"), img) : null,
      done));
}

function phonesCard() {
  const admin = !!state.me?.admin;
  const panel = el("div");
  const showPairing = reply => panel.replaceChildren(pairingPanel(reply, () => { panel.replaceChildren(); renderData(); }));
  const failed = e => panel.replaceChildren(el("p", { class: "result error" }, String(e.message || e)));
  const rows = state.phones.map(p => {
    const actions = admin ? el("span", { class: "actions" },
      el("button", { class: "link-btn", type: "button", onclick: async () => {
        const name = prompt("Rename this phone", p.name);
        if (name == null) return;
        try { await adminApi(`api/phones/${p.id}`, "PATCH", { name }); await loadPhones(); renderData(); } catch (e) { failed(e); }
      } }, "Rename"),
      el("button", { class: "link-btn", type: "button", onclick: async () => {
        if (!p.revoked_at && !confirm(`Pair ${p.name} again? Its current code stops working.`)) return;
        try { showPairing(await adminApi(`api/phones/${p.id}/pair`, "POST")); await loadPhones(); } catch (e) { failed(e); }
      } }, p.revoked_at ? "Pair again" : "New code"),
      p.revoked_at ? null : el("button", { class: "link-btn danger", type: "button", onclick: async () => {
        if (!confirm(`Remove ${p.name}? It can't send readings until it's paired again. Its readings stay.`)) return;
        try { await adminApi(`api/phones/${p.id}`, "DELETE"); await loadPhones(); renderData(); } catch (e) { failed(e); }
      } }, "Remove")) : null;
    return el("tr", {},
      el("td", {}, el("span", { class: "swatch", style: `display:inline-block;width:12px;height:5px;border-radius:2px;margin-right:8px;vertical-align:2px;background:${receiverColor(p.id)}` }), p.name),
      el("td", {}, p.revoked_at ? `Removed ${fmtDay.format(p.revoked_at)}` : fmtDay.format(p.paired_at)),
      el("td", {}, p.last_push ? ago(p.last_push) : "Never"),
      el("td", {}, p.readings.toLocaleString()),
      admin ? el("td", {}, actions) : null);
  });
  let form = null;
  if (admin) {
    const name = el("input", { type: "text", placeholder: "Phone name, e.g. Pixel 8", size: 24, maxlength: 40 });
    if (isAndroid) phoneModel().then(m => { if (!name.value) name.value = m; });
    const pairBtn = el("button", { class: "btn", type: "button" }, isAndroid ? "Pair this phone" : "Pair a phone");
    pairBtn.addEventListener("click", async () => {
      pairBtn.disabled = true;
      try { const reply = await adminApi("api/phones", "POST", { name: name.value }); await loadPhones(); showPairing(reply); }
      catch (e) { failed(e); }
      finally { pairBtn.disabled = false; }
    });
    form = el("div", { class: "form-row" }, name, pairBtn);
  }
  return el("div", { class: "card" },
    el("h2", {}, "Phones"),
    el("p", { class: "sub" }, isAndroid
      ? "Pair this phone and Go Live sends what it hears to this server over Tailscale, so readings from away from the desktop land here too."
      : "Paired phones send what Go Live hears to this server over Tailscale. Open this page on the phone to pair it there, or pair it here with a QR code."),
    state.phones.length ? el("div", { class: "table-wrap", style: "max-height:none" }, el("table", { class: "phones" },
      el("thead", {}, el("tr", {}, el("th", {}, "Phone"), el("th", {}, "Paired"), el("th", {}, "Last sync"), el("th", {}, "Readings"), admin ? el("th", {}, "") : null)),
      el("tbody", {}, rows))) : el("p", { class: "muted" }, "No phones paired yet."),
    form, panel);
}

async function renderData() {
  const root = document.getElementById("view-data");
  let status = null;
  try { status = await api("api/status"); } catch { /* shown below as missing */ }
  await Promise.all([loadMe(), loadPhones().catch(() => {})]);
  if (state.view !== "data") return;
  const admin = !!state.me?.admin;
  const today = isoDate(new Date());
  const from = el("input", { type: "date", value: status?.first ? isoDate(new Date(status.first)) : today });
  const to = el("input", { type: "date", value: today });
  const exportLink = el("a", { class: "btn", href: "#" }, "Download CSV");
  const updateLink = () => exportLink.href = `api/export.csv?${q({ from: from.value, to: to.value, device: state.device, receiver: receiverParam() })}`;
  from.addEventListener("change", updateLink); to.addEventListener("change", updateLink); updateLink();

  const file = el("input", { type: "file", accept: ".csv,text/csv" });
  const heardBy = el("select", {},
    el("option", { value: "" }, "Heard by…"),
    el("option", { value: "desktop" }, "This desktop"),
    state.phones.map(p => el("option", { value: String(p.id) }, p.name)));
  const result = el("div", { class: "result" });
  const button = el("button", { class: "btn", type: "button", disabled: !admin }, "Import");
  button.addEventListener("click", async () => {
    if (!file.files[0]) { result.className = "result error"; result.textContent = "Choose a CSV file first."; return; }
    if (!heardBy.value) { result.className = "result error"; result.textContent = "Say who heard these readings: this desktop or a paired phone."; return; }
    button.disabled = true; result.className = "result"; result.textContent = "Importing…";
    try {
      const body = await adminApi(`api/import?${q({ receiver: heardBy.value })}`, "POST", file.files[0]);
      result.textContent = `Added ${body.accepted.toLocaleString()} readings; ${body.duplicates.toLocaleString()} were already stored.` +
        (body.errors ? `\n${body.errors} lines skipped:\n${body.first_errors.join("\n")}` : "");
      await reloadDevice();
    } catch (e) {
      result.className = "result error"; result.textContent = String(e.message || e);
    } finally { button.disabled = false; }
  });

  const endpoints = [
    ["GET", "api/latest", "Latest reading of each Go"],
    ["GET", "api/readings?from=&to=", "Raw readings (default: the last hour)"],
    ["GET", "api/series?metric=co2&range=24h", "Average, min, max and readings per receiver for each bucket; ranges 1h 4h 24h 7d 30d 1y, or from/to"],
    ["GET", "api/daily?metric=pm25&from=&to=", "Per-day average, range, time in each band and per receiver"],
    ["GET", "api/export.csv?from=&to=", "CSV in Go Live's export format, plus a receiver column"],
    ["GET", "api/phones", "Paired phones, with last sync and readings"],
    ["GET", "api/me", "Whether this browser (or a token) is an admin or a phone"],
    ["GET", "api/live", "Server-Sent Events: reading, device, scanner, phone"],
    ["POST", "api/readings", "Readings from a paired phone (JSON array; its token)"],
    ["POST", "api/import?receiver=desktop", "A Go Live CSV export as the body, heard by desktop or a phone's id (admin)"],
    ["POST", "api/phones", "Pair a phone: {\"name\"} → its pairing link and QR code (admin)"],
  ];
  root.replaceChildren(...[
    el("div", { class: "card" },
      el("h2", {}, "Stored readings"),
      status ? el("p", { class: "sub" }, `${status.readings.toLocaleString()} readings${status.first ? ` since ${fmtDay.format(status.first)}` : ""}.`) : null),
    admin ? null : adminCard(),
    phonesCard(),
    el("div", { class: "card" },
      el("h2", {}, "Export"),
      el("p", { class: "sub" }, "Readings as CSV in Go Live's export format (°C, µg/m³), with who heard each one in a last column. The phone and this server can both import it. Heard by, above, narrows it."),
      el("div", { class: "form-row" }, el("label", {}, "From ", from), el("label", {}, "To ", to), exportLink)),
    el("div", { class: "card" },
      el("h2", {}, "Import"),
      el("p", { class: "sub" }, "A CSV exported from Go Live (Settings → Export) or from this server. Say who heard the readings, so they're told apart. Readings already stored are skipped, so importing twice is harmless."),
      el("div", { class: "form-row" }, file, heardBy, button), admin ? null : el("p", { class: "muted" }, "Needs admin."), result),
    el("div", { class: "card" },
      el("h2", {}, "API"),
      el("p", { class: "sub" }, "Times are epoch ms, YYYY-MM-DD (local) or RFC 3339. Add device= to pick a Go, and receiver= (all, desktop, phones or a phone's id) to pick who heard it. Values are in °C and µg/m³."),
      el("div", { class: "table-wrap", style: "max-height:none" }, el("table", { class: "api" },
        el("tbody", {}, endpoints.map(([m, path, what]) => el("tr", {}, el("td", {}, el("code", {}, m)), el("td", {}, el("a", { href: m === "GET" ? path : null }, el("code", {}, path))), el("td", {}, what)))))),
      el("p", { class: "sub", style: "margin-top:14px" }, "A paired phone pushes like this, with its own token, moving its cursor on any 2xx:"),
      el("pre", {}, `curl -X POST ${location.origin}/api/readings \\
  -H "Authorization: Bearer $PHONE_TOKEN" -H "Content-Type: application/json" \\
  -d '[{"time": ${Date.now()}, "device": "10:BD:A3:E5:10:1A", "packet_id": 7,
        "pm25": 4, "pm1": 2, "pm10": 6, "co2": 640, "temperature": 21.5,
        "humidity": 41, "battery": 80, "rssi": -60}]'
# → {"accepted":1,"duplicates":0,"rejected":[]}`)),
  ].filter(Boolean));
}

// ---- routing & data loading ---------------------------------------------

function renderFilters() {
  const f = document.getElementById("filters");
  const items = [];
  if (state.view === "trends") {
    items.push(metricSelect(state.trends.metric, m => { state.trends.metric = m; localStorage.setItem("trends.metric", m); renderFilters(); renderTrends(true); }));
    items.push(segmented(state.meta.ranges.map(r => [r.key, r.key]), state.trends.range, r => { state.trends.range = r; state.trends.back = 0; localStorage.setItem("trends.range", r); renderFilters(); renderTrends(true); }));
    items.push(receiverFilter(() => renderTrends(true)));
  } else if (state.view === "daily") {
    items.push(metricSelect(state.daily.metric, m => { state.daily.metric = m; localStorage.setItem("daily.metric", m); renderDaily(); }));
    items.push(receiverFilter(() => renderDaily()));
  } else if (state.view === "data") {
    items.push(receiverFilter(() => renderData()));
  }
  if (state.view !== "data") items.push(...commonFilters());
  else if (state.devices.length > 1) items.push(commonFilters()[0]);
  const shown = items.filter(Boolean);
  f.replaceChildren(...shown);
  f.hidden = shown.length === 0;
}

function render() {
  hideTip();
  for (const v of VIEWS) document.getElementById(`view-${v}`).hidden = v !== state.view;
  document.querySelectorAll("nav a").forEach(a => a.setAttribute("aria-current", a.getAttribute("href") === `#${state.view}` ? "page" : "false"));
  renderFilters();
  renderStatus();
  if (state.view !== "trends" && state.view !== "daily") destroyCharts();
  if (state.view === "live") renderLive();
  else if (state.view === "trends") renderTrends(false);
  else if (state.view === "daily") renderDaily();
  else renderData();
}

function route() {
  const v = location.hash.slice(1);
  state.view = VIEWS.includes(v) ? v : "live";
  render();
}

async function reloadDevice() {
  await loadPhones().catch(() => {});
  state.devices = await api("api/devices");
  if (!state.devices.some(d => d.address === state.device)) state.device = state.devices[0]?.address || "";
  const [latest, recent] = await Promise.all([
    api(`api/latest?${q({ device: state.device })}`),
    api(`api/readings?${q({ device: state.device, from: Date.now() - HOUR })}`),
  ]);
  state.latest = latest[0]?.reading || null;
  state.recent = recent;
  render();
}

function connectLive() {
  const es = new EventSource("api/live");
  es.addEventListener("scanner", e => { state.scanner = JSON.parse(e.data); renderStatus(); });
  es.addEventListener("device", e => {
    const d = JSON.parse(e.data);
    const i = state.devices.findIndex(x => x.address === d.address);
    if (i < 0) { reloadDevice(); return; }
    const cur = state.devices[i];
    for (const k of ["name", "fahrenheit", "pm_us_aqi", "last_heard", "last_rssi", "correction"]) if (d[k] != null) cur[k] = d[k];
    renderStatus();
  });
  es.addEventListener("reading", e => {
    const r = JSON.parse(e.data);
    if (!state.device) { reloadDevice(); return; }
    if (r.device !== state.device) return;
    if (!state.latest || r.time >= state.latest.time) state.latest = r;
    state.recent.push(r);
    state.recent.sort((a, b) => a.time - b.time);
    state.recent = state.recent.filter(x => x.time >= Date.now() - HOUR);
    renderStatus();
    if (state.view === "live") renderLive();
  });
  es.addEventListener("phone", e => {
    const p = JSON.parse(e.data);
    const i = state.phones.findIndex(x => x.id === p.id);
    if (i < 0) state.phones.push({ readings: 0, ...p });
    else state.phones[i] = { ...state.phones[i], ...p, readings: state.phones[i].readings };
    renderStatus();
    if (state.view === "live") renderLive();
  });
  // EventSource reconnects by itself; catch up on what was missed when it does.
  let opened = false;
  es.addEventListener("open", () => {
    if (opened) reloadDevice().catch(() => {});
    opened = true;
  });
}

async function main() {
  state.meta = await api("api/meta");
  for (const m of state.meta.metrics) state.metrics[m.key] = m;
  if (!state.metrics[state.trends.metric]) state.trends.metric = "pm25";
  if (!state.metrics[state.daily.metric]) state.daily.metric = "pm25";
  if (!state.meta.ranges.some(r => r.key === state.trends.range)) state.trends.range = "24h";
  window.addEventListener("hashchange", route);
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", render);
  setInterval(renderStatus, 5000);
  scheduleTrendsRefresh();
  state.view = VIEWS.includes(location.hash.slice(1)) ? location.hash.slice(1) : "live";
  await reloadDevice();
  connectLive();
}

main().catch(e => {
  document.querySelector("main").replaceChildren(el("div", { class: "card" }, el("h2", {}, "Couldn't load the dashboard"), el("p", { class: "result error" }, String(e))));
});
