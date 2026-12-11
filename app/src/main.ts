import { invoke } from "@tauri-apps/api/core";
import { getLang, setLang, t, type Key, type Lang } from "./i18n";

// ---- Types mirroring the Rust side (serde) --------------------------------

type Rgb = { r: number; g: number; b: number };
type Side = "left" | "top" | "right" | "bottom";
type Mode = "screen" | "static" | "off";
interface Edge { side: Side; count: number }
interface Layout { edges: Edge[]; clockwise: boolean; depth: number }
interface Rect { x0: number; y0: number; x1: number; y1: number }
interface Monitor { name: string; width: number; height: number; primary: boolean }
interface DeviceInfo { device_id: string; display_size: number; led_count: number; uuid: string; firmware: string }
interface Settings {
  mode: Mode;
  static_color: Rgb;
  monitor: string | null;
  fps: number;
  brightness: number;
  smoothing_ms: number;
  saturation: number;
  gamma: number;
  black_level: number;
  power_limit: number;
  white_balance: [number, number, number];
  color_order: string;
  letterbox: boolean;
  ambience: number;
  layout: Layout;
}
interface Crop { top: number; bottom: number; left: number; right: number }
interface Status {
  connected: boolean;
  crop: Crop;
  blackout: string[];
  device: DeviceInfo | null;
  capturing: boolean;
  fps: number;
  frame_ms: number;
  capture_fps: number;
  error: string | null;
  colors: Rgb[];
}

// ---- State -----------------------------------------------------------------

let settings: Settings;
let status: Status | null = null;
let regions: Rect[] = [];
let monitors: Monitor[] = [];
let activeTab = localStorage.getItem("tab") ?? "picture";

const $ = <T extends HTMLElement = HTMLElement>(sel: string) => document.querySelector(sel) as T;
const $$ = <T extends HTMLElement = HTMLElement>(sel: string) => Array.from(document.querySelectorAll(sel)) as T[];

// ---- Persisting ------------------------------------------------------------

let saveTimer: number | undefined;
function save(): void {
  redraw(); // e.g. a different monitor changes the preview's aspect ratio
  window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(async () => {
    try {
      settings = await invoke<Settings>("set_settings", { settings });
    } catch (e) {
      console.error("saving settings failed", e);
    }
  }, 120);
}

async function refreshRegions(): Promise<void> {
  regions = await invoke<Rect[]>("get_regions", { layout: settings.layout });
  redraw();
}

// ---- Sliders -----------------------------------------------------------------

type FieldKey = keyof Settings | "wb_r" | "wb_g" | "wb_b" | "depth";

function getField(key: FieldKey): number {
  switch (key) {
    case "wb_r": return settings.white_balance[0];
    case "wb_g": return settings.white_balance[1];
    case "wb_b": return settings.white_balance[2];
    case "depth": return settings.layout.depth;
    default: return settings[key] as number;
  }
}

function setField(key: FieldKey, v: number): void {
  switch (key) {
    case "wb_r": settings.white_balance[0] = v; break;
    case "wb_g": settings.white_balance[1] = v; break;
    case "wb_b": settings.white_balance[2] = v; break;
    case "depth": settings.layout.depth = v; void refreshRegions(); break;
    default: (settings as unknown as Record<string, number>)[key] = v;
  }
}

function format(v: number, f: string): string {
  switch (f) {
    case "pct": return `${Math.round(v * 100)} %`;
    case "ms": return v === 0 ? "0 ms" : `${Math.round(v)} ms`;
    case "x": return v.toFixed(2);
    case "fps": return `${Math.round(v)}`;
    default: return String(v);
  }
}

function buildFields(): void {
  for (const el of $$(".field")) {
    const key = el.dataset.key as FieldKey;
    el.innerHTML = `
      <div class="field-head"><span class="field-label"></span><span class="field-value"></span></div>
      <input type="range" min="${el.dataset.min}" max="${el.dataset.max}" step="${el.dataset.step}" />`;
    const input = el.querySelector("input")!;
    input.addEventListener("input", () => {
      setField(key, Number(input.value));
      el.querySelector(".field-value")!.textContent = format(Number(input.value), el.dataset.fmt!);
      renderPresets();
      save();
    });
  }
}

