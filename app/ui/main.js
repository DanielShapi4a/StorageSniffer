// The Storage screen. It asks the app for what to show; it can't change anything on a drive.
import { drawMap, hit } from "./map.js";

const call = window.__TAURI__.core.invoke;
const $ = (id) => document.getElementById(id);
const KINDS = ["Files and folders", "Windows and programs", "Recycle Bin"];
const NOTES = ["", "Protected", "Already deleted"];

let drives = [];
let drive = null; // the drive on screen or being scanned
let summary = null;
let view = "bars";
let place = 0; // the folder the map shows
let picked = null;
let blocks = [];

// Counted the way Windows does: 1 KB is 1,024 bytes.
export function amount(bytes) {
  const units = ["bytes", "KB", "MB", "GB", "TB"];
  let n = 0;
  while (bytes >= 1000 && n < 4) { bytes /= 1024; n++; }
  if (n === 0) return bytes === 1 ? "1 byte" : `${bytes} bytes`;
  return `${bytes.toLocaleString("en-US", { maximumFractionDigits: bytes < 10 ? 2 : bytes < 100 ? 1 : 0 })} ${units[n]}`;
}
const count = (n, one) => `${n.toLocaleString("en-US")} ${one}${n === 1 ? "" : "s"}`;

function el(tag, props = {}, ...kids) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) k in e ? (e[k] = v) : e.setAttribute(k, v);
  e.append(...kids);
  return e;
}

function show(which) {
  $("empty").hidden = which === "result";
  $("result").hidden = which !== "result";
  for (const id of ["ask", "busy", "failed"]) $(id).hidden = id !== which;
}

// ---- drives and scanning

function drawDrives(busy) {
  $("drives").replaceChildren(...(drive ? drives : []).map((d) => {
    const b = el("button", { type: "button", disabled: busy, onclick: () => scan(d) }, d.name);
    if (d.name === drive.name) b.setAttribute("aria-current", "true");
    return b;
  }));
  $("again").hidden = busy || !summary;
}

async function start() {
  drives = await call("drives");
  $("choices").replaceChildren(...drives.map((d) => el("button", { type: "button", onclick: () => scan(d) },
    el("b", {}, d.label ? `${d.name} ${d.label}` : d.name),
    el("span", {}, `${amount(d.free)} free of ${amount(d.total)}`))));
  if (!drives.length) $("choices").append("No drives were found.");
  drawDrives(false);
  show("ask");
}

async function scan(d) {
  drive = d;
  summary = null;
  $("when").textContent = "";
  drawDrives(true);
  $("busy-title").textContent = `Scanning ${d.name}`;
  $("busy-note").textContent = "";
  const meter = $("meter").parentElement;
  meter.classList.add("unknown");
  meter.removeAttribute("aria-valuenow");
  $("meter").style.width = "";
  $("stop").disabled = false;
  show("busy");
  const timer = setInterval(async () => {
    const p = await call("progress");
    if (!p) return;
    $("busy-note").textContent = count(p.items, "item");
    if (p.total) {
      const part = Math.min(100, (p.done / p.total) * 100);
      meter.classList.remove("unknown");
      meter.setAttribute("aria-valuenow", Math.round(part));
      $("meter").style.width = `${part}%`;
    }
  }, 150);
  try {
    summary = await call("scan", { drive: d.name });
  } catch (e) {
    clearInterval(timer);
    if (String(e) === "cancelled") { drive = null; return start(); }
    $("failed-why").textContent = `${d.name} couldn't be scanned: ${e}.`;
    drawDrives(false);
    return show("failed");
  }
  clearInterval(timer);
  // Free space moved while scanning, so ask again.
  drives = await call("drives");
  drive = drives.find((x) => x.name === d.name) ?? d;
  place = 0;
  picked = null;
  drawDrives(false);
  drawSummary();
  show("result");
  await Promise.all([drawBars(), pick(null)]);
  setView(view);
}

