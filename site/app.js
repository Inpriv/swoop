import { THEMES, paint, colourOf } from './scene.js';
import { mark, redraw } from './marks.js';

const $ = s => document.querySelector(s), $$ = s => [...document.querySelectorAll(s)];
const calm = matchMedia('(prefers-reduced-motion: reduce)');
const touch = matchMedia('(pointer: coarse)').matches;
const sleep = ms => new Promise(r => setTimeout(r, ms));
const root = document.documentElement;
const memory = { get: k => { try { return localStorage.getItem(k); } catch { return null; } }, set: (k, v) => { try { localStorage.setItem(k, v); } catch { /* private window */ } } };

// ---- the hills and the theme

const scene = $('#scene');
let theme = 'swoop', drawn = '';

function drawHills() {
  const dpr = Math.min(devicePixelRatio || 1, 2), w = scene.clientWidth, h = scene.clientHeight;
  if (!w || !h) return;
  const lead = $('.lead').getBoundingClientRect().bottom - scene.getBoundingClientRect().top;
  const same = [w, h, dpr, theme, Math.round(lead)].join(); if (same === drawn) return; drawn = same;
  const wide = w / h > 1.2, drop = Math.min(.2, Math.max(0, lead / h - .55));
  paint(scene, Math.round(w * dpr), Math.round(h * dpr), theme, wide ? .8 : 1.02, (wide ? .93 : .78) - drop, drop);
}

function setTheme(name) {
  theme = name;
  const t = THEMES[name];
  ['bar', 'mask', 'text', 'quiet', 'signal', 'ink', 'card'].forEach((v, i) => root.style.setProperty('--' + v, t.ui[i]));
  root.style.setProperty('--ground', colourOf(name, '#1b2632'));
  root.style.setProperty('--sky', colourOf(name, '#1a273a'));
  $('meta[name=theme-color]').content = getComputedStyle(root).getPropertyValue('--sky');
  $$('.swatches button').forEach(b => b.setAttribute('aria-pressed', b.dataset.theme === name));
  drawHills();
  memory.set('theme', name);
}

for (const [id, t] of Object.entries(THEMES)) {
  const b = document.createElement('button');
  b.type = 'button'; b.dataset.theme = id;
  b.append(document.createElement('canvas'), t.name);
  b.addEventListener('click', () => setTheme(id));
  $('.swatches').append(b);
}
function drawSwatches() {
  for (const b of $$('.swatches button')) {
    const c = b.firstChild, d = Math.min(devicePixelRatio || 1, 2);
    if (c.clientWidth && c.dataset.at !== (c.dataset.at = `${c.clientWidth} ${c.clientHeight} ${d}`)) paint(c, Math.round(c.clientWidth * d), Math.round(c.clientHeight * d), b.dataset.theme, .62);
  }
}

const screenSize = () => {
  const d = devicePixelRatio || 1, k = Math.min(1, 7680 / (screen.width * d));
  return [Math.round(screen.width * d * k), Math.round(screen.height * d * k)];
};
function nameSave() { const [w, h] = screenSize(); $('#save').textContent = `Save this wallpaper, ${w} × ${h}`; }
$('#save').addEventListener('click', async () => {
  const [w, h] = screenSize(), c = document.createElement('canvas');
  paint(c, w, h, theme, w / h > 1.2 ? .755 : .6);
  const blob = await new Promise(r => c.toBlob(r, 'image/png'));
  if (!blob) return;
  // On a phone the share sheet can put it straight into the photos.
  const file = new File([blob], `swoop-${theme}.png`, { type: 'image/png' });
  if (touch && navigator.canShare?.({ files: [file] })) { try { return await navigator.share({ files: [file] }); } catch (e) { if (e.name === 'AbortError') return; } }
  const a = document.createElement('a');
  a.href = URL.createObjectURL(blob); a.download = `swoop-${theme}-${w}x${h}.png`; a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 30000);
});

// ---- eyes

const eyes = $$('.eye').map(el => ({ el, glint: el.querySelector('.glint'), r: +el.dataset.r }));
let gazeAt = null;
function look(x, y) {
  gazeAt = [x, y];
  for (const e of eyes) {
    const b = e.el.getBoundingClientRect();
    if (!b.width || b.bottom < -50 || b.top > innerHeight + 50) continue;
    const dx = x - (b.x + b.width / 2), dy = y - (b.y + b.height / 2), far = Math.hypot(dx, dy) || 1, k = Math.min(1, far / (b.width * 1.1)) * e.r * .44;
    e.glint.style.transform = `translate(${(dx / far * k).toFixed(1)}px,${(dy / far * k).toFixed(1)}px)`;
  }
}
addEventListener('pointermove', e => { if (!task) look(e.clientX, e.clientY); }, { passive: true });
if (touch && !calm.matches) setInterval(() => { if (!task && !document.hidden) look(Math.random() * innerWidth, Math.random() * innerHeight); }, 2600);
(async function blink() {
  while (!calm.matches) {
    await sleep(2600 + Math.random() * 4200);
    $$('.wordmark,.head').forEach(e => e.classList.add('shut'));
    await sleep(130);
    $$('.wordmark,.head').forEach(e => e.classList.remove('shut'));
  }
})();

