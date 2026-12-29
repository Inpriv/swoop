// Swoop's marks, with the same shapes as crates/app/src/pointer.rs.

const layer = document.getElementById('marks'), svg = layer.firstElementChild;
const all = new Set();
const NS = 'http://www.w3.org/2000/svg', TAU = Math.PI * 2, ROUND = 2.5, REACH = 62;

function rounded(r, rad) {
  rad = Math.min(rad, r.w / 2, r.h / 2);
  const { x, y, w, h } = r;
  return `M${x + rad} ${y}H${x + w - rad}a${rad} ${rad} 0 0 1 ${rad} ${rad}V${y + h - rad}a${rad} ${rad} 0 0 1 ${-rad} ${rad}H${x + rad}a${rad} ${rad} 0 0 1 ${-rad} ${-rad}V${y + rad}a${rad} ${rad} 0 0 1 ${rad} ${-rad}z`;
}
const grow = (r, by) => ({ x: r.x - by, y: r.y - by, w: r.w + by * 2, h: r.h + by * 2 });

function oval(w, h) {
  const a = w + Math.min(.32 * w + 4, 1.8 * h + 6);
  return [a, (h + 5) / (1 - ((w + 2) / a) ** ROUND) ** (1 / ROUND)];
}

// The pen line, and for arrows the head as a second line.
function outline(shape, r) {
  const cx = r.x + r.w / 2, cy = r.y + r.h / 2, pad = Math.min(12, Math.max(6, r.h * .35));
  if (shape === 'circle') {
    const q = r.w / r.h;
    let a, b, bend = v => Math.sign(v) * Math.abs(v) ** (2 / ROUND);
    if (q > .7 && q < 1.45) { a = b = Math.hypot(r.w / 2, r.h / 2) + 4; bend = v => v; }
    else if (q >= 1) [a, b] = oval(r.w / 2, r.h / 2);
    else [b, a] = oval(r.h / 2, r.w / 2);
    let d = '';
    for (let i = 0; i <= 99; i++) {
      const t = (-.36 + i / 96) * TAU;
      d += `${i ? 'L' : 'M'}${(cx + a * bend(Math.cos(t))).toFixed(1)} ${(cy + b * bend(Math.sin(t))).toFixed(1)}`;
    }
    return { d };
  }
  if (shape === 'underline') {
    const y = r.y + r.h + 4;
    return { d: `M${r.x - 2} ${y}H${r.x + r.w + 2}` };
  }
  if (shape === 'arrow') {
    const side = r.x + r.w + REACH + 60 < layer.clientWidth ? 1 : -1;
    const tx = cx + side * (r.w / 2 + 7), sx = tx + side * REACH, sy = cy + REACH * .42;
    return {
      d: `M${sx} ${sy}Q${tx + side * REACH * .62} ${cy} ${tx} ${cy}`,
      head: `M${tx + side * 12} ${cy - 9}L${tx} ${cy}L${tx + side * 13} ${cy + 8}`,
    };
  }
  let box = grow(r, pad);
  if (shape === 'square' && r.w < r.h * 3 && r.h < r.w * 3) {
    const s = Math.max(r.w, r.h) + pad * 2;
    box = { x: cx - s / 2, y: cy - s / 2, w: s, h: s };
  }
  return { d: rounded(box, 7) };
}

function place(m) {
  m.g?.remove();
  const b = m.el.getBoundingClientRect();
  if (!b.width) return;
  const o = outline(m.shape, { x: b.x + scrollX, y: b.y + scrollY, w: b.width, h: b.height });
  m.g = document.createElementNS(NS, 'g');
  const line = c => [o.d, o.head].filter(Boolean).map(d => `<path class="${c}" pathLength="1" d="${d}"/>`).join('');
  m.g.innerHTML = `<g>${line('under')}</g>${line('over')}`;
  if (m.drawn) m.g.querySelectorAll('path').forEach(p => p.style.animation = 'none');
  m.drawn = true;
  svg.append(m.g);
}

export function mark(el, shape) {
  const m = { el, shape };
  all.add(m); place(m);
  return () => { m.g?.remove(); all.delete(m); };
}
export const redraw = () => all.forEach(place);