function renderFields(): void {
  for (const el of $$(".field")) {
    const key = el.dataset.key as FieldKey;
    const v = getField(key);
    el.querySelector(".field-label")!.textContent = t(key as Key);
    el.querySelector(".field-value")!.textContent = format(v, el.dataset.fmt!);
    const input = el.querySelector("input")!;
    if (document.activeElement !== input) input.value = String(v);
  }
}

// ---- Rendering ---------------------------------------------------------------

function renderTexts(): void {
  for (const el of $$("[data-i18n]")) el.textContent = t(el.dataset.i18n as Key);
  for (const b of $$("[data-lang]")) b.classList.toggle("active", b.dataset.lang === getLang());
}

function renderPresets(): void {
  const game = settings.smoothing_ms <= 80;
  const movie = settings.smoothing_ms >= 200;
  $('[data-preset="game"]').classList.toggle("active", game);
  $('[data-preset="movie"]').classList.toggle("active", movie);
}

function renderMode(): void {
  for (const b of $$("[data-mode]")) b.classList.toggle("active", b.dataset.mode === settings.mode);
  $("#panel-screen").hidden = settings.mode !== "screen";
  $("#panel-static").hidden = settings.mode !== "static";
  renderPresets();
}

function renderTabs(): void {
  for (const b of $$("[data-tab]")) b.classList.toggle("active", b.dataset.tab === activeTab);
  for (const tab of $$(".tab")) tab.hidden = tab.id !== `tab-${activeTab}`;
}

const toHex = (c: Rgb) => "#" + [c.r, c.g, c.b].map((v) => v.toString(16).padStart(2, "0")).join("");
const fromHex = (h: string): Rgb => ({
  r: parseInt(h.slice(1, 3), 16),
  g: parseInt(h.slice(3, 5), 16),
  b: parseInt(h.slice(5, 7), 16),
});

function renderMonitors(): void {
  const sel = $<HTMLSelectElement>("#monitor");
  sel.innerHTML = "";
  const auto = document.createElement("option");
  auto.value = "";
  auto.textContent = `${t("monitor_primary")}`;
  sel.append(auto);
  for (const m of monitors) {
    const o = document.createElement("option");
    o.value = m.name;
    o.textContent = `${m.name.replace("\\\\.\\", "")} – ${m.width}×${m.height}${m.primary ? ` (${t("monitor_primary")})` : ""}`;
    sel.append(o);
  }
  sel.value = settings.monitor ?? "";
}

function renderEdges(): void {
  const box = $("#edges");
  box.innerHTML = "";
  let start = 1;
  settings.layout.edges.forEach((edge, i) => {
    const row = document.createElement("div");
    row.className = "edge-row";
    const end = start + edge.count - 1;
    row.innerHTML = `
      <span class="edge-range">${start}–${end}</span>
      <select>${(["left", "top", "right", "bottom"] as Side[])
        .map((s) => `<option value="${s}" ${s === edge.side ? "selected" : ""}>${t(`side_${s}` as Key)}</option>`)
        .join("")}</select>
      <input type="number" min="1" max="200" value="${edge.count}" />
      <button class="icon" title="↑">↑</button>
      <button class="icon" title="✕">✕</button>`;
    start = end + 1;
    const [side, count] = [row.querySelector("select")!, row.querySelector("input")!];
    const [up, del] = Array.from(row.querySelectorAll("button"));
    side.addEventListener("change", () => { edge.side = side.value as Side; layoutChanged(); });
    count.addEventListener("change", () => { edge.count = Math.max(1, Math.min(200, Number(count.value) || 1)); layoutChanged(); });
    up.disabled = i === 0;
    up.addEventListener("click", () => {
      const e = settings.layout.edges;
      [e[i - 1], e[i]] = [e[i], e[i - 1]];
      layoutChanged();
    });
    del.addEventListener("click", () => { settings.layout.edges.splice(i, 1); layoutChanged(); });
    box.append(row);
  });
  $<HTMLInputElement>("#clockwise").checked = settings.layout.clockwise;
  renderLedTotal();
}