// ---- the model's words, timed as Swoop received them (seconds into the clip)

const WORDS = [[2.78,'clic'],[2.8,'k 45'],[2.82,'8 17'],[2.85,'4 To'],[2.87,'\ntyp'],[2.9,'e Li'],[2.92,'sbon'],[2.95,'\ncli'],[2.97,'ck 6'],[3,'72 1'],[3.02,'74 D'],[3.05,'ay\nt'],[3.07,'ype '],[3.1,'Frid'],[3.12,'ay\nc'],[3.15,'lick'],[3.17,' 816'],[3.19,' 172'],[3.22,' Sea'],[3.24,'rch\n'],[3.98,'clic'],[4,'k 28'],[4.03,'2 26'],[4.05,'8 Ch'],[4.07,'eape'],[4.1,'st\nw'],[4.13,'ait '],[4.15,'500\n'],[4.17,'box '],[4.2,'197 '],[4.23,'381\n'],[4.25,'wait'],[4.28,' 350'],[4.3,'\ncir'],[4.32,'cle '],[4.35,'822 '],[4.37,'381 '],[4.4,'Dire'],[4.42,'ct, '],[4.45,'€14.'],[4.47,'50\nd'],[4.5,'one '],[4.52,'Take'],[4.55,' the'],[4.57,' 09:'],[4.61,'38 o'],[4.63,'n Fr'],[4.65,'iday'],[4.68,'. It'],[4.7,"'s €"],[4.73,'14.5'],[4.75,'0 an'],[4.78,'d di'],[4.8,'rect']];
const demo = $('#demo'), stream = $('#stream');
let shown = -1;
function showWords(t) {
  let n = 0;
  while (n < WORDS.length && WORDS[n][0] <= t) n++;
  const before = n ? 0 : t < 2.23 ? 1 : 2, key = n * 3 + before;
  if (key === shown) return;
  shown = key;
  if (before) {
    const e = document.createElement('em');
    e.textContent = before === 1 ? 'Nothing yet. You are still typing' : 'Looking at the screen';
    return stream.replaceChildren(e);
  }
  const lines = WORDS.slice(0, n).map(w => w[1]).join('').split('\n'), done = n === WORDS.length;
  stream.replaceChildren(...lines.flatMap((l, i) => {
    const last = i === lines.length - 1, s = document.createElement('span'), b = document.createElement('b'), [verb] = l.split(' ');
    if (!last) s.className = 'old';
    b.textContent = verb; s.append(b, l.slice(verb.length));
    if (last && !done) s.append(document.createElement('i'));
    return last ? [s] : [s, '\n'];
  }));
}
showWords(99);
if (calm.matches) { demo.controls = true; demo.loop = false; }
else new IntersectionObserver(([e]) => { if (e.isIntersecting) demo.play().catch(() => { demo.controls = true; }); else demo.pause(); }, { threshold: .25 }).observe(demo);
(function follow() { if (!demo.paused) { showWords(demo.currentTime); frameDemo(demo.currentTime); } requestAnimationFrame(follow); })();
demo.addEventListener('pause', () => { if (demo.ended) showWords(99); });

// On a phone the whole desktop would be tiny, so there the picture is a close-up
// that follows what happens: from when, the middle, and how much of the width.
const SHOTS = [[0, .5, .9, .46], [2.35, .67, .17, .56], [3.55, .28, .32, .5], [5.02, .21, .36, .46], [5.6, .83, .36, .4], [6.45, .5, .9, .5]];
const small = matchMedia('(max-width:700px) and (orientation:portrait)');
let shot = -1;
function frameDemo(t) {
  const close = small.matches && !calm.matches, box = demo.parentElement;
  box.classList.toggle('close', close);
  if (!close) { if (shot !== -1) { shot = -1; demo.style.transform = ''; } return; }
  const n = SHOTS.findLastIndex(s => s[0] <= t);
  if (n === shot || !box.clientWidth) return;
  const [, x, y, part] = SHOTS[n], W = box.clientWidth, H = box.clientHeight, w = W / part, h = w * 876 / 1440;
  const at = (c, size, view) => Math.min(0, Math.max(view - size, view / 2 - c * size));
  demo.style.transition = shot === -1 || n < shot ? 'none' : '';
  demo.style.transform = `translate(${at(x, w, W).toFixed(1)}px,${at(y, h, H).toFixed(1)}px) scale(${(1 / part).toFixed(4)})`;
  shot = n;
}
const reframe = () => { shot = -1; frameDemo(demo.currentTime); };
small.addEventListener('change', reframe);
demo.addEventListener('timeupdate', () => frameDemo(demo.currentTime));
reframe();

