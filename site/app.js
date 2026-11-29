// RamiWebDAW site: a tiny beat toy (steps + Dice + stack + history) and small page effects.
document.documentElement.classList.add('js');
const $ = (s, r = document) => r.querySelector(s);
const $$ = (s, r = document) => [...r.querySelectorAll(s)];
const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;

/* ---------- Beat toy ---------- */
const ROWS = [
  { name: 'Kick', c: '#f43f5e' },
  { name: 'Snare', c: '#f59e0b' },
  { name: 'Hat', c: '#22d3ee' },
  { name: 'Open', c: '#c084fc' },
];
const N = 16;
const pat = (s) => s.split(' ').map((r) => [...r].map((ch) => ch === 'x'));
// A: a dusty boom bap to start from.
const START = pat('x.....x...x..... ....x.......x... x.x.x.x.x.x.x.x. ...............x');

let alts = [{ steps: START, dice: false }];
let cur = 0, queued = null;
let history = [];
const clone = (a) => a.map((r) => r.slice());
const snap = (ai = false) => {
  history.push({ alts: alts.map((x) => ({ ...x, steps: clone(x.steps) })), cur, ai });
  if (history.length > 120) history.shift();
  renderTicks();
};

// Dice moves: each returns a new pattern; the result goes on the stack as a new alternative.
const rnd = (p) => Math.random() < p;
const MOVES = {
  fill(s) { s = clone(s);
    for (let i = 12; i < 16; i++) { s[1][i] = rnd(0.7) || i === 15; s[2][i] = false; }
    s[0][14] = rnd(0.5); return s; },
  busier(s) { s = clone(s);
    for (let i = 0; i < N; i++) { if (rnd(0.5)) s[2][i] = true; if (i % 4 === 3 && rnd(0.35)) s[1][i] = true; if (i % 2 && rnd(0.12)) s[0][i] = true; }
    if (rnd(0.6)) s[3][7] = true; return s; },
  sparser(s) { s = clone(s);
    for (let r = 0; r < 4; r++) for (let i = 0; i < N; i++) if (s[r][i] && i % 8 !== 0 && !(r === 1 && i % 8 === 4) && rnd(0.45)) s[r][i] = false;
    return s; },
  half(s) { s = clone(s);
    s[1] = s[1].map((_, i) => i === 8);
    s[0] = s[0].map((on, i) => i === 0 || (on && i > 8 && i % 2 === 0));
    s[2] = s[2].map((_, i) => i % 4 === 0 || (i % 4 === 2 && rnd(0.3)));
    return s; },
  remix(s) { s = clone(s);
    s[0] = s[0].map((_, i) => i === 0 || (i !== 4 && i !== 12 && rnd(i % 2 ? 0.12 : 0.3)));
    s[1] = s[1].map((_, i) => i === 4 || i === 12 || (i % 2 && rnd(0.12)));
    s[2] = s[2].map((_, i) => rnd(i % 2 ? 0.45 : 0.85));
    s[3] = s[3].map((_, i) => i % 4 === 2 && rnd(0.25));
    return s; },
};

const grid = $('#grid');
ROWS.forEach((row, r) => {
  const el = document.createElement('div');
  el.className = 'row'; el.style.setProperty('--c', row.c);
  el.innerHTML = '<span class="row-name">' + row.name + '</span><div class="cells"></div>';
  const cells = $('.cells', el);
  for (let i = 0; i < N; i++) {
    const b = document.createElement('button');
    b.className = 'cell'; b.type = 'button';
    b.setAttribute('aria-label', row.name + ' step ' + (i + 1));
    b.onclick = () => {
      const s = alts[cur].steps; s[r][i] = !s[r][i];
      if (s[r][i] && !playing) voice(r, ctx ? ctx.currentTime : 0);
      renderGrid(); snap();
    };
    cells.append(b);
  }
  grid.append(el);
});
const cellAt = (r, i) => grid.children[r].querySelector('.cells').children[i];