function renderLedTotal(): void {
  const n = settings.layout.edges.reduce((a, e) => a + e.count, 0);
  const m = status?.device?.led_count;
  const el = $("#led-total");
  el.textContent = m && m !== n ? t("led_mismatch", { n, m }) : t("led_total", { n });
  el.classList.toggle("warn", !!m && m !== n);
}

function layoutChanged(): void {
  renderEdges();
  void refreshRegions();
  save();
}

function renderAll(): void {
  renderTexts();
  renderFields();
  renderMode();
  renderTabs();
  renderMonitors();
  renderEdges();
  $<HTMLInputElement>("#static-color").value = toHex(settings.static_color);
  $<HTMLInputElement>("#letterbox").checked = settings.letterbox;
  $<HTMLSelectElement>("#color-order").value = settings.color_order;
}

function renderStatus(): void {
  if (!status) return;
  const pill = $("#status");
  pill.classList.toggle("ok", status.connected);
  const d = status.device;
  $("#status-text").textContent = status.connected
    ? `${t("connected")}${d ? ` · ${d.led_count} ${t("leds")} · ${t("firmware")} ${d.firmware}` : ""}`
    : t("not_connected");
  const parts = [t("stats", {
    sent: Math.round(status.fps),
    cap: Math.round(status.capture_fps),
    ms: status.frame_ms.toFixed(1),
  })];
  const c0 = status.crop;
  if (settings.mode === "screen" && settings.letterbox) {
    if (c0.top > 0) parts.push(t("bars_tb", { v: Math.round(c0.top * 100) }));
    if (c0.left > 0) parts.push(t("bars_lr", { v: Math.round(c0.left * 100) }));
  }
  if (status.blackout.length) {
    parts.unshift(t("paused", { why: status.blackout.map((b) => t(`why_${b}` as Key)).join(", ") }));
  }
  $("#stats").textContent = parts.join(" · ");
  const err = $("#error");
  err.hidden = !status.error;
  err.textContent = status.error ?? "";

  // Soft ambient glow behind the window, from the average LED colour. The glow
  // is a large blurred layer, so repainting it is expensive: only do so a few
  // times per second, and only when the colour visibly changed.
  const c = status.colors;
  const now = performance.now();
  if (c.length && now - glowAt > 250) {
    const avg = c.reduce((a, x) => ({ r: a.r + x.r, g: a.g + x.g, b: a.b + x.b }), { r: 0, g: 0, b: 0 });
    const k = 1 / c.length;
    const g: Rgb = { r: avg.r * k | 0, g: avg.g * k | 0, b: avg.b * k | 0 };
    if (Math.abs(g.r - glow.r) + Math.abs(g.g - glow.g) + Math.abs(g.b - glow.b) > 12) {
      glow = g;
      glowAt = now;
      $("#ambient").style.setProperty("--glow", `rgb(${g.r}, ${g.g}, ${g.b})`);
    }
  }
}

let glow: Rgb = { r: -100, g: -100, b: -100 };
let glowAt = 0;

// ---- Preview canvas ------------------------------------------------------------

const canvas = $<HTMLCanvasElement>("#preview");
const ctx = canvas.getContext("2d")!;

function ledSides(): Side[] {
  return settings.layout.edges.flatMap((e) => Array<Side>(e.count).fill(e.side));
}

// The preview is only redrawn when something changed (colours, layout, size).
let drawQueued = false;
function redraw(): void {
  if (drawQueued) return;
  drawQueued = true;
  requestAnimationFrame(() => {
    drawQueued = false;
    draw();
  });
}
new ResizeObserver(redraw).observe(canvas);