// ---- marks in the text, drawn as you reach them

const seen = new IntersectionObserver(es => es.forEach(e => {
  if (!e.isIntersecting) return;
  seen.disconnect();
  $$('[data-mark]').forEach((b, i) => setTimeout(() => mark(b, b.dataset.mark), calm.matches ? 0 : 200 + i * 320));
}), { rootMargin: '0px 0px -30% 0px' });
document.fonts.ready.then(() => seen.observe($('.points .big')));

// ---- copying

async function copy(text, button, from) {
  const was = button.dataset.was ??= button.textContent;
  try { await navigator.clipboard.writeText(text); button.textContent = 'Copied'; }
  catch { getSelection().selectAllChildren(from); button.textContent = 'Selected'; }
  clearTimeout(button.later); button.later = setTimeout(() => { button.textContent = was; }, 1600);
}
for (const li of $$('.lines li')) {
  const code = li.firstElementChild, b = document.createElement('button'), s = document.createElement('span');
  b.type = 'button'; s.textContent = 'Copy'; b.setAttribute('aria-label', `Copy ${code.textContent}`);
  b.append(code, s); li.append(b);
  b.addEventListener('click', () => copy(code.textContent, s, code));
}

// ---- every command, with what it prints

const COMMANDS = {
  bar: { see: ['What should I do?'], more: 'Bind this one to a key. The same key closes the bar again, and while a task runs it lets you add something. Type / in it for commands like /fix, /run and /undo. Shift+Enter starts a new line.' },
  voice: { see: ['Listening'], more: 'Say what you want and stop talking. Swoop writes it down and starts. While it works, it keeps going as you speak.' },
  do: { type: 'swoop do open my downloads folder', out: ['q:  0.4s', '  Opening Files\n', 'q:  5.4s', '  Pressing Ctrl+L\n', 'q:  5.6s', '  Typing\n', 'q:  5.7s', 'g:  Your Downloads folder is open'], more: 'You see the bar as well, so you can stop it or answer it there.' },
  here: { type: 'swoop do --here send the email', out: ['q:  0.4s', 'y:  Needs your OK:', ' Click “Send”\n        Allow it? [y/N] y\n', 'q:  1.7s', '  Clicking Send\n', 'q:  1.8s', 'g:  Sent'], more: 'No bar and no yellow pointer. When it needs your OK, it asks right here.' },
  stop: { see: ['Stopped'], more: 'Good to have on a key. Moving your mouse, the stop button and Esc in the bar work too.' },
  yes: { see: ['Waiting for you', 'Click “Send”?', 'Allow'], more: 'The same as pressing Allow in the bar. Useful on a key, so your hands can stay where they are.' },
  no: { see: ['Waiting for you', 'Click “Send”?', 'Don’t'], more: 'The same as pressing Don’t. Swoop leaves that alone and stops there.' },
  key: { out: ['Create a key at https://openrouter.ai/keys. A small credit limit on it is a good idea.\nPaste it here (it stays hidden):\n', 'g:The key works.', ' Saved to ~/.config/swoop/key'], more: 'It is tried out before it is saved, and only you can read the file.' },
  doctor: { rows: [['ok', 'API key', 'works'], ['ok', 'Desktop', 'GNOME input, DP-1 2560x1440'], ['ok', 'Screenshots', '2560x1440 in 3 ms'], ['ok', 'Pointer', 'lands exactly where it should'], ['ok', 'Windows', '4 open, through GNOME'], ['note', 'Background', 'not running; it starts when you run `swoop`']], more: 'Start here when something is off. It also tests how well your models hit buttons. Whatever is marked “fix” comes with the way to fix it. This example is shortened.' },
  bench: { type: 'swoop bench google/gemini-3.6-flash', out: ['10 clicks per model. Times are from sending the screenshot until the click could run.\n\n', 'q:model  hits  click  1st word  cost'], more: 'Without a name it tests the models you use now. Name one or more, as written on openrouter.ai, to compare them before you switch.' },
  settings: { pic: ['media/settings.jpg', 'The settings window on its Models page', 1170, 960], more: 'Pick models from the full list, change the colours, set limits and shortcuts. Every change is saved as you make it. The sliders button in the bar opens it too.' },
  config: { out: ['~/.config/swoop/config.toml\n\n', 'q:[models]\n', 'fast = "deepseek/deepseek-v4.1-flash-1214"\nsmart = "google/gemini-3.6-flash"'], more: 'Opens in your editor, or nano. It holds every setting, with a comment on each. What you save counts from the next task on.' },
  update: { out: ['Swoop 0.4.0 is out. You have 0.3.3\nInstall it now? [Y/n] y\n', 'b:Building and installing it\n', 'g:Swoop is now 0.4.0'], more: 'swoop update -y doesn’t ask first. swoop update --check only looks.' },
  undo: { out: ['q:  0.4s', '  Undoing: turn on dark mode\n', 'q:  1.1s', '  Clicking Light\n', 'q:  1.6s', 'g:  Light mode is back'], more: 'Works as a button on the result and by typing “undo” in the bar, too. Do it again to go one task further back. What was sent, paid or deleted for good stays that way, and Swoop says so.' },
  last: { out: ['b:open my downloads folder\n', '   1  open Files\n   1  key ctrl+l\n   1  type ~/Downloads\\n\n   1  done Your Downloads folder is open\n  Your Downloads folder is open ', 'q:(5.6 s, $0.0001)'], more: 'The last five tasks, with every line the model wrote. This list never leaves your computer.' },
  quit: { more: 'Prints nothing. Swoop starts by itself again the next time you use it.' },
  help: { out: ['Swoop drives your desktop with OpenRouter models.\n\n  swoop         open or close the bar\n  swoop voice   start or stop listening\n  swoop stop    stop whatever it is doing\n', 'q:  …'], more: 'swoop --version prints only the version.' },
};
const el = (tag, cls, text) => { const e = document.createElement(tag); if (cls) e.className = cls; if (text != null) e.textContent = text; return e; };
const SHADE = { q: 'quiet', g: 'good', y: 'warn', b: 'strong' };
function barLike([text, title, chosen]) {
  // The bar as it looks on the desktop, borrowed from the one on this page.
  const box = el('div', 'look' + (title ? ' needs' : '')), b = el('div', 'bar'), head = $('#bar .head').cloneNode(true);
  head.classList.remove('shut'); b.append(head, el('span', 'says', text));
  if (title) {
    const c = el('div', 'card'), p = el('div', 'choice');
    for (const t of ['Allow', 'Don’t']) p.append(el('span', t === chosen ? 'chosen' : '', t));
    c.append(el('strong', '', title), p); box.append(c);
  }
  box.append(b);
  return box;
}
const board = $('.board'), term = el('div', 'term'), rows = $$('[data-cmd]'), beside = matchMedia('(min-width:861px)');
let picked = null, typing = 0;
function place() {
  if (!picked) return term.remove();
  if (beside.matches) { if (term.parentElement !== board) board.append(term); }
  else picked.after(term);
}
function pick(b, quick) {
  const me = ++typing;
  picked?.setAttribute('aria-expanded', false);
  // On a phone the answer opens under the command, and a second tap closes it.
  if (b === picked && !beside.matches && !quick) { picked = null; return place(); }
  picked = b; b.setAttribute('aria-expanded', true);
  const c = COMMANDS[b.dataset.cmd], line = c.type ?? b.querySelector('code').textContent.replace(' task', '');
  const top = el('p', 'line'), typed = el('code', '', line), again = el('button', '', 'Copy'), out = el('div', 'out');
  again.type = 'button'; again.addEventListener('click', () => copy(line, again, typed));
  top.append(el('span', 'quiet', '$'), typed, again);
  if (c.see) out.append(barLike(c.see));
  if (c.pic) { const i = el('img', 'pic'); [i.src, i.alt, i.width, i.height] = c.pic; out.append(i); }
  for (const [mark, what, how] of c.rows ?? []) { const r = el('div', 'row'); r.append(el('span', mark === 'ok' ? 'good' : 'warn', mark), el('span', '', what), el('span', '', how)); out.append(r); }
  if (c.out) { const p = el('pre'); for (const part of c.out) p.append(SHADE[part[0]] && part[1] === ':' ? el('span', SHADE[part[0]], part.slice(2)) : part); out.append(p); }
  term.replaceChildren(top, out, el('p', 'more', c.more)); term.classList.remove('typing');
  place();
  if (quick || calm.matches) return;
  typed.textContent = ''; term.classList.add('typing');
  const step = Math.min(34, 420 / line.length);
  (async () => {
    for (let i = 1; i <= line.length; i++) { await sleep(step); if (me !== typing) return; typed.textContent = line.slice(0, i); }
    await sleep(120); if (me === typing) term.classList.remove('typing');
  })();
}
for (const b of rows) { b.setAttribute('aria-expanded', false); b.addEventListener('click', () => pick(b)); }
const start = $('[data-cmd=do]');
beside.addEventListener('change', () => { if (!picked && beside.matches) pick(start, true); else place(); });
if (beside.matches) pick(start, true);