function renderGrid(flash) {
  const s = alts[cur].steps;
  ROWS.forEach((_, r) => { for (let i = 0; i < N; i++) {
    const b = cellAt(r, i), on = s[r][i], was = b.getAttribute('aria-pressed') === 'true';
    b.setAttribute('aria-pressed', on);
    if (flash && on && !was && !reduced) { b.classList.remove('new'); void b.offsetWidth; b.classList.add('new'); }
  } });
}
function renderAlts() {
  const box = $('#alts'); box.textContent = '';
  alts.forEach((a, i) => {
    const b = document.createElement('button');
    b.type = 'button'; b.className = 'alt' + (a.dice ? ' dice-made' : '') + (queued === i ? ' queued' : '');
    b.textContent = String.fromCharCode(65 + i);
    b.setAttribute('aria-pressed', i === cur);
    b.title = (a.dice ? 'Made by Dice (' + a.dice + '). ' : '') + (playing ? 'Switches on the next bar' : 'Switch to this alternative');
    b.onclick = () => select(i);
    box.append(b);
  });
}
function renderTicks() {
  const box = $('#ticks'); box.textContent = '';
  history.forEach((h, i) => {
    const t = document.createElement('button');
    t.type = 'button'; t.className = 'tick' + (h.ai ? ' ai' : '') + (i === history.length - 1 ? ' last' : '');
    t.setAttribute('aria-label', 'Restore moment ' + (i + 1));
    t.title = 'Moment ' + (i + 1) + ': click to restore it (restoring adds a new moment, nothing is lost)';
    t.onclick = () => { alts = h.alts.map((x) => ({ ...x, steps: clone(x.steps) })); cur = h.cur; queued = null; renderGrid(true); renderAlts(); snap(); hint('Restored moment ' + (i + 1) + '. That restore is a new moment too.'); };
    box.append(t);
  });
}
function select(i) {
  if (i === cur) { queued = null; renderAlts(); return; }
  if (playing) { queued = i; hint('Alternative ' + String.fromCharCode(65 + i) + ' lands on the next bar.'); }
  else { cur = i; renderGrid(true); snap(); }
  renderAlts();
}
const hintEl = $('#toyHint');
let hintT;
function hint(t) { hintEl.textContent = t; hintEl.classList.add('on'); clearTimeout(hintT); hintT = setTimeout(() => hintEl.classList.remove('on'), 2200); }

$$('[data-move]').forEach((b) => b.onclick = () => {
  const m = b.dataset.move;
  if (alts.length >= 12) { hint('The stack is full in this sketch. Click a history moment to go back.'); return; }
  alts.push({ steps: MOVES[m](alts[cur].steps), dice: b.textContent });
  b.classList.remove('roll'); void b.offsetWidth; b.classList.add('roll');
  hint(b.textContent + ' rolled. It went on the stack as ' + String.fromCharCode(64 + alts.length) + '.');
  if (!ctx) start();
  select(alts.length - 1); snap(true);
});