function draw(): void {
  if (!settings) return;
  const dpr = window.devicePixelRatio || 1;
  const { width: cw, height: ch } = canvas.getBoundingClientRect();
  if (canvas.width !== Math.round(cw * dpr) || canvas.height !== Math.round(ch * dpr)) {
    canvas.width = Math.round(cw * dpr);
    canvas.height = Math.round(ch * dpr);
  }
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, cw, ch);

  const mon = monitors.find((m) => m.name === settings.monitor) ?? monitors.find((m) => m.primary);
  const aspect = mon ? mon.width / mon.height : 16 / 9;
  const pad = 42;
  let sw = cw - pad * 2;
  let sh = sw / aspect;
  if (sh > ch - pad * 2) { sh = ch - pad * 2; sw = sh * aspect; }
  const sx = (cw - sw) / 2;
  const sy = (ch - sh) / 2;

  const colors = status?.colors ?? [];
  const sides = ledSides();
  const gap = 16;

  // LEDs (glow first, then the dot)
  ctx.globalCompositeOperation = "lighter";
  regions.forEach((r, i) => {
    const c = colors[i] ?? { r: 0, g: 0, b: 0 };
    const cx = (r.x0 + r.x1) / 2, cy = (r.y0 + r.y1) / 2;
    let x = sx + cx * sw, y = sy + cy * sh;
    switch (sides[i]) {
      case "left": x = sx - gap; break;
      case "right": x = sx + sw + gap; break;
      case "top": y = sy - gap; break;
      case "bottom": y = sy + sh + gap; break;
    }
    const lum = (c.r + c.g + c.b) / 765;
    if (lum > 0.01) {
      const g = ctx.createRadialGradient(x, y, 0, x, y, 34);
      g.addColorStop(0, `rgba(${c.r},${c.g},${c.b},${0.55 * Math.min(1, lum * 2.2)})`);
      g.addColorStop(1, `rgba(${c.r},${c.g},${c.b},0)`);
      ctx.fillStyle = g;
      ctx.fillRect(x - 34, y - 34, 68, 68);
    }
  });
  ctx.globalCompositeOperation = "source-over";
  regions.forEach((_, i) => {
    const r = regions[i];
    const c = colors[i] ?? { r: 0, g: 0, b: 0 };
    const cx = (r.x0 + r.x1) / 2, cy = (r.y0 + r.y1) / 2;
    let x = sx + cx * sw, y = sy + cy * sh;
    switch (sides[i]) {
      case "left": x = sx - gap; break;
      case "right": x = sx + sw + gap; break;
      case "top": y = sy - gap; break;
      case "bottom": y = sy + sh + gap; break;
    }
    ctx.beginPath();
    ctx.arc(x, y, 3.2, 0, Math.PI * 2);
    ctx.fillStyle = c.r + c.g + c.b > 6 ? `rgb(${c.r},${c.g},${c.b})` : "rgba(255,255,255,0.12)";
    ctx.fill();
  });

  // The screen
  ctx.fillStyle = "#0b0d12";
  ctx.strokeStyle = "rgba(255,255,255,0.10)";
  ctx.lineWidth = 1;
  ctx.beginPath();
  ctx.roundRect(sx, sy, sw, sh, 10);
  ctx.fill();
  ctx.stroke();
  ctx.fillStyle = "rgba(255,255,255,0.35)";
  ctx.font = "500 13px Inter, Segoe UI, sans-serif";
  ctx.textAlign = "center";
  const label = mon ? `${mon.name.replace("\\\\.\\", "")} · ${mon.width}×${mon.height}` : "";
  ctx.fillText(label, sx + sw / 2, sy + sh / 2 + 4);
}

// ---- Wiring --------------------------------------------------------------------

