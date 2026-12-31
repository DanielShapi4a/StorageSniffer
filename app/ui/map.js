// Draws the blocks. The app decides where they go; see crates/scan/src/layout.rs.

const HEAD = 20;
const FONT = 'Archivo, "Segoe UI", sans-serif';
let hatch;

function hatched(ctx) {
  if (hatch) return hatch;
  const c = document.createElement("canvas");
  c.width = c.height = 10;
  const p = c.getContext("2d");
  p.fillStyle = "#DCE2E4";
  p.fillRect(0, 0, 10, 10);
  p.strokeStyle = "#C3CDD1";
  p.lineWidth = 2;
  p.beginPath();
  for (const o of [-10, 0, 10]) { p.moveTo(o - 1, 11); p.lineTo(o + 11, -1); }
  p.stroke();
  return (hatch = ctx.createPattern(c, "repeat"));
}

// Shortens a text to fit, or returns nothing when not even a few letters fit.
function fit(ctx, text, width) {
  if (ctx.measureText(text).width <= width) return text;
  let lo = 0;
  let hi = text.length;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (ctx.measureText(`${text.slice(0, mid)}…`).width <= width) lo = mid; else hi = mid - 1;
  }
  return lo > 2 ? `${text.slice(0, lo)}…` : "";
}

export function drawMap(canvas, blocks, picked, amount) {
  const scale = window.devicePixelRatio || 1;
  const { width, height } = canvas.getBoundingClientRect();
  canvas.width = Math.round(width * scale);
  canvas.height = Math.round(height * scale);
  const ctx = canvas.getContext("2d");
  ctx.scale(scale, scale);
  ctx.textBaseline = "middle";
  for (const b of blocks) {
    const w = b.w - 1;
    const h = b.h - 1;
    if (b.open) {
      ctx.fillStyle = b.depth === 0 ? "#10181C" : b.kind === 2 ? "#4B5B64" : b.depth % 2 ? "#C6D0D4" : "#8FA0A8";
      ctx.fillRect(b.x, b.y, w, h);
      if (b.w > 34) {
        ctx.fillStyle = b.depth === 0 || b.kind === 2 ? "#fff" : "#10181C";
        ctx.font = `600 13px ${FONT}`;
        const size = b.w > 150 ? amount(b.disk) : "";
        const right = size ? ctx.measureText(size).width + 10 : 0;
        ctx.fillText(fit(ctx, b.name, w - 14 - right), b.x + 7, b.y + HEAD / 2);
        if (size) ctx.fillText(size, b.x + w - right + 3, b.y + HEAD / 2);
      }
      continue;
    }
    ctx.fillStyle = b.kind === 1 ? hatched(ctx) : b.kind === 2 ? "#36454D" : b.dir ? "#A9B6BC" : "#B7C2C7";
    ctx.fillRect(b.x, b.y, w, h);
    if (b.w > 44 && b.h > 22) {
      ctx.fillStyle = b.kind === 2 ? "#fff" : "#10181C";
      ctx.font = `600 13px ${FONT}`;
      ctx.fillText(fit(ctx, b.name, w - 12), b.x + 6, b.y + 12);
      if (b.h > 40) {
        ctx.font = `400 12px ${FONT}`;
        ctx.fillText(fit(ctx, amount(b.disk), w - 12), b.x + 6, b.y + 28);
      }
    }
  }
  const p = blocks.find((b) => b.id === picked);
  if (p) {
    ctx.strokeStyle = "#10181C";
    ctx.lineWidth = 3;
    ctx.strokeRect(p.x + 1.5, p.y + 1.5, Math.max(1, p.w - 4), Math.max(1, p.h - 4));
    ctx.strokeStyle = "#fff";
    ctx.lineWidth = 2;
    ctx.strokeRect(p.x + 4, p.y + 4, Math.max(1, p.w - 9), Math.max(1, p.h - 9));
  }
}

// The innermost block under a point. Contents come after their folder.
export function hit(blocks, x, y) {
  for (let i = blocks.length - 1; i >= 0; i--) {
    const b = blocks[i];
    if (x >= b.x && y >= b.y && x < b.x + b.w && y < b.y + b.h) return b;
  }
  return null;
}