function drawSummary() {
  const s = summary;
  const d = drive;
  $("when").textContent = `Scanned at ${new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}`;
  $("headline").textContent = `${d.name} has ${amount(d.free)} free of ${amount(d.total)}`;
  const sub = $("subline");
  sub.replaceChildren(`${count(s.files, "file")} in ${count(s.folders, "folder")}, read in ${s.seconds < 10 ? s.seconds.toFixed(1) : Math.round(s.seconds)} seconds.`);
  if (s.fallback) sub.append(` This was the slower scan, because the fast one couldn't run: ${s.fallback}.`);
  if (s.unreadable_count) {
    sub.append(" ", el("button", { type: "button", className: "link", onclick: showUnread }, `${count(s.unreadable_count, "item")} couldn't be read`));
  }
  const used = d.total - d.free;
  // What the drive counts as used but no file explains, such as folders the scan couldn't open.
  const other = Math.max(0, s.disk - s.protected - s.bin);
  const unknown = Math.max(0, used - s.disk);
  const parts = [["k0", KINDS[0], other], ["k1", KINDS[1], s.protected], ["k2", KINDS[2], s.bin]];
  if (unknown > used * 0.005) parts.push(["unknown", "Not found by the scan", unknown]);
  parts.push(["free", "Free", d.free]);
  const seen = parts.filter((p) => p[2] > 0);
  $("usage").replaceChildren(...seen.map(([c, , v]) => { const e = el("div", { className: c }); e.style.flex = `${v} 1 0`; if (c === "unknown") e.style.background = "#7C4DB8"; return e; }));
  $("usage-key").replaceChildren(...seen.map(([c, t, v]) => { const i = el("i", { className: `swatch ${c}` }); if (c === "unknown") i.style.background = "#7C4DB8"; return el("span", {}, i, `${t}, ${amount(v)}`); }));
}

function showUnread() {
  const s = summary;
  $("unread-list").replaceChildren(...s.unreadable.map((u) => el("div", {}, u)));
  if (s.unreadable_count > s.unreadable.length) $("unread-list").append(el("div", {}, `And ${s.unreadable_count - s.unreadable.length} more`));
  $("unread").showModal();
}

// ---- bars

const CHEVRON = '<svg aria-hidden="true" viewBox="0 0 14 14"><path d="M5 2l5 5-5 5"/></svg>';

function note(r) {
  if (r.link) return "Link to another folder";
  if (r.kind && !r.above) return NOTES[r.kind];
  return r.dir ? count(r.files, "file") : "";
}

async function rowsOf(id, depth, largest) {
  const f = await call("folder", { id });
  largest ??= f.rows[0]?.disk || 1;
  const out = f.rows.map((r) => {
    const b = el("button", { type: "button", className: "row" });
    b.innerHTML = r.opens ? CHEVRON : "<span></span>";
    if (r.opens) b.setAttribute("aria-expanded", "false");
    const fill = el("span", { className: `fill k${r.kind}` });
    fill.style.width = `${(r.disk / largest) * 100}%`;
    b.append(el("span", { className: "name", title: r.name }, r.name), el("span", { className: "gb" }, amount(r.disk)), fill, el("span", { className: "note" }, note(r)));
    b.style.paddingLeft = `${18 + depth * 24}px`;
    b.dataset.id = r.id;
    b.onclick = () => { pick(r.id); if (r.opens) toggle(b, r.id, depth, largest); };
    return b;
  });
  if (f.more) out.push(el("div", { className: "rest" }, `And ${count(f.more, "smaller item")}, ${amount(f.more_disk)} together`));
  return out;
}

async function toggle(row, id, depth, largest) {
  if (row.getAttribute("aria-expanded") === "true") {
    row.setAttribute("aria-expanded", "false");
    row.nextElementSibling?.remove();
    return;
  }
  row.setAttribute("aria-expanded", "true");
  const box = el("div");
  row.after(box);
  box.replaceChildren(...(await rowsOf(id, depth + 1, largest)));
}

async function drawBars() {
  $("bars").replaceChildren(...(await rowsOf(0, 0)));
  $("bars").scrollTop = 0;
}

// ---- map

async function drawPlace() {
  const box = $("map").getBoundingClientRect();
  if (!box.width || !box.height) return;
  const at = place;
  const [got, d] = await Promise.all([
    call("map", { id: at, w: box.width, h: box.height }),
    call("details", { id: at }),
  ]);
  if (at !== place) return;
  blocks = got;
  paint();
  const crumbs = [...d.above, [d.id, d.name]];
  $("crumbs").replaceChildren(...(crumbs.length < 2 ? [] : crumbs).flatMap(([id, name], n) => {
    const last = n === crumbs.length - 1;
    return [
      ...(n ? [el("span", { ariaHidden: "true" }, "›")] : []),
      last ? el("span", {}, name) : el("button", { type: "button", onclick: () => go(id) }, name),
    ];
  }));
}
const paint = () => drawMap($("canvas"), blocks, picked, amount);