function wire(): void {
  for (const b of $$("[data-mode]")) {
    b.addEventListener("click", () => { settings.mode = b.dataset.mode as Mode; renderMode(); save(); });
  }
  for (const b of $$("[data-preset]")) {
    b.addEventListener("click", () => {
      if (b.dataset.preset === "game") settings.smoothing_ms = 40;
      else { settings.smoothing_ms = 280; settings.letterbox = true; }
      renderAll();
      save();
    });
  }
  for (const b of $$("[data-tab]")) {
    b.addEventListener("click", () => {
      activeTab = b.dataset.tab!;
      localStorage.setItem("tab", activeTab);
      renderTabs();
    });
  }
  for (const b of $$("[data-lang]")) {
    b.addEventListener("click", () => { setLang(b.dataset.lang as Lang); renderAll(); });
  }
  $<HTMLInputElement>("#static-color").addEventListener("input", (e) => {
    settings.static_color = fromHex((e.target as HTMLInputElement).value);
    save();
  });
  $<HTMLInputElement>("#letterbox").addEventListener("change", (e) => {
    settings.letterbox = (e.target as HTMLInputElement).checked;
    save();
  });
  $<HTMLInputElement>("#clockwise").addEventListener("change", (e) => {
    settings.layout.clockwise = (e.target as HTMLInputElement).checked;
    layoutChanged();
  });
  const autostart = $<HTMLInputElement>("#autostart");
  autostart.addEventListener("change", async () => {
    try {
      autostart.checked = await invoke<boolean>("set_autostart", { enabled: autostart.checked });
    } catch (e) {
      console.error("autostart", e);
      autostart.checked = !autostart.checked;
    }
  });
  $<HTMLSelectElement>("#monitor").addEventListener("change", (e) => {
    settings.monitor = (e.target as HTMLSelectElement).value || null;
    save();
  });
  $<HTMLSelectElement>("#color-order").addEventListener("change", (e) => {
    settings.color_order = (e.target as HTMLSelectElement).value;
    save();
  });
  $("#add-edge").addEventListener("click", () => {
    settings.layout.edges.push({ side: "bottom", count: 10 });
    layoutChanged();
  });
  $("#test-pattern").addEventListener("click", () => void invoke("test_pattern", { seconds: 5 }));
  $("#reselect-screen").addEventListener("click", () => void invoke("reselect_screen"));
  $("#reset").addEventListener("click", async () => {
    if (!confirm(t("reset_confirm"))) return;
    settings = await invoke<Settings>("reset_settings");
    await refreshRegions();
    renderAll();
  });
}

// 30 updates per second is plenty for a preview. While the window is minimised
// or covered (document.hidden) nothing is polled or drawn at all.
const POLL_MS = 33;
let pollTimer: number | undefined;
let lastColors = "";

async function poll(): Promise<void> {
  pollTimer = undefined;
  if (document.hidden) return;
  try {
    status = await invoke<Status>("get_status");
    renderStatus();
    const key = status.colors.map((c) => (c.r << 16) | (c.g << 8) | c.b).join(",");
    if (key !== lastColors) {
      lastColors = key;
      redraw();
    }
  } catch (e) {
    console.error(e);
  }
  if (!document.hidden) pollTimer = window.setTimeout(poll, POLL_MS);
}

document.addEventListener("visibilitychange", () => {
  if (!document.hidden && pollTimer === undefined) void poll();
});

window.addEventListener("DOMContentLoaded", async () => {
  setLang(getLang());
  if ((await invoke<string>("get_platform")) !== "windows") {
    // "Start with Windows" → "Start automatically at login"; explain the portal's screen picker.
    $("#autostart-label").dataset.i18n = "autostart_login";
    $("#monitor-hint-linux").hidden = false;
    $("#reselect-screen").hidden = false;
  }
  settings = await invoke<Settings>("get_settings");
  monitors = await invoke<Monitor[]>("list_monitors");
  $<HTMLInputElement>("#autostart").checked = await invoke<boolean>("get_autostart");
  await refreshRegions();
  buildFields();
  wire();
  renderAll();
  void poll();
  redraw();
  window.setInterval(renderLedTotal, 2000);
});