// ---- install helpers

// Someone reading this on a phone needs it on their computer.
if (touch && Math.min(screen.width, screen.height) < 600) {
  const b = $('#handoff button'), url = 'https://swoop.inpriv.xyz/#install';
  $('#handoff').hidden = false;
  if (!navigator.share) b.textContent = 'Copy the link for your computer';
  b.addEventListener('click', () => { if (navigator.share) navigator.share({ title: 'Swoop: tell your desktop what to do', url }).catch(() => {}); else copy(url, b, b); });
  // iPhones then play the film full screen.
  $('#movie').removeAttribute('playsinline');
}

for (const box of $$('.cmd')) {
  const b = document.createElement('button');
  b.type = 'button'; b.textContent = 'Copy';
  b.addEventListener('click', () => { const pre = box.querySelector('pre'); copy(pre.textContent.trim(), b, pre); });
  box.append(b);
}
const KEYS = {
  Hyprland: 'hl.bind("SUPER + SPACE", hl.dsp.exec_cmd("swoop"))\nhl.bind("SUPER + SHIFT + SPACE", hl.dsp.exec_cmd("swoop voice"))\nhl.bind("SUPER + Escape", hl.dsp.exec_cmd("swoop stop"))',
  'Hyprland before 0.55': 'bind = SUPER, SPACE, exec, swoop\nbind = SUPER SHIFT, SPACE, exec, swoop voice\nbind = SUPER, Escape, exec, swoop stop',
  'Sway and i3': 'bindsym $mod+space exec swoop\nbindsym $mod+Shift+space exec swoop voice\nbindsym $mod+Escape exec swoop stop',
  niri: 'Mod+Space { spawn "swoop"; }\nMod+Shift+Space { spawn "swoop" "voice"; }\nMod+Escape { spawn "swoop" "stop"; }',
  Plasma: 'System Settings, Keyboard, Shortcuts,\nAdd New, Command: swoop',
  GNOME: 'Settings, Keyboard, View and Customize Shortcuts,\nCustom Shortcuts, Command: swoop',
};
const tabs = $('.tabs');
Object.keys(KEYS).forEach((k, i) => {
  const b = document.createElement('button');
  b.type = 'button'; b.role = 'tab'; b.textContent = k;
  b.setAttribute('aria-controls', 'keymap');
  b.addEventListener('click', () => pickTab(i));
  tabs.append(b);
});
function pickTab(i) {
  [...tabs.children].forEach((b, j) => { b.setAttribute('aria-selected', i === j); b.tabIndex = i === j ? 0 : -1; });
  $('#keymap code').textContent = Object.values(KEYS)[i];
}
tabs.addEventListener('keydown', e => {
  const d = { ArrowRight: 1, ArrowLeft: -1 }[e.key], n = tabs.children.length;
  if (!d) return;
  const i = ([...tabs.children].indexOf(document.activeElement) + d + n) % n;
  pickTab(i); tabs.children[i].focus();
});
pickTab(0);