/* ---------- Audio (WebAudio, synthesized drums) ---------- */
let ctx, master, noiseBuf, playing = false, step = 0, nextT = 0, timer;
const visQ = [];
function initAudio() {
  ctx = new (window.AudioContext || window.webkitAudioContext)();
  master = ctx.createDynamicsCompressor();
  master.threshold.value = -10; master.ratio.value = 4;
  const g = ctx.createGain(); g.gain.value = 0.8;
  master.connect(g).connect(ctx.destination);
  noiseBuf = ctx.createBuffer(1, ctx.sampleRate, ctx.sampleRate);
  const d = noiseBuf.getChannelData(0);
  for (let i = 0; i < d.length; i++) d[i] = Math.random() * 2 - 1;
}
function env(g, t, peak, dec) { g.gain.setValueAtTime(peak, t); g.gain.exponentialRampToValueAtTime(0.001, t + dec); }
function noise(t, dec, type, f, q, peak) {
  const s = ctx.createBufferSource(); s.buffer = noiseBuf;
  const fl = ctx.createBiquadFilter(); fl.type = type; fl.frequency.value = f; fl.Q.value = q;
  const g = ctx.createGain(); env(g, t, peak, dec);
  s.connect(fl).connect(g).connect(master); s.start(t); s.stop(t + dec + 0.05);
}
function voice(r, t) {
  if (!ctx) return;
  if (r === 0) { const o = ctx.createOscillator(), g = ctx.createGain();
    o.frequency.setValueAtTime(150, t); o.frequency.exponentialRampToValueAtTime(42, t + 0.16);
    env(g, t, 1, 0.45); o.connect(g).connect(master); o.start(t); o.stop(t + 0.5);
    noise(t, 0.012, 'highpass', 3000, 0.7, 0.25); }
  if (r === 1) { const o = ctx.createOscillator(), g = ctx.createGain(); o.type = 'triangle';
    o.frequency.setValueAtTime(220, t); o.frequency.exponentialRampToValueAtTime(160, t + 0.08);
    env(g, t, 0.45, 0.12); o.connect(g).connect(master); o.start(t); o.stop(t + 0.15);
    noise(t, 0.2, 'bandpass', 1900, 0.8, 0.7); }
  if (r === 2) noise(t, 0.045, 'highpass', 8000, 0.8, 0.32);
  if (r === 3) noise(t, 0.3, 'highpass', 7000, 0.6, 0.28);
}
function tick() {
  const bpm = Math.min(180, Math.max(60, +$('#bpm').value || 90));
  const sixteenth = 60 / bpm / 4, swing = +$('#swing').value / 100;
  while (nextT < ctx.currentTime + 0.12) {
    if (step === 0 && queued !== null) { cur = queued; queued = null; hint('Now playing ' + String.fromCharCode(65 + cur) + '. A is still on the stack.'); renderGrid(true); renderAlts(); snap(); }
    const t = nextT + (step % 2 ? sixteenth * swing * 0.66 : 0);
    const s = alts[cur].steps;
    for (let r = 0; r < ROWS.length; r++) if (s[r][step]) voice(r, t);
    visQ.push({ step, t });
    nextT += sixteenth; step = (step + 1) % N;
  }
}
let lastVis = -1;
function draw() {
  if (!playing) return;
  while (visQ.length && visQ[0].t <= ctx.currentTime) {
    const { step: s } = visQ.shift();
    ROWS.forEach((_, r) => { if (lastVis >= 0) cellAt(r, lastVis).classList.remove('now'); cellAt(r, s).classList.add('now'); });
    lastVis = s;
  }
  requestAnimationFrame(draw);
}
function start() {
  if (!ctx) initAudio();
  ctx.resume();
  playing = true; step = 0; nextT = ctx.currentTime + 0.05; visQ.length = 0;
  timer = setInterval(tick, 25); tick(); requestAnimationFrame(draw);
  $('#play').setAttribute('aria-pressed', 'true'); $('#play .sr').textContent = 'Stop';
  hint('Click any cell. Roll the Dice. Flip A / B.');
  renderAlts();
}
function stop() {
  playing = false; clearInterval(timer);
  if (queued !== null) { cur = queued; queued = null; renderGrid(true); snap(); }
  $$('.cell.now').forEach((c) => c.classList.remove('now')); lastVis = -1;
  $('#play').setAttribute('aria-pressed', 'false'); $('#play .sr').textContent = 'Play';
  renderAlts();
}
$('#play').onclick = () => (playing ? stop() : start());
$('[data-play]').addEventListener('click', () => { if (!playing) start(); });
addEventListener('keydown', (e) => {
  if (e.code !== 'Space' || e.target.closest('input,button,a,textarea')) return;
  const r = $('#toy').getBoundingClientRect();
  if (r.bottom < 0 || r.top > innerHeight) return; // only while the toy is on screen
  e.preventDefault(); playing ? stop() : start();
});

renderGrid(); renderAlts(); snap();