function go(id) {
  place = id;
  $("tip").hidden = true;
  drawPlace();
}

async function up() {
  if (!place) return;
  const d = await call("details", { id: place });
  go(d.above.at(-1)[0]);
}

function setView(v) {
  view = v;
  $("as-bars").setAttribute("aria-pressed", v === "bars");
  $("as-map").setAttribute("aria-pressed", v === "map");
  $("bars").hidden = v !== "bars";
  $("map").hidden = v !== "map";
  $("crumbs").replaceChildren();
  if (v === "map") drawPlace();
}

const under = (e) => hit(blocks, e.offsetX, e.offsetY);
let pointed = null;
$("canvas").onclick = (e) => { const b = under(e); if (b) pick(b.id); };
$("canvas").ondblclick = async (e) => {
  const b = under(e);
  if (!b) return;
  if (b.dir) return go(b.id);
  const d = await call("details", { id: b.id });
  const parent = d.above.at(-1)[0];
  if (parent !== place) go(parent);
};
$("canvas").onmousemove = async (e) => {
  const b = under(e);
  const tip = $("tip");
  if (!b) { pointed = null; tip.hidden = true; return; }
  if (pointed !== b.id) {
    pointed = b.id;
    const name = b.name || (await call("details", { id: b.id })).name;
    if (pointed !== b.id) return;
    tip.textContent = `${name}, ${amount(b.disk)}`;
  }
  tip.hidden = false;
  const box = $("map").getBoundingClientRect();
  tip.style.left = `${Math.min(e.offsetX + 14, box.width - tip.offsetWidth - 8)}px`;
  tip.style.top = `${e.offsetY + 18 + tip.offsetHeight > box.height ? e.offsetY - tip.offsetHeight - 10 : e.offsetY + 18}px`;
};
$("canvas").onmouseleave = () => { pointed = null; $("tip").hidden = true; };
$("canvas").onkeydown = (e) => { if (e.key === "Backspace" || e.key === "Escape") up(); };

let resizing;
new ResizeObserver(() => {
  clearTimeout(resizing);
  resizing = setTimeout(() => { if (view === "map" && summary) drawPlace(); }, 60);
}).observe($("map"));

// ---- the selected item

async function pick(id) {
  picked = id;
  for (const r of $("bars").querySelectorAll("[aria-current]")) r.removeAttribute("aria-current");
  if (id === null) {
    $("about").replaceChildren(el("span", { className: "quiet" }, "Select a file or folder to see more about it."));
    return;
  }
  $("bars").querySelector(`[data-id="${id}"]`)?.setAttribute("aria-current", "true");
  if (view === "map") paint();
  const d = await call("details", { id });
  if (picked !== id) return;
  const facts = [];
  if (d.size !== d.disk) facts.push(`${amount(d.size)} of data`);
  if (d.dir && !d.link) facts.push(count(d.files, "file"));
  if (d.modified) facts.push(`changed ${new Date(d.modified * 1000).toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" })}`);
  if (d.many_names) facts.push("has several names, counted once");
  if (d.kind) facts.push(d.kind === 1 ? "protected, leave it alone" : "already deleted, still takes space");
  const text = facts.join(", ");
  const kids = [
    el("i", { className: `swatch k${d.kind}` }),
    el("div", { className: "what" },
      el("div", { className: "title" }, `${d.name}, ${amount(d.disk)}`),
      el("div", { className: "quiet path", title: d.path ?? "" }, [d.path, text].filter(Boolean).join("  ·  "))),
  ];
  if (d.opens && view === "map" && id !== place) kids.push(el("button", { type: "button", className: "button", onclick: () => go(id) }, "Look inside"));
  if (d.path && !d.made_up) {
    kids.push(el("button", { type: "button", className: "button", onclick: async (e) => {
      const b = e.currentTarget;
      try { await call("reveal", { id }); } catch (why) { b.replaceWith(el("span", {}, String(why))); }
    } }, "Show in File Explorer"));
  }
  $("about").replaceChildren(...kids);
}

$("as-bars").onclick = () => { setView("bars"); if (picked !== null) pick(picked); };
$("as-map").onclick = () => { setView("map"); if (picked !== null) pick(picked); };
$("again").onclick = () => scan(drive);
$("retry").onclick = () => scan(drive);
$("stop").onclick = () => { $("stop").disabled = true; call("cancel"); };

start();