// ---- Swoop, working on this page

const ui = $('#swoop'), bar = $('#bar'), ask = $('#ask'), card = $('#card'), statusLine = $('#status'), clock = $('#clock'), stopBtn = $('#stop'), pointer = $('#pointer');
let task = null, clear = [];
class Stopped extends Error {}

const say = t => { statusLine.textContent = t; };
const check = t => { if (t !== task) throw new Stopped(); };
function state(name) {
  ui.classList.toggle('busy', name === 'busy');
  ui.classList.toggle('needs', name === 'needs');
  statusLine.hidden = stopBtn.hidden = !name;
  clock.hidden = name !== 'busy';
}
function showCard(title, meta, extra) {
  const s = document.createElement('strong'); s.textContent = title;
  card.replaceChildren(s);
  if (meta) { const m = document.createElement('div'); m.className = 'meta'; m.textContent = meta; card.append(m); }
  if (extra) card.append(extra);
  card.hidden = false;
  ui.classList.add('answered');
}
function hideCard() { card.hidden = true; ui.classList.remove('answered'); }
function tidy() { clear.forEach(f => f()); clear = []; }

async function glide(el, dy = .5) {
  const b = el.getBoundingClientRect(), x = b.x + Math.min(b.width / 2, 260), y = b.y + b.height * dy;
  if (pointer.style.opacity !== '1') { pointer.style.transition = 'none'; pointer.style.transform = `translate(${innerWidth / 2}px,${innerHeight - 70}px)`; pointer.getBoundingClientRect(); pointer.style.transition = ''; pointer.style.opacity = 1; }
  pointer.style.transform = `translate(${x}px,${y}px)`;
  look(x, y);
  await sleep(calm.matches ? 60 : 330);
  return [x, y];
}
async function scrollToIt(el, where = .36) {
  const b = el.getBoundingClientRect(), max = root.scrollHeight - innerHeight;
  if (b.top > innerHeight * .1 && b.bottom < innerHeight * .74) return;
  const from = scrollY, to = Math.max(0, Math.min(max, from + b.top - innerHeight * where + Math.min(b.height, innerHeight * .3) / 2)), t0 = performance.now(), ms = calm.matches ? 0 : Math.min(900, 380 + Math.abs(to - from) * .12), me = task;
  pointer.style.opacity = 0;
  await new Promise(done => (function go(now) {
    const t = ms ? Math.min(1, (now - t0) / ms) : 1, e = t < .5 ? 4 * t ** 3 : 1 - (2 - 2 * t) ** 3 / 2;
    if (task !== me) return done();
    scrollTo({ top: from + (to - from) * e, behavior: 'instant' });
    t < 1 ? requestAnimationFrame(go) : done();
  })(t0));
  await sleep(40);
}