/* ---------- Sculptor: 24 overtones, additive synthesis ---------- */
const P = 24, F0 = 261.63;
const base = () => Array.from({ length: P }, (_, k) => Math.min(1, 0.95 / Math.pow(k + 1, 0.85)) * (k % 7 === 6 ? 0.4 : 1));
let gains = base();
const pBox = $('#partials');
for (let k = 0; k < P; k++) pBox.append(document.createElement('i'));
const bright = () => +$('#sBright').value, decayX = () => +$('#sDecay').value / 100;
// Brightness tilts the bars by dB per octave above the fundamental.
const shown = (k) => Math.min(1, gains[k] * Math.pow(10, (bright() * Math.log2(k + 1)) / 20));
function drawPartials() { [...pBox.children].forEach((b, k) => b.style.setProperty('--a', Math.max(0.02, shown(k)).toFixed(3))); }
let dragging = false;
function sculptAt(e) {
  const r = pBox.getBoundingClientRect();
  const k = Math.floor(((e.clientX - r.left) / r.width) * P);
  if (k < 0 || k >= P) return;
  const want = Math.max(0, Math.min(1, (r.bottom - e.clientY) / (r.height - 20)));
  gains[k] = want / Math.max(0.05, Math.pow(10, (bright() * Math.log2(k + 1)) / 20));
  drawPartials();
}
pBox.addEventListener('pointerdown', (e) => { pBox.classList.remove('ring'); dragging = true; pBox.setPointerCapture(e.pointerId); sculptAt(e); });
pBox.addEventListener('pointermove', (e) => dragging && sculptAt(e));
pBox.addEventListener('pointerup', () => { if (dragging) { dragging = false; hear(); } });
$('#sBright').oninput = drawPartials;
$('#sBright').onchange = $('#sDecay').onchange = () => hear();
$('#sReset').onclick = () => { gains = base(); $('#sBright').value = 0; $('#sDecay').value = 100; drawPartials(); hear(); };
function hear() {
  if (!ctx) initAudio();
  ctx.resume();
  const t = ctx.currentTime + 0.02, out = ctx.createGain();
  out.gain.value = 0.22; out.connect(master);
  for (let k = 0; k < P; k++) {
    const a = shown(k);
    const f = F0 * (k + 1) * Math.sqrt(1 + 0.0004 * (k + 1) * (k + 1)); // piano partials run a little sharp
    if (a < 0.01 || f > 16000) continue;
    const dec = (2.6 / (1 + k * 0.35)) * decayX(); // high partials die faster
    const o = ctx.createOscillator(), g = ctx.createGain();
    o.frequency.value = f;
    g.gain.setValueAtTime(0, t); g.gain.linearRampToValueAtTime(a / Math.sqrt(k + 1), t + 0.004);
    g.gain.exponentialRampToValueAtTime(0.0001, t + dec);
    o.connect(g).connect(out); o.start(t); o.stop(t + dec + 0.05);
  }
  noise(t, 0.05, 'bandpass', 1200, 0.7, 0.12); // a little hammer thump
  if (!reduced) {
    [...pBox.children].forEach((b, k) => b.style.setProperty('--d', ((2.6 / (1 + k * 0.35)) * decayX()).toFixed(2) + 's'));
    pBox.classList.remove('ring'); void pBox.offsetWidth; pBox.classList.add('ring');
    clearTimeout(hear.t); hear.t = setTimeout(() => pBox.classList.remove('ring'), 2700 * decayX() + 100);
  }
}
$('#sPlay').onclick = hear;
drawPartials();

/* ---------- Page effects ---------- */
const nav = $('#nav');
addEventListener('scroll', () => nav.classList.toggle('scrolled', scrollY > 8), { passive: true });

const io = new IntersectionObserver((es) => es.forEach((e) => {
  if (!e.isIntersecting) return;
  e.target.classList.add('in'); io.unobserve(e.target);
  if (e.target.id === 'chat') playChat();
}), { threshold: 0.15 });
$$('.reveal').forEach((el) => io.observe(el));

function playChat() {
  const items = $$('#chatBody > *');
  let t = 250;
  items.forEach((el) => { t += el.classList.contains('tool') ? 260 : 650; setTimeout(() => el.classList.add('shown'), reduced ? 0 : t); });
}

$$('.tabs button').forEach((b) => b.onclick = () => {
  $$('.tabs button').forEach((x) => x.setAttribute('aria-selected', x === b));
  const img = $('#tourImg');
  img.classList.add('fade');
  setTimeout(() => {
    img.src = 'img/' + b.dataset.img + '.webp'; img.alt = b.dataset.cap; $('#tourCap').textContent = b.dataset.cap;
    img.onload = () => img.classList.remove('fade');
  }, reduced ? 0 : 200);
});

$('#copy').onclick = async () => {
  const text = $('#cmds').textContent.replace(/^\$ /gm, '');
  try { await navigator.clipboard.writeText(text); $('#copy span').textContent = 'Copied'; }
  catch { $('#copy span').textContent = 'Select and copy'; }
  setTimeout(() => ($('#copy span').textContent = 'Copy'), 1800);
};
