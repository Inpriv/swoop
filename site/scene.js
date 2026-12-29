// The hills. The same picture as wallpapers/draw.py, drawn for whatever shape of
// screen it lands on: wider screens see more of the ridge instead of a stretch.

export const THEMES = {
  swoop:      { name: 'Swoop',      ui: ['#36434f', '#212a33', '#f1f4f6', '#aebac5', '#ffc629', '#1d252d', '#edf1f4'] },
  catppuccin: { name: 'Catppuccin', ui: ['#313244', '#181825', '#cdd6f4', '#a6adc8', '#f9e2af', '#11111b', '#cdd6f4'], ramp: ['#1d1d2e', '#46486f', '#b496d2', '#ead2b7'] },
  gruvbox:    { name: 'Gruvbox',    ui: ['#3c3836', '#1d2021', '#ebdbb2', '#bdae93', '#fe8019', '#1d2021', '#ebdbb2'], ramp: ['#282929', '#514945', '#987846', '#e6c786'] },
  nord:       { name: 'Nord',       ui: ['#3b4252', '#242933', '#eceff4', '#b6c1d2', '#88c0d0', '#242933', '#eceff4'], ramp: ['#2b3443', '#435771', '#81a1c1', '#cddce9'] },
  'rose-pine':{ name: 'Rosé Pine',  ui: ['#403053', '#191724', '#f4ede8', '#b9afd0', '#eb6f92', '#191724', '#f4ede8'], ramp: ['#271d34', '#573c65', '#d68296', '#f6c4ba'] },
};

const rgb = c => [1, 3, 5].map(i => parseInt(c.slice(i, i + 2), 16));
const SKY = [[0, '#18253a'], [.35, '#3e5e7a'], [.6, '#96aab4'], [.78, '#e8cdaa'], [1, '#f4be8c']].map(([p, c]) => [p, rgb(c)]);
const STOPS = [30, 90, 166, 220];
const RIDGES = [
  [1330, 90, '#8696a0', [.8074, 3.1355, 3.7774, .1802, .929, 5.8292, .4422]],
  [1480, 150, '#627888', [.815, 5.9555, 3.9054, 2.3173, 3.2115, 4.1627, 1.7289]],
  [1660, 170, '#42586a', [.8664, 4.9489, 4.2099, 3.2178, 5.1291, 3.4482, 6.1601]],
  [1850, 150, '#2a3a4a', [1.2843, 3.4774, 3.0372, 2.2186, 3.7152, 1.4777, 5.0378]],
  [2010, 90, '#1b2632', [5.4469, .8086, 2.9332, 1.7405, .522, 5.6265, 2.7001]],
];
const SUN = .755;

function along(stops, v, out) {
  let i = 1;
  while (i < stops.length - 1 && v > stops[i][0]) i++;
  const [p, a] = stops[i - 1], [q, b] = stops[i], t = Math.min(1, Math.max(0, (v - p) / (q - p)));
  for (let k = 0; k < 3; k++) out[k] = a[k] + (b[k] - a[k]) * t;
}

// The other themes map the picture's brightness onto four colours.
function mapper(theme) {
  const ramp = THEMES[theme].ramp?.map((c, i) => [STOPS[i], rgb(c)]);
  return c => { if (ramp) along(ramp, c[0] * .299 + c[1] * .587 + c[2] * .114, c); return c; };
}

export function colourOf(theme, hex) {
  return `rgb(${mapper(theme)(rgb(hex)).map(Math.round)})`;
}

let grain;
function grainTile() {
  if (grain) return grain;
  grain = document.createElement('canvas');
  grain.width = grain.height = 192;
  const g = grain.getContext('2d'), d = g.createImageData(192, 192);
  for (let i = 0; i < d.data.length; i += 4) {
    const v = Math.random() < .5 ? 0 : 255;
    d.data[i] = d.data[i + 1] = d.data[i + 2] = v;
    d.data[i + 3] = Math.random() * 7;
  }
  g.putImageData(d, 0, 0);
  return grain;
}

// w and h in device pixels. `sun` is where the sun sits across the width, and
// `dusk` below 1 darkens the sky and `drop` lowers the hills, for text on top.
export function paint(canvas, w, h, theme, sun = .755, dusk = 1, drop = 0) {
  canvas.width = w; canvas.height = h;
  const g = canvas.getContext('2d'), map = mapper(theme), S = h * 16 / 9, at = px => SUN + (px / w - sun) * w / S;

  // The sky is smooth, so a small version scaled up looks the same.
  const k = Math.max(2, Math.round(h / 150)), sw = Math.ceil(w / k), sh = Math.ceil(h / k);
  const small = document.createElement('canvas');
  small.width = sw; small.height = sh;
  const sg = small.getContext('2d'), d = sg.createImageData(sw, sh), c = [0, 0, 0];
  for (let y = 0, i = 0; y < sh; y++) for (let x = 0; x < sw; x++, i += 4) {
    const v = (y + .5) / sh, u = (x + .5) / sw;
    along(SKY, (v * .8 + u * .2) * dusk, c);
    const glow = Math.exp(-(((at(u * w) - SUN) * 16 / 9) ** 2 + (v - .574) ** 2) / .287 ** 2) * dusk ** 3;
    c[0] += 60 * glow; c[1] += 42 * glow; c[2] += 12 * glow;
    map(c);
    d.data[i] = c[0]; d.data[i + 1] = c[1]; d.data[i + 2] = c[2]; d.data[i + 3] = 255;
  }
  sg.putImageData(d, 0, 0);
  g.imageSmoothingEnabled = true; g.imageSmoothingQuality = 'high';
  g.drawImage(small, 0, 0, w, h);

  const step = Math.max(2, h / 270);
  for (const [base, swing, colour, phase] of RIDGES) {
    g.beginPath(); g.moveTo(0, h);
    for (let px = 0; px < w + step; px += step) {
      let y = base;
      for (let i = 0; i < 7; i++) y += swing / (i + 1) ** 1.15 * Math.sin(at(px) * 6.28 * 1.1 * (i + 1) ** 1.25 + phase[i]);
      g.lineTo(px, (y / 2160 + drop) * h);
    }
    g.lineTo(w + step, h); g.closePath();
    g.fillStyle = colourOf(theme, colour); g.fill();
  }
  g.fillStyle = g.createPattern(grainTile(), 'repeat'); g.fillRect(0, 0, w, h);
}