// What a task can do. Each step stops dead if the task was stopped.
function hands(me) {
  let steps = 0;
  const step = async (text, f) => { check(me); steps++; say(text); await f(); check(me); };
  return {
    get steps() { return steps; },
    find: (el, text = 'Looking', where) => step(text, () => scrollToIt(el, where)),
    click: (el, text) => step(text, async () => {
      const [x, y] = await glide(el); check(me);
      const p = $('#pulse'); p.style.left = x - 27 + 'px'; p.style.top = y - 27 + 'px';
      p.classList.remove('click'); p.offsetWidth; p.classList.add('click');
      el.click(); await sleep(180);
    }),
    mark: (el, shape) => step('Pointing it out', async () => { pointer.style.opacity = 0; clear.push(mark(el, shape)); await sleep(calm.matches ? 0 : 380); }),
    ask: async (text) => {
      check(me); state('needs'); say('Waiting for you');
      const row = document.createElement('div'); row.className = 'pick';
      const yes = document.createElement('button'), no = document.createElement('button');
      yes.type = no.type = 'button'; yes.className = 'yes';
      yes.innerHTML = 'Allow<span>Enter</span>'; no.innerHTML = 'Don’t<span>Esc</span>';
      row.append(yes, no); showCard(text, '', row); yes.focus({ preventScroll: true });
      const waited = performance.now();
      const ok = await new Promise(r => { yes.onclick = () => r(true); no.onclick = () => r(false); me.answer = r; });
      me.answer = null; me.t0 += performance.now() - waited; hideCard(); check(me);
      state('busy');
      return ok;
    },
  };
}

const row = d => $(`[data-desk=${d}]`), cell = d => row(d).querySelector('td span');
const desk = (d, answer) => async h => { await h.find(row(d), 'Looking it up'); await h.mark(cell(d), 'box'); return answer; };
const wear = id => async h => {
  const b = $(`[data-theme=${id}]`), had = theme === id;
  await h.find(b, 'Finding the themes', .3); await h.click(b, `Clicking ${THEMES[id].name}`);
  if (had) return `Already wearing ${THEMES[id].name}`;
  return id === 'swoop' ? 'Back to my own feathers' : `${THEMES[id].name}, hills included`;
};
const send = async h => {
  await h.find($('.letter'), 'Finding the email');
  if (!await h.ask('Click “Send”?')) return 'Not sent. The email is still there';
  await h.click($('#send'), 'Clicking Send');
  return 'Sent. Not really, of course: it was a pretend email';
};
const command = async (h, name) => {
  const b = $(`[data-cmd=${name}]`);
  await h.find(b, 'Finding the command', .25);
  if (b !== picked) await h.click(b, `Clicking ${b.querySelector('code').textContent}`);
  await h.mark(b.querySelector('code'), 'underline');
};
const TRICKS = [
  [/^swoop +(do|voice|stop|yes|no|key|doctor|bench|settings|config|undo|update|last|quit|help)\b/, async (h, [, name]) => { await command(h, name); return 'This is what you get on your computer'; }],
  [/updat|upgrad|new(est)? version/, async h => { await command(h, 'update'); return 'One command does it. It asks first'; }],
  [/doctor|broken|problem|(not|n['’]?t) work/, async h => { await command(h, 'doctor'); return 'It looks at everything and says how to fix it'; }],
  [/change .*model|which model|^models?\W*$/, async h => { await command(h, 'settings'); return 'Any OpenRouter model that reads images. Pick it in the settings'; }],
  [/\bundo|take .*back|revert/, async h => { await command(h, 'undo'); return 'One word takes the last task back'; }],
  [/settings?|preferences|config/, async h => { await command(h, 'settings'); return 'There is a window for all of it'; }],
  [/command|terminal|\bcli\b|console|shell|what can i (type|do)/, async h => { await h.find($('#h-commands'), 'Finding the commands', .2); await h.mark($('#h-commands'), 'underline'); return 'All of them are here. Pick one to see what you get'; }],
  [/example|\btasks?\b|what .*(ask|say|try|tell)/, async h => { await h.find($('.asked'), 'Finding some examples', .3); await h.mark($('#h-tasks'), 'underline'); return 'Use your own words. These are only ideas'; }],
  [/catp|mocha/, wear('catppuccin')], [/gruv/, wear('gruvbox')], [/nord/, wear('nord')], [/ros[eé]|pine/, wear('rose-pine')],
  [/(default|original|normal|yellow|swoop('s)?) (theme|colou?r|style)|(theme|colou?rs?|style|set|change|switch|turn|go|back)\b.*\bto (swoop|default|normal|yellow)|(theme|colou?rs?|style|make it|wear) (swoop|default|normal|yellow)|^swoop\W*$|go back$|reset/, wear('swoop')],
  [/theme|colou?r|style|dark|light mode/, async h => { await h.find($('.swatches'), 'Finding the themes', .3); await h.mark($('#h-themes'), 'underline'); return 'Five to pick from. Try “make it gruvbox”'; }],
  [/wall|ultra|wide|background|hills/, async h => { await h.find($('#save'), 'Finding the wallpaper'); await h.mark($('#save'), 'box'); return 'This one is made for the screen you are on'; }],
  [/send|mail|ana\b/, send],
  [/hypr/, desk('hyprland', 'It uses the same protocols as Sway, but nobody has tried it on Hyprland yet')],
  [/sway/, desk('sway', 'Yes. Every test passes on Sway')], [/niri|river|wayfire|labwc/, desk('hyprland', 'Same protocols as Sway, not tried yet')],
  [/gnome/, desk('gnome', 'Yes. All tests pass on GNOME 46. GNOME 51 works too, so far only tried in an emulator')], [/kde|plasma/, desk('plasma5', 'Plasma 5.27 works, apart from accented letters. Plasma 6 is untried')],
  [/x11|xorg|i3|openbox/, desk('x11', 'Yes, tested on Openbox')],
  [/^(what|who)('s| is| are)? (is )?(swoop|this|it|you)\W*$/, async h => { await h.find($('.wordmark'), 'Going up'); await h.mark($('.tag'), 'underline'); return 'A desktop agent for Arch Linux. You say it, Swoop does the clicking and typing'; }],
  [/how .*\bworks?\W*$/, async h => { await h.find($('.words'), 'Finding the demo', .3); await h.mark($('.words h3'), 'underline'); return 'The model writes short lines and Swoop runs each one right away. Watch both here'; }],
  [/work|support|desktop|compositor|wayland/, async h => { await h.find($('.where table'), 'Looking it up'); await h.mark(row('sway').firstElementChild, 'circle'); return 'Sway is the best tested. The whole list is here'; }],
  [/key ?bind|bind|shortcut|hotkey/, async h => { await h.find($('.tabs'), 'Finding the key bindings', .3); await h.mark($('.tabs [aria-selected=true]'), 'box'); return 'Pick your desktop and copy the lines'; }],
  [/install|get (it|swoop|started)|download|pacman|package|set ?up/, async h => { await h.find($('#cmd-install'), 'Finding the install command'); await h.mark($('#cmd-install').parentElement, 'box'); return 'Three lines, on Arch. Then add your OpenRouter key'; }],
  [/price|cost|free|pay|money/, async h => { await h.find($('footer p'), 'Looking it up', .6); await h.mark($('footer p'), 'box'); return 'Swoop is free. You pay OpenRouter for the model you choose'; }],
  [/safe|priva|data|screenshot|trust|secur/, async h => { await h.find($('#privacy'), 'Looking it up'); await h.mark($('.know h3'), 'box'); return 'Your screen goes to OpenRouter and the model’s provider. Read this part first'; }],
  [/film|video|watch|movie|trailer/, async h => { await h.find($('#movie'), 'Finding the film', .3); await h.click($('#movie'), 'Pressing play'); $('#movie').play().catch(() => {}); return 'Enjoy. It is 43 seconds'; }],
  [/github|source|code|repo|star/, async h => { if (!await h.ask('Open github.com/Inpriv/swoop?')) return 'Fine, staying here'; window.open('https://github.com/Inpriv/swoop', '_blank', 'noopener'); return 'Opened in a new tab'; }],
  [/\bhow|fast|quick|speed|model|slow/, async h => { await h.find($('.words'), 'Finding the demo', .3); await h.mark($('.words h3'), 'underline'); return 'Each line runs as soon as it is written. Watch the words and the film together'; }],
  [/top|start|home|up\b/, async h => { await h.find($('.wordmark'), 'Going up'); return 'Back at the top'; }],
  [/show|circle|mark|point/, async h => { await h.find($('.points .big'), 'Finding it'); await h.mark($('#h-points'), 'circle'); return 'Like this'; }],
  [/^(hi|hey|hello|yo)\b|who are you|what are you/, async () => 'Hi. I can find things on this page, change its theme or send a pretend email'],
];

async function run(text) {
  if (task) return;
  const q = text.trim().toLowerCase();
  if (!q) return;
  tidy(); hideCard(); ask.value = ''; ask.blur();
  const me = task = { t0: performance.now(), answer: null };
  state('busy'); say('Looking');
  const tickTock = setInterval(() => { clock.textContent = ((performance.now() - me.t0) / 1000).toFixed(1) + ' s'; }, 100);
  clock.textContent = '0.0 s';
  const h = hands(me), trick = TRICKS.find(([r]) => r.test(q));
  try {
    await sleep(160); check(me);
    const answer = trick ? await trick[1](h, q.match(trick[0])) : null;
    check(me);
    const n = h.steps, t = ((performance.now() - me.t0) / 1000).toFixed(1);
    if (answer) showCard(answer, n ? `${t} s, ${n} step${n > 1 ? 's' : ''}` : '');
    else showCard('This bar only knows a few tricks on this page', 'The real one hands your words to the model you choose. Here, try “make it nord” or “how do I install it?”');
  } catch (e) {
    if (!(e instanceof Stopped)) throw e;
  } finally {
    clearInterval(tickTock);
    if (task === me) task = null;
    if (!task) { state(''); setTimeout(() => { if (!task) pointer.style.opacity = 0; }, 500); fold(); }
  }
  const mine = card.firstChild;
  setTimeout(() => { if (!task && card.firstChild === mine && !ui.matches(':hover,:focus-within')) { hideCard(); fold(); } }, 7000);
  setTimeout(() => { if (!task && card.firstChild === mine) tidy(); }, 14000);
}
function stop(why) {
  if (!task) return;
  const t = task; task = null; t.answer?.(false);
  state(''); hideCard(); tidy(); pointer.style.opacity = 0;
  showCard(why, '');
  setTimeout(() => { if (!task) { hideCard(); fold(); } }, 2200);
}

bar.addEventListener('submit', e => { e.preventDefault(); run(ask.value); });
bar.addEventListener('click', e => { if (!task && !ui.classList.contains('open') && !ui.classList.contains('answered')) { e.preventDefault(); open(); } });
stopBtn.addEventListener('click', () => stop('Stopped'));
$('#send').addEventListener('click', e => {
  if (task) { $('.letter').classList.add('sent'); $('#send').textContent = 'Sent'; setTimeout(() => { $('.letter').classList.remove('sent'); $('#send').textContent = 'Send'; }, 6000); return; }
  e.preventDefault(); run('send the email');
});
for (const t of ['How do I install it?', 'What can I type?', 'Make it Rosé Pine', 'Does it work on GNOME?']) {
  const b = document.createElement('button');
  b.type = 'button'; b.textContent = t; b.addEventListener('click', () => run(t));
  $('#tries').append(b);
}

// Keep above the keyboard of a phone. iPhones lay it over the page.
const view = window.visualViewport;
view?.addEventListener('resize', () => { const k = Math.round(innerHeight - view.height - view.offsetTop); root.style.setProperty('--keys', (view.scale > 1.05 || k < 80 ? 0 : k) + 'px'); });

function open() { ui.classList.add('open'); ask.focus({ preventScroll: true }); }
function fold() { ui.classList.toggle('open', scrollY < innerHeight * .35 && innerHeight > 600 || ui.contains(document.activeElement) && document.activeElement === ask || !!ask.value); }
addEventListener('scroll', () => { if (!task && !ui.classList.contains('answered')) fold(); }, { passive: true });
ask.addEventListener('blur', () => setTimeout(() => { if (!task && !ui.classList.contains('answered')) fold(); }, 150));
// Take the wheel and it lets go, like the real one.
for (const ev of ['wheel', 'touchmove']) addEventListener(ev, () => { if (task && !task.answer) stop('You have the mouse'); }, { passive: true });
addEventListener('keydown', e => {
  const typing = e.target.closest?.('input,textarea');
  if (e.key === '/' && !typing && !e.ctrlKey && !e.metaKey) { e.preventDefault(); hideCard(); open(); }
  if (e.key === 'Escape') { if (task?.answer) task.answer(false); else if (task) stop('Stopped'); else { hideCard(); ask.blur(); fold(); } }
});

// ---- go

setTheme(THEMES[memory.get('theme')] ? memory.get('theme') : 'swoop');
drawSwatches(); nameSave(); fold();
let later, broad = 0;
function settle() { drawHills(); drawSwatches(); nameSave(); redraw(); if (broad !== (broad = demo.parentElement.clientWidth)) reframe(); }
new ResizeObserver(() => { clearTimeout(later); later = setTimeout(settle, 80); }).observe(document.body);
addEventListener('resize', () => { clearTimeout(later); later = setTimeout(settle, 80); });
