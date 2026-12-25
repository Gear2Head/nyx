'use strict';
const { h, btn, iconBtn, glyph, setGlyph, on, live, lamp, setLamp, setLook, media, setMedia, calm, clamp, mix, smooth, Spring, run, A, setA, now, hm, nyx } = N;
const $ = (s, el = document) => el.querySelector(s);
const main = $('main'), axis = $('#axis'), paper = $('#paint'), ahead = $('#ahead'), past = $('#past'), root = document.documentElement;
const say = text => { $('#live').textContent = text; };
const sec = d => +d / 1000;
const HOUR = 3600, DAY = 86400, LANE = 42;

/* The page is measured once per size; everything else is a time and a scale */
let W = 0, H = 0, NX = 0, small = false, num = 0, numH = 0, band = 0, bandH = 0, below = 0, stage = 0, numF = 48, wide = {};
const PLAY = 44; // the sleeves' lane under the band
function measure() {
  W = root.clientWidth; H = innerHeight; small = W <= 720;
  NX = Math.round(small ? W * 0.5 : W * 0.36);
  const g = paper.getContext('2d');
  numF = small ? 36 : Math.round(clamp(H * 0.066, 36, 68)); numH = Math.round(numF * 1.12);
  num = small ? 330 : Math.round(H * 0.365); band = num + numH; bandH = small ? 72 : Math.round(H * (H > 900 ? 0.17 : 0.135)); below = band + bandH;
  stage = small ? below + PLAY + 3 * LANE : H;
  g.font = `400 100px Geist`; g.letterSpacing = '-5.5px';
  const em = g.measureText('00:00').width / 100;
  const big = Math.floor(small ? Math.min(132, (W - 32) / em) : Math.min((NX - 48) / em, (num - 48 - 12 - 32 - 52) / 0.82));
  g.font = `400 ${numF}px Geist`; g.letterSpacing = `${-0.045 * numF}px`;
  wide = { h: g.measureText('00').width, m: g.measureText('00:00').width };
  for (const [k, v] of Object.entries({ nx: NX, num, numh: numH, band, bandh: bandH, below, big, stage })) root.style.setProperty(`--${k}`, `${v}px`);
  main.classList.toggle('tall', !small && H > 900);
  marks.forEach(m => { m.w = 0; }); dirty = true;
}

/* Time and scale. `z` is the logarithm of pixels per second, so a zoom feels the same at every scale; `off` is how far one looks away from now, in seconds. */
const SCALES = { 'Gün': () => (small ? W / 7 : W / 11) / HOUR, 'Saat': () => W / (small ? 30 : 75) / 60, 'Dakika': () => W / (small ? 90 : 240), 'Saniye': () => W / (small ? 12 : 30) };
let mine = 0; // the scale the user chose
const z = new Spring(0, 90, 19, 0.001), off = new Spring(0, 70, 17, 0.5);
let glide = 0, gripped = false, dirty = true;
const px = () => Math.exp(z.value);
const T = () => sec(now());
const xOf = t => NX + (t - T() - off.value) * px();
const tOf = x => T() + off.value + (x - NX) / px();
const LOW = () => Math.log(W / (48 * HOUR)), HIGH = () => Math.log(W / 8);
let hold = 0, holding = false;
// What the axis has to show decides the scale: a hold, a question, a timer about to end, or else the user's choice.
function wanted() {
  if (N.approval) return Math.log(holding ? (W - NX) * 0.62 / 1.2 : (W - NX - (small ? 24 : 72)) / 60);
  const t = soon(); return t ? Math.max(mine, Math.log((W - NX) * 0.72 / 12)) : mine;
}
const soon = () => N.TIMERS.find(t => sec(t.at) - T() < 12);
function rescale() {
  const to = wanted(); if (to === z.target) return;
  z.to(to, holding ? 170 : 90, holding ? 26 : 19); if (N.approval || soon()) home(); dirty = true;
}
function zoom(d) { mine = clamp(mine + d, LOW(), HIGH()); rescale(); syncScale(); }
function home() { glide = 0; off.eps = 0.5 / px(); off.to(0); dirty = true; }
const moveBy = seconds => { off.jump(clamp(off.value + seconds, -2 * DAY, 2 * DAY)); dirty = true; };

/* The lamp's day: which look, how bright, from when. A colour at any moment follows from it, so nothing has to be stored per pixel. */
const flat = (hex, bright) => ({ look: { ...lamp.look, style: -1, color: N.rgb(hex) }, bright });
const sceneLook = name => { const s = N.SCENES.find(x => x.name === name) ?? N.SCENES[1]; return { look: { ...lamp.look, style: s.look?.style ?? 0, period: s.period ?? 30, palette: s.colors.map(N.rgb), color: N.rgb(s.colors[0]) }, bright: s.bright }; };
const written = [];
{
  const start = T(), first = start - 206 * 60;
  for (let d = -3; d <= 0; d++) {
    const at = (a, b) => sec(N.today(a, b, d));
    for (const [from, to, what] of [[at(7, 30), at(8, 40), flat('#FFC58A', 55)], [at(19, 0), at(23, 45), sceneLook('Gün batımı')]]) if (to < first) written.push({ from, ...what }, { from: to });
  }
  written.push({ from: first, ...sceneLook('Gün batımı'), bright: 60 }, { from: start - 118 * 60, ...flat('#FF9A3D', 64) }, { from: start - 73 * 60, ...flat('#FF7814', 72) }, { from: start - 34 * 60, look: { ...lamp.look }, bright: 72 }, { from: start - 9 * 60 });
}
const burning = () => lamp.linked && lamp.power;
function write() {
  const last = written.at(-1), entry = burning() ? { from: T(), look: lamp.look, bright: lamp.bright } : { from: T() };
  if (last.look === entry.look && last.bright === entry.bright) return;
  if (T() - last.from < 0.12) written.pop();
  written.push(entry); dirty = true;
}
on('lamp', write);
if (burning()) write();
function lookAt(t) { let a = 0, b = written.length; while (a < b) { const m = (a + b) >> 1; if (written[m].from <= t) a = m + 1; else b = m; } return written[a - 1]; }
// What the schedules will do, as spans from now on.
let coming = [];
function plan() {
  coming = [{ from: T(), ...(burning() ? { look: lamp.look, bright: lamp.bright } : {}) }];
  const list = [];
  for (let d = 0; d < 4; d++) { const day = (N.today(12, 0, d).getDay() + 6) % 7; for (const p of N.PLANS) if (p.on && p.days[day]) { const [a, b] = p.time.split(':'); const at = sec(N.today(+a, +b, d)); if (at > T()) list.push([at, p]); } }
  let last = burning() ? { look: lamp.look, bright: lamp.bright } : flat('#FFC58A', 55);
  for (const [at, p] of list.sort((a, b) => a[0] - b[0])) {
    if (p.act === 2) last = sceneLook(p.scene);
    coming.push(p.act === 1 ? { from: at } : { from: at, ...last });
  }
}
const planAt = t => { let s = coming[0]; for (const c of coming) { if (c.from > t) break; s = c; } return s; };
on('plan', () => { plan(); refresh(); }); on('lamp', plan);

/* What played */
const spins = N.PLAYED.map(p => ({ song: p.song, from: sec(p.from), to: sec(p.to) }));
let spin = media.playing ? { song: media.at, from: T() - media.pos } : null;
on('media', () => {
  if (spin && (!media.playing || spin.song !== media.at)) { if (T() - spin.from > 1) spins.push({ ...spin, to: T() }); spin = null; }
  if (!spin && media.playing) spin = { song: media.at, from: T() };
  dirty = true;
});
on('track', () => { if (spin && spin.song !== media.at) spin = { song: media.at, from: T() }; });
const sleeves = N.SONGS.map(s => { const i = new Image(); i.onload = () => { dirty = true; }; i.src = s.art; return i; });

/* Marks: one kind of thing for all that has a time. Later ones stand nearer the band, so a stem never crosses a word. */
const marks = new Map();
let opened = null;
function mark(key, side, make) {
  let m = marks.get(key);
  if (!m) {
    m = { key, side, el: h('div', { class: 'mark-at' }), y: new Spring(0, 260, 30, 0.1), dx: new Spring(0, 200, 27, 0.2), a: new Spring(0, 260, 34, 0.005), w: 0, fresh: true };
    m.face = h('button', { class: 'face', type: 'button' }, m.t = h('span', { class: 't' }), m.word = h('span', { class: 'w elide' })); m.el.append(m.face);
    (side < 0 ? past : ahead).append(m.el); marks.set(key, m); make?.(m);
  }
  m.seen = true; return m;
}
const setText = (el, text) => { if (el.textContent !== text) { el.textContent = text; return true; } };
function face(m, time, words, label) { const a = setText(m.t, time) && !(m.more = ''), b = setText(m.word, words); if (a && time.length !== m.len || b) m.w = 0; m.len = time.length; m.face.setAttribute('aria-label', label ?? `${time} ${words}`); }
const nextAt = (hhmm, d = 0) => { const [a, b] = hhmm.split(':'); let t = sec(N.today(+a, +b, d)); while (t < T() - 60) t += DAY; return t; };
const hour2 = v => `${String(v).padStart(2, '0')}:00`;
const left = s => s >= HOUR ? `${Math.floor(s / HOUR)} sa ${Math.floor(s % HOUR / 60)} dk` : s >= 60 ? N.clock(s) : `${Math.max(0, Math.ceil(s))} sn`;

// Brings the list of marks up to date with what is known.
function refresh() {
  for (const m of marks.values()) m.seen = false;
  for (const p of N.PLANS) {
    const m = mark(`p${p.id}`, 1, m => {
      m.el.classList.add('moves'); drag(m, t => { const d = new Date(t * 1000); d.setMinutes(Math.round(d.getMinutes() / 5) * 5, 0, 0); if (hm(d) !== p.time) { p.time = hm(d); m.hand = sec(d); N.setPlan(); } });
      m.edit = () => [N.toggle({ label: `${p.time} kaydı`, value: p.on, change: v => N.setPlan(p, { on: v }) }), N.choice({ label: 'Yapılacak', options: ['Aç', 'Kapat', 'Sahne'], index: p.act, change: i => N.setPlan(p, { act: i, scene: p.scene ?? N.SCENES[1].name }) }), btn('Sil', () => { open(null); N.dropPlan(p); axis.focus({ preventScroll: true }); }, 'plain', `${p.time} kaydını sil`)];
    });
    m.at = m.hand ?? nextAt(p.time); m.repeat = true; m.el.classList.toggle('off', !p.on);
    m.more = ''; m.t.replaceChildren(p.time, h('em', {}, `  ${N.daysText(p.days).toLocaleLowerCase('tr')}`)); setText(m.word, N.planText(p)) && (m.w = 0);
    m.face.setAttribute('aria-label', `${p.time}, ${N.planText(p)}, ${N.daysText(p.days)}, ${p.on ? 'açık' : 'kapalı'}. Ok tuşlarıyla kaydır.`);
  }
  for (const [key, name] of [['quietFrom', 'Sessizlik başı'], ['quietTo', 'Sessizlik sonu']]) if (A.quiet) {
    const m = mark(key, 1, m => { m.el.classList.add('moves'); m.step = HOUR; drag(m, t => { const d = new Date(t * 1000 + 18e5).getHours(); m.hand = Math.round(t / HOUR) * HOUR; if (A[key] !== d) setA({ [key]: d }); }); m.edit = () => [h('span', { class: 'quiet', style: 'font-size:13px' }, 'Bu saatlerde uyarı gelmez.'), btn('Kapat', () => { open(null); setA({ quiet: false }); axis.focus({ preventScroll: true }); }, 'plain', 'Sessiz saatleri kapat')]; });
    m.at = m.hand ?? nextAt(hour2(A[key])); m.repeat = true; face(m, hour2(A[key]), name, `${hour2(A[key])}, ${name}. Ok tuşlarıyla kaydır.`);
  }
  for (const r of N.REMIND) { const m = mark(`r${+r.at}${r.text}`, 1); m.at = sec(r.at); face(m, hm(r.at), r.text, `${hm(r.at)}, hatırlatma: ${r.text}`); }
  for (const e of N.EVENTS) { const m = mark(`e${+e.from}`, 1); m.at = sec(e.from); m.end = sec(e.to); face(m, small ? hm(e.from) : `${hm(e.from)}\u2013${hm(e.to)}`, e.text, `${hm(e.from)} ile ${hm(e.to)} arası, takvim: ${e.text}`); }
  for (const t of N.TIMERS) { const m = mark(`t${t.id}`, 1, m => { m.edit = () => [btn('Zamanlayıcıyı iptal et', () => { open(null); N.TIMERS.splice(N.TIMERS.indexOf(t), 1); N.emit('timer'); axis.focus({ preventScroll: true }); }, 'plain')]; }); m.at = sec(t.at); m.count = true; const what = t.does.replace(/^./, c => c.toLocaleUpperCase('tr')); face(m, left(m.at - T()), what); }
  for (const d of N.DIARY) { const m = mark(`d${+d.at}${d.said}`, -1, m => { m.face.tabIndex = -1; }); m.at = sec(d.at); face(m, hm(d.at), d.said, `${hm(d.at)}, ${d.heard}: ${d.said}`); m.face.title = d.heard ? `"${d.heard}"` : ''; }
  for (const [k, m] of marks) if (!m.seen) { if (m.held) continue; m.el.remove(); marks.delete(k); if (opened === m) opened = null; }
  dirty = true;
}
for (const n of ['assistant', 'timer', 'diary']) on(n, refresh);
function open(m) {
  if (opened) { $('.edit', opened.el)?.remove(); opened.el.classList.remove('open'); opened.w = 0; opened.face.setAttribute('aria-expanded', 'false'); }
  opened = m && m !== opened && m.edit ? m : null;
  if (opened) { m.el.append(h('div', { class: 'edit' }, m.edit())); m.el.classList.add('open'); m.w = 0; m.face.setAttribute('aria-expanded', 'true'); if (!calm()) $('.edit', m.el).animate([{ clipPath: 'inset(0 100% 0 0)' }, { clipPath: 'inset(-6px -6px -6px -6px)' }], { duration: 320, easing: 'cubic-bezier(0.16,1,0.3,1)' }); }
  dirty = true;
}
ahead.addEventListener('click', e => { const m = [...marks.values()].find(x => x.face === e.target.closest('.face')); if (!m) return; if (m.dragged) { m.dragged = false; return; } if (m.group) return zoomTo(m); open(m); });
// A heap opens by going closer to it.
function zoomTo(m) { const span = Math.max(...m.group.map(x => x.at)) - Math.min(...m.group.map(x => x.at)); mine = clamp(Math.log((W - NX) * 0.6 / Math.max(span, 60)), LOW(), HIGH()); rescale(); syncScale(); off.eps = 0.5 / px(); off.to(m.at - T() - 40 / Math.exp(mine)); dirty = true; }
function drag(m, put) {
  let from = null;
  const f = m.face;
  f.addEventListener('pointerdown', e => { if (e.button) return; from = { x: e.clientX, at: m.at }; f.setPointerCapture(e.pointerId); });
  f.addEventListener('pointermove', e => { if (!from) return; const d = e.clientX - from.x; if (!m.held && Math.abs(d) < 5) return; if (!m.held) { m.held = true; m.el.classList.add('held'); } const t = Math.max(T() + 60, from.at + d / px()); m.hand = t; put(t); m.at = m.hand; dirty = true; });
  const end = () => { if (m.held) { m.held = false; m.dragged = true; setTimeout(() => { m.dragged = false; }, 50); m.el.classList.remove('held'); m.hand = undefined; refresh(); say(m.face.getAttribute('aria-label')); } from = null; };
  f.addEventListener('pointerup', end); f.addEventListener('pointercancel', end);
  f.addEventListener('keydown', e => { const d = { ArrowLeft: -1, ArrowRight: 1 }[e.key]; if (!d) return; e.preventDefault(); e.stopPropagation(); m.hand = m.at + d * (m.step ?? 300); if (m.hand < T() + 60) m.hand += DAY; put(m.hand); m.hand = undefined; refresh(); say(m.face.getAttribute('aria-label')); });
}

function widths() { for (const m of marks.values()) if (!m.w) m.w = m.el.offsetWidth; }
// Where each stands: a lane, or in one heap with its neighbours when there are not lanes enough.
function arrange(side, lanes) {
  const list = [...marks.values()].filter(m => m.side === side && m.x > -300 && m.x < W + 300 && (side > 0 ? m.x > NX - 1 || m.end && xOf(m.end) > NX + 60 : m.x <= NX + 1)).sort((a, b) => side > 0 ? b.x - a.x : a.x - b.x);
  for (const m of marks.values()) if (m.side === side) { m.lane = -1; m.heap = null; }
  for (let near = 13; ; near = near * 2) {
    const heads = [];
    for (const m of list) { const head = heads.at(-1); if (head && m !== opened && head !== opened && !m.held && !head.held && Math.abs(head.x - m.x) < near) { head.heap.push(m); m.lane = -1; } else { m.heap = [m]; heads.push(m); } }
    // A heap ahead is named after what comes first.
    if (side > 0) heads.forEach((m, i) => { if (m.heap.length < 2) return; const first = m.heap.at(-1); first.heap = m.heap; if (first !== m) m.heap = null; m.lane = -1; heads[i] = first; });
    let top = 0;
    heads.forEach((m, i) => {
      m.lane = 0;
      const at = side > 0 ? Math.max(m.x, NX + 14) : m.x, w = (m.w || 150) + 14;
      for (let j = i - 1; j >= 0; j--) { const o = heads[j], ox = side > 0 ? Math.max(o.x, NX + 14) : o.x; if (side > 0 ? ox < at + w : ox > at - w) m.lane = Math.max(m.lane, o.lane + 1); }
      top = Math.max(top, m.lane);
    });
    if (top < lanes || near > 900) return heads;
  }
}

/* The drawing: numerals, band, sleeves, stems. Everything on it is a function of time and scale. */
const LEVELS = [DAY, 12 * HOUR, 6 * HOUR, 3 * HOUR, HOUR, 1800, 600, 300, 60, 30, 10, 5, 1, 0.1];
let ink = {};
function inks() { ink = Object.fromEntries(['window', 'line', 'text', 'quiet', 'edge', 'hover'].map(n => [n, N.token(`--${n}`)])); dirty = true; }
on('theme', () => { inks(); });
const zone = () => new Date(T() * 1000).getTimezoneOffset() * 60;
const two = v => String(v).padStart(2, '0');
function cells(g, from, to, dt, X, f) { for (let i = Math.floor(from / dt); i * dt < to; i++) f(i * dt, X(i * dt), i); }
function hatch(g, x, y, w, hh, color, gap = 8) {
  g.save(); g.beginPath(); g.rect(x, y, w, hh); g.clip(); g.strokeStyle = color; g.lineWidth = 1; g.beginPath();
  for (let a = Math.floor((x - hh) / gap) * gap; a < x + w; a += gap) { g.moveTo(a, y + hh); g.lineTo(a + hh, y); } g.stroke(); g.restore();
}
function paint() {
  const g = N.fit(paper, W, stage), p = px(), t0 = tOf(0), t1 = tOf(W), nowT = T(), nowX = xOf(nowT), X = xOf, tz = zone();
  paper.style.width = `${W}px`; paper.style.height = `${stage}px`;
  // Quiet hours: hatched behind the numerals.
  if (A.quiet && !N.approval && A.quietFrom !== A.quietTo) for (let d = -3; d < 4; d++) {
    const a = X(sec(N.today(A.quietFrom, 0, d))), b = X(sec(N.today(A.quietTo, 0, d + (A.quietTo <= A.quietFrom ? 1 : 0))));
    if (b > 0 && a < W) hatch(g, Math.max(a, -20), num, Math.min(b, W + 20) - Math.max(a, -20), numH, ink.line);
  }
  // Ticks and numerals. A moment belongs to its coarsest step, so finer ones only ever fade in between the ones that stand.
  g.textBaseline = 'alphabetic';
  LEVELS.forEach((step, li) => {
    const gap = step * p, tick = smooth(7, 16, gap); if (tick <= 0) return;
    const need = (step >= HOUR ? wide.h : wide.m) + 18, word = step < 1 ? 0 : smooth(need, need * 1.12, gap), coarser = LEVELS[li - 1];
    for (let i = Math.floor((t0 - tz - 200 / p) / step); ; i++) {
      const local = i * step, x = X(local + tz); if (x > W) break;
      if (coarser && Math.abs(local / coarser - Math.round(local / coarser)) < 1e-6) continue;
      const ahead_ = local + tz > nowT, l = Math.round(local), hh = Math.floor((l % DAY + DAY) % DAY / HOUR), mm = Math.floor((l % HOUR + HOUR) % HOUR / 60), ss = (l % 60 + 60) % 60;
      g.fillStyle = ink.edge; g.globalAlpha = tick * (word > 0 ? 1 : 0.8);
      const tall = mix(6, numH - 6, word); g.fillRect(Math.round(x), band - tall, 1, tall - 3);
      if (word > 0) {
        const text = step >= HOUR ? two(hh) : step >= 60 ? `${two(hh)}:${two(mm)}` : `:${two(ss)}`;
        g.globalAlpha = word; g.fillStyle = ahead_ ? ink.text : ink.quiet; g.font = `400 ${numF}px Geist`; g.letterSpacing = `${-0.045 * numF}px`;
        // The numeral the now line would cut steps aside; the great clock says it anyway.
        const w = step >= HOUR ? wide.h : wide.m; g.globalAlpha *= clamp(Math.max(NX - 4 - (x + 6 + w), x - NX) / 8, 0, 1);
        g.fillText(text, x + 6, band - numF * 0.16);
        if (step === DAY && word) {
          const day = new Date((local + tz) * 1000), room = LEVELS.filter(v => v >= HOUR && v * p > wide.h + 18).at(-1) * p - wide.h - 14; g.font = '500 13px Geist'; g.letterSpacing = '0px';
          const name = ['long', 'short'].map(weekday => day.toLocaleDateString('tr', { weekday })).find(n => g.measureText(n).width < room); if (name) g.fillText(name, x + 8 + wide.h, band - numF * 0.16);
        }
      }
    }
  });
  g.globalAlpha = 1;

  // The band. A cell is a power of two of seconds, between 6 and 12 px wide: closer in, each one splits.
  const dt = 2 ** Math.ceil(Math.log2(6 / p)), pitch = dt * p, wCell = pitch - Math.min(2, pitch * 0.25), coarse = smooth(4, 60, dt);
  g.save(); g.beginPath(); g.rect(0, band, W, bandH + 2); g.clip();
  const lit = (s, t, i) => { const c = N.colorAt(s.look, s.look.style < 0 ? 0.5 : dt > 4 ? N.noise(i * 7.3, 1) : 0.5, 9, t % 1e6), m = Math.max(...c, 0.001), l = s.look.style < 0 ? 1 : mix(m, 0.62 + 0.38 * m, coarse); return [N.dim(c, 1 / m), l * mix(0.22, 1, s.bright / 100)]; };
  for (let i = Math.floor(t0 / dt); i * dt < t1; i++) {
    const t = i * dt, x = X(t), end = t + dt, isPast = t < nowT;
    if (isPast) {
      const s = lookAt(Math.min(t + dt / 2, nowT)); const w = Math.min(wCell, (nowT - t) * p); if (w <= 0) continue;
      if (s?.look) { const [c, l] = lit(s, t + dt / 2, i); g.fillStyle = N.css(c, 0.35 + 0.65 * l); g.fillRect(x, band, w, Math.max(4, bandH * l)); }
      else { g.fillStyle = ink.edge; g.globalAlpha = 0.55; g.fillRect(x, band, w, 2); g.globalAlpha = 1; }
    }
    if (end > nowT && !N.approval) {
      const s = planAt(t + dt / 2), a = Math.max(x, nowX), w = x + wCell - a; if (w < 1.5) continue;
      if (s.look) { const [c, l] = lit(s, t + dt / 2, i); g.strokeStyle = N.css(c, root.dataset.theme === 'light' ? 1 : 0.85); g.lineWidth = 1; g.strokeRect(a + 0.5, band + 0.5, Math.max(0.5, w - 1), Math.max(4, bandH * l) - 1); }
      else { g.fillStyle = ink.edge; g.globalAlpha = 0.55; g.fillRect(a, band, w, 2); g.globalAlpha = 1; }
    }
  }
  // A question is a length of time on the band; holding fills the 1.2 s that are asked for, and they run into now.
  if (N.approval) {
    const end = X(N.approval.until / 1000), w = Math.max(0, end - nowX);
    hatch(g, nowX, band, w, bandH, ink.edge, 10); g.strokeStyle = ink.text; g.lineWidth = 1.5; g.strokeRect(nowX, band + 0.75, w, bandH - 1.5);
    if (hold > 0) { g.fillStyle = ink.text; g.fillRect(nowX, band, (1 - hold) * 1.2 * p, bandH); }
    else { g.fillStyle = ink.window; g.fillRect(nowX + 8, band + bandH * 0.2, Math.min(w - 10, bandH * (small ? 1.05 : 1.55)), bandH * 0.6); }
  }
  g.restore();

  // Sleeves: from far a spine as wide as the song was long, from near the sleeve with its name.
  const top = below + 8, tallS = PLAY - 12;
  const sleeve = (s, a, b, openEnd) => {
    const x = X(a), w = Math.max(1.5, (b - a) * p - (p * 200 > 6 ? 2 : 0.5)); if (x + w < 0 || x > NX && !openEnd) return;
    const song = N.SONGS[s], img = sleeves[s]; g.save(); g.beginPath(); g.roundRect(x, top, w, tallS, w > 12 ? 4 : 0); g.clip();
    if (w <= tallS) { if (img.complete) { const cut = w / tallS * 88; g.drawImage(img, (88 - cut) / 2, 0, cut, 88, x, top, w, tallS); } }
    else {
      g.fillStyle = ink.hover; g.fillRect(x, top, w, tallS); const ix = clamp(x, 0, Math.max(0, x + w - tallS)); if (img.complete) g.drawImage(img, ix, top, tallS, tallS);
      const room = Math.min(x + w, small ? W : NX) - ix - tallS - 12; if (room > 60) { g.fillStyle = ink.text; g.globalAlpha = smooth(60, 110, room); g.font = '400 13px Geist'; g.letterSpacing = '0px'; let name = song.title; while (name && g.measureText(name).width > room) name = name.slice(0, -1); g.fillText(name === song.title ? name : name.trimEnd() + '…', ix + tallS + 8, top + tallS / 2 + 4.5); }
    }
    g.restore();
  };
  g.save(); g.beginPath(); g.rect(0, below, NX, stage - below); g.clip();
  for (const s of spins) sleeve(s.song, s.from, s.to);
  if (spin) sleeve(spin.song, spin.from, nowT, true);
  g.restore();

  // Stems and the spans of the calendar.
  g.lineWidth = 1;
  for (const m of marks.values()) {
    const a = m.show; if (!(a > 0.01)) continue;
    const x = Math.round(m.px ?? m.x);
    if (m.side > 0) {
      g.globalAlpha = a; g.fillStyle = ink.edge; g.fillRect(x, m.top, 1, num - m.top); g.globalAlpha = a * 0.6; g.fillRect(x, num, 1, numH);
    } else { g.globalAlpha = a; g.fillStyle = ink.edge; g.fillRect(x - 1, band + 4, 1, m.top - band + 34); }
  }
  g.globalAlpha = 1; g.fillStyle = ink.text;
  if (!N.approval) for (const m of marks.values()) if (m.end && (m.end > nowT || m.show > 0.01)) { const from = Math.max(X(m.at), 0); g.fillRect(from, band - 3, Math.max(0, X(m.end) - from), 3); }
  // Now. Past the hour numerals it leaves them a little room.
  g.fillStyle = ink.window; g.fillRect(NX - 4, num, 9, numH);
  g.fillStyle = ink.text; g.fillRect(NX, small ? num - 8 : 56, 2, (small ? stage : H - 48) - (small ? num - 8 : 56));
  if (Math.abs(nowX - NX) > 1.5 && nowX > 0 && nowX < W) { g.fillStyle = ink.text; g.fillRect(nowX, num, 1, numH + bandH); }
}

function layout(dt) {
  widths();
  for (const m of marks.values()) m.x = xOf(m.repeat && !m.held && !m.hand ? m.at + DAY * Math.max(0, Math.ceil((tOf(NX) - m.at) / DAY)) : m.at);
  const lanesUp = small ? 2 : Math.max(2, Math.floor((num - 62) / LANE) - (opened ? 1 : 0)), lanesDown = small ? 3 : Math.max(2, Math.floor((stage - 48 - below - PLAY) / LANE));
  const up = arrange(1, lanesUp), down = arrange(-1, lanesDown), openLane = opened?.lane ?? -1;
  let moving = false;
  const shown = new Set([...up, ...down]), dimmed = N.approval;
  for (const m of marks.values()) {
    const vis = shown.has(m) && !(dimmed && m.side > 0) && !(m.repeat && sec(m.at) > 9e9);
    let y = m.side > 0 ? num - 6 - (Math.max(0, m.lane) + 1) * LANE - (openLane >= 0 && m.lane >= openLane ? 42 : 0) : PLAY + 4 + Math.max(0, m.lane) * LANE;
    if (m.lane < 0 && !m.fresh) y = m.y.target;
    if (m.fresh || m.a.value < 0.02) { if (m.origin) { const o = m.origin; m.y.jump(o.y - below); m.dx.jump(o.x - m.x); m.dx.to(0); m.origin = null; m.a.jump(1); m.y.to(y); } else m.y.jump(y); m.fresh = false; } else if (m.y.target !== y) m.y.to(y);
    m.a.to(vis ? 1 : 0);
    for (const s of [m.y, m.dx, m.a]) moving = s.step(dt) || moving;
    // Past the line a mark hands over to the other side.
    const edge = m.side > 0 ? (m.end || m.held ? 1 : smooth(NX - 6, NX + 6, m.x)) : (1 - smooth(NX - 1, NX + 8, m.x)) * smooth(-8, 6, m.x - m.w);
    const a = clamp(m.a.value, 0, 1) * edge, x = m.side > 0 ? (m.end ? Math.max(m.x, NX + 2) : m === opened ? Math.max(NX + 2, Math.min(m.x, W - m.w - 12)) : m.x) : m.x + m.dx.value;
    m.px = m.side > 0 ? x : m.x; m.top = m.side > 0 ? m.y.value : below + m.y.value;
    m.el.style.transform = `translate(${(m.side > 0 ? x + 1 : x - m.w - 1).toFixed(1)}px, ${m.y.value.toFixed(1)}px)`;
    m.el.style.opacity = a; m.el.style.visibility = a > 0.02 ? 'visible' : 'hidden';
    m.show = a;
    const more = m.heap?.length > 1 && m.side > 0 ? m.heap : null; m.group = more;
    const extra = m.heap && m.heap.length > 1 ? small ? ` +${m.heap.length - 1}` : `, ${m.heap.length - 1} kayıt daha` : ''; if ((m.more ?? '') !== extra) { m.more = extra; m.t.querySelector('u')?.remove(); if (extra) m.t.append(h('u', { style: 'text-decoration:none;font-family:Geist' }, extra)); m.w = 0; }
  }
  return moving;
}

/* One job draws the page; when nothing moves it draws ten times a second for the lamp, or once when all is still */
let rest = 0, shownTime = '';
function frame(dt) {
  rescale();
  const a = z.step(dt); let b = false;
  if (!gripped) { if (glide) { off.jump(clamp(off.value + glide * dt, -2 * DAY, 2 * DAY)); glide *= Math.exp(-dt * 3.4); if (Math.abs(glide) * px() < 6) glide = 0; b = true; } else b = off.step(dt); }
  const flows = px() > 0.8;
  rest += dt;
  const moving = a || b || flows && !calm() || holding || hold > 0 || lively;
  if (dirty || moving || rest > (calm() ? 1 : burning() || spin ? 0.12 : 0.5)) { rest = 0; dirty = false; lively = layout(dt); paint(); words(); }
  isleFrame(dt);
}
let lively = false;
const clockEl = $('#clock'), when = $('#when'), back = $('#back'), inside = $('#inside');
function words() {
  const o = off.value, away = Math.abs(o) * px() > 3, d = new Date((T() + o) * 1000), text = hm(d);
  if (text !== shownTime) { shownTime = text; clockEl.textContent = text; }
  const mins = Math.round(Math.abs(o) / 60), far = mins >= 60 ? `${Math.floor(mins / 60)} saat${mins % 60 ? ` ${mins % 60} dakika` : ''}` : `${mins} dakika`;
  setText(when, N.approval ? 'Kübra onayı' : away && mins ? `${far} ${o < 0 ? 'önce' : 'sonra'}, ${d.toLocaleDateString('tr', { weekday: 'long' })}` : d.toLocaleDateString('tr', { weekday: 'long', day: 'numeric', month: 'long' }).replace(/^(.*) (\S+)$/, (_, a, b) => `${b}, ${a}`));
  axis.setAttribute('aria-valuenow', Math.round(o / 60)); axis.setAttribute('aria-valuetext', away && mins ? `${text}, ${far} ${o < 0 ? 'önce' : 'sonra'}` : `Şimdi, ${text}`);
  const show = away && Math.abs(o) * px() > 24; if (back.hidden === show) back.hidden = !show;
  if (show) { const x = clamp(xOf(T()) - back.offsetWidth / 2, 12, W - back.offsetWidth - 12); back.style.transform = `translateX(${x}px)`; }
  if (N.approval) { inside.hidden = false; inside.style.opacity = hold > 0 ? 0 : 1; setText(inside, `${N.approval.left} sn`); } else inside.hidden = true;
  for (const m of marks.values()) if (m.count) { const s = left(m.at - T()); if (m.t.firstChild?.data !== s && m.t.firstChild) { m.t.firstChild.data = s; } }
}

/* Hands on the axis: drag, wheel, keys, a click ahead */
{
  let grip = null;
  axis.addEventListener('pointerdown', e => { if (e.button) return; grip = { x: e.clientX, y: e.clientY, last: e.clientX, t: e.timeStamp, v: 0, moved: false }; glide = 0; off.jump(off.value); gripped = true; axis.setPointerCapture(e.pointerId); });
  axis.addEventListener('pointermove', e => {
    ghostAt(grip?.moved ? null : e);
    if (!grip) return; const dx = e.clientX - grip.last, ms = Math.max(1, e.timeStamp - grip.t);
    if (!grip.moved && Math.abs(e.clientX - grip.x) < 5) return; if (!grip.moved) { grip.moved = true; axis.classList.add('drag'); }
    grip.v = mix(grip.v, -dx / ms * 1000 / px(), 0.4); grip.last = e.clientX; grip.t = e.timeStamp; if (!N.approval) moveBy(-dx / px());
  });
  const drop = e => { if (!grip) return; const g = grip; grip = null; gripped = false; axis.classList.remove('drag'); if (g.moved) glide = calm() || e.timeStamp - g.t > 80 || N.approval ? 0 : g.v; else if (e.type === 'pointerup') tap(e); dirty = true; };
  axis.addEventListener('pointerup', drop); axis.addEventListener('pointercancel', drop); axis.addEventListener('pointerleave', () => ghostAt(null));
  const ghost = $('#ghost');
  const at = e => { const step = px() * 300 > 6 ? 300 : 900; return Math.round(tOf(e.clientX) / step) * step; };
  const free = e => !N.approval && !opened && e.clientX > NX + 8 && tOf(e.clientX) > T() + 60 && (e.clientY + (small ? scrollY : 0)) > num - 20;
  function ghostAt(e) { const ok = e && e.pointerType === 'mouse' && free(e); ghost.classList.toggle('on', !!ok); if (ok) { const t = at(e), x = xOf(t); ghost.textContent = `${hm(new Date(t * 1000))}, zaman ekle`; ghost.style.transform = `translate(${Math.min(x, W - 140)}px, ${num - 24}px)`; } }
  function tap(e) { if (opened) return open(null); if (free(e)) addAt(at(e)); }
  main.addEventListener('wheel', e => {
    if (e.target.closest('#hands, footer')) return;
    if (e.ctrlKey) { e.preventDefault(); zoom(-e.deltaY * 0.006); return; }
    const d = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : small ? 0 : e.deltaY; if (!d || N.approval) return; e.preventDefault(); glide = 0; moveBy(d / px());
  }, { passive: false });
  addEventListener('keydown', e => {
    if (e.key === 'Escape') { if (opened) { const f = opened.face; open(null); f.focus(); } else if (one) { const b = $(`#${one} .open`); unfold(null); b.focus(); } else home(); return; }
    if (e.target.matches('input, textarea') || e.target.closest('.pick, [role=radiogroup]') || e.altKey || e.metaKey) return;
    if (e.key === '+' || e.key === '=') { e.preventDefault(); zoom(0.7); } else if (e.key === '-') { e.preventDefault(); zoom(-0.7); }
    else if ((e.key === 'ArrowLeft' || e.key === 'ArrowRight') && !N.approval) { e.preventDefault(); const d = e.key === 'ArrowLeft' ? -1 : 1; if (calm()) moveBy(d * 60 / px()); else glide = clamp(glide + d * 260 / px(), -2600 / px(), 2600 / px()); }
    else if (e.key === 'Home') { e.preventDefault(); home(); }
  });
}
back.addEventListener('click', () => { home(); axis.focus({ preventScroll: true }); });
function addAt(t) { $('#ghost').classList.remove('on'); const time = hm(new Date(t * 1000)); N.addPlan({ time, act: 1 }); const p = N.PLANS.find(x => x.time === time && x.id > 1e6); refresh(); const m = marks.get(`p${p.id}`); m.w = 0; open(m); m.face.focus({ preventScroll: true }); say(`${time} için zaman eklendi`); }

/* Trouble is happening now, so it stands at now; once solved it leaves for the past */
const trouble = $('#trouble');
const states = new Map(N.CHECKS.map(c => [c.id, c.state]));
function paintTrouble() {
  const list = N.troubles(), c = list[0];
  trouble.replaceChildren(...(!c ? [] : [h('span', { class: 'sign', 'data-s': c.state }, glyph(c.state)),
    h('div', { class: 'words' }, h('b', {}, c.name), list.length > 1 && h('button', { class: 'more', type: 'button', onclick: () => { side = 1; unfold('nyx'); } }, `${list.length - 1} sorun daha`), h('p', {}, c.line)),
    Object.assign(btn(c.action, () => solve(c.id), '', `${c.name}: ${c.action}`), { disabled: !!c.busy })]));
}
const solve = id => { if (id === 'folders') { side = 0; topic = 'folders'; unfold('nyx'); $('#nyx .detail input')?.focus(); } else N.act(id); };
on('check', () => {
  const box = trouble.getBoundingClientRect();
  for (const c of N.CHECKS) {
    const was = states.get(c.id); states.set(c.id, c.state);
    if (was !== 0 && was !== 3 && c.state === 0) {
      const e = N.note(c.name, `${c.name}: ${c.line}`), m = marks.get(`d${+e.at}${e.said}`); widths();
      if (m && !calm()) { m.origin = { x: box.left + Math.min(box.width, m.w + 32), y: box.top + (small ? scrollY : 0) }; m.fresh = true; }
      say(e.said);
    }
  }
  paintTrouble();
});

/* What can be done now: three rows, one of which can unfold and then has the corner to itself */
const hands = $('#hands');
let one = null, side = 0, topic = '';
const panes = {};
const bind = (el, fn, ...n) => live(el, fn, ...n);
const more = (id, text, label) => { const b = btn(text, () => unfold(one === id ? null : id), 'open', label); b.dataset.text = text; b.setAttribute('aria-expanded', 'false'); return b; };
function unfold(id) {
  const from = id && $(`#${id}`).getBoundingClientRect().top; one = id;
  hands.classList.toggle('one', !!id);
  for (const el of hands.children) {
    const on_ = el.id === id, b = $('.open', el); el.classList.toggle('on', on_); b.textContent = on_ ? 'Kapat' : b.dataset.text; b.ariaLabel = on_ ? 'Kapat' : b.title || b.dataset.text; b.setAttribute('aria-expanded', String(on_)); $('.pane', el)?.remove();
    if (on_) { const p = h('div', { class: 'pane' }, panes[id]()); el.append(p); if (!calm()) { p.animate([{ clipPath: 'inset(0 0 100% 0)' }, { clipPath: 'inset(0 0 0 0)' }], { duration: 380, easing: 'cubic-bezier(0.16,1,0.3,1)' }); const d = from - el.getBoundingClientRect().top; if (d && !small) { const s = new Spring(d, 300, 34); s.to(0); const row = $('.row', el); run(t => { const m = s.step(t); row.style.transform = m ? `translateY(${s.value}px)` : ''; return m; }); } } }
  }
  if (id && small) $(`#${id}`).scrollIntoView({ block: 'nearest', behavior: calm() ? 'auto' : 'smooth' });
}
const radios = (label, names, now_, pick, cls, dress) => { const items = names.map((n, i) => { const b = h('button', { type: 'button', role: 'radio', 'aria-label': n }, cls ? '' : n); dress?.(b, i); return b; }), el = h('div', { class: cls ?? 'set', role: 'radiogroup', 'aria-label': label }, items); N.rove(items, pick, 0); return bind(el, () => { const at = now_(); items.forEach((b, i) => { b.setAttribute('aria-checked', String(i === at)); b.tabIndex = i === Math.max(0, at) ? 0 : -1; }); }, 'lamp'); };
const level = v => { setLamp({ bright: v }); };
const ledbar = N.ledBar({ height: innerHeight > 900 && innerWidth > 720 ? 40 : 24 }); ledbar.classList.add('grow'); ledbar.input.addEventListener('input', () => N.hud('bright'));
const connect = bind(btn('Işığı bağla', N.link, 'primary'), el => { el.hidden = lamp.linked; el.textContent = lamp.linking ? 'Bağlanıyor…' : 'Işığı bağla'; }, 'lamp');
const power = bind(N.toggle({ label: 'Işık', value: true, change: v => setLamp({ power: v }) }), el => { el.set(lamp.linked && lamp.power); el.hidden = !lamp.linked; }, 'lamp');
const cap = s => s[0].toLocaleUpperCase('tr') + s.slice(1);
hands.append(h('section', { class: 'hand', id: 'light', 'aria-label': 'Işık' }, h('div', { class: 'row' },
  h('div', { class: 'what' }, h('h2', {}, 'Işık'), bind(h('p', { class: 'quiet elide' }), el => { el.textContent = el.title = cap(N.doing().replace('animasyon: ', '')); }, 'lamp')),
  ledbar, bind(h('span', { class: 'mono' }), el => { el.textContent = lamp.linked ? `%${lamp.bright}` : ''; }, 'lamp'), power, connect, more('light', 'Renk', 'Renk ve animasyon'))));
panes.light = () => {
  const hue = h('input', { class: 'hue', type: 'range', min: 0, max: 359, 'aria-label': 'Renk alanı' });
  hue.addEventListener('input', () => setLook({ style: -1, color: N.hsv(hue.value / 360, 1, 1) })); bind(hue, () => { if (lamp.look.style < 0 && document.activeElement !== hue) hue.value = Math.round(N.toHsv(lamp.look.color)[0] * 360); }, 'lamp');
  const white = N.slider({ label: 'Beyaz tonu', min: 1800, max: 6500, step: 100, value: lamp.look.kelvin || 4000, suffix: ' K', change: v => setLook({ style: -1, color: N.kelvin(v), kelvin: v }) });
  const scenes = h('section', {}, h('div', { class: 'set tight', role: 'group', 'aria-label': 'Sahneler' }, N.SCENES.map(s => h('button', { type: 'button', 'aria-label': `${s.name} sahnesini uygula`, onclick: () => N.applyScene(s) }, s.name))));
  return [h('div', { class: 'two' },
    h('div', {}, radios('Renk', N.COLORS.map(c => c.name), () => lamp.look.style < 0 ? N.COLORS.findIndex(c => c.hex === N.hex(lamp.look.color)) : -1, i => setLook({ style: -1, color: N.rgb(N.COLORS[i].hex) }), 'paint', (b, i) => { b.style.background = N.COLORS[i].hex; b.title = N.COLORS[i].name; }), hue, white, h('h3', {}, 'Sahneler'), scenes),
    h('div', {}, h('h3', {}, 'Animasyonlar'), radios('Animasyon türü', N.EFFECTS.slice(0, 12).map(e => e[0]), () => lamp.look.style, i => setLook({ style: i }))))];
};
const vol = (v = media.volume) => { setMedia({ volume: v, muted: false }); N.hud('volume'); };
hands.append(h('section', { class: 'hand', id: 'song', 'aria-label': 'Şimdi çalıyor' }, h('div', { class: 'row' }, N.cover(44),
  h('div', { class: 'what', style: 'width:var(--songw,160px)' }, bind(h('h2', { class: 'elide' }), el => { el.textContent = el.title = media.song.title; }, 'media'), bind(h('p', { class: 'quiet elide' }), el => { el.textContent = media.song.artist; }, 'media')),
  N.transport(), N.seek(), more('song', 'Sesler', 'Ses düzeyleri'))));
panes.song = () => {
  const mute = (get, flip, name) => bind(btn('', flip, 'plain'), el => { el.textContent = get() ? 'Sesi aç' : 'Sessiz'; el.ariaLabel = `${name} ${get() ? 'sesini aç' : 'sesini kapat'}`; }, 'media');
  return [h('div', { class: 'app' }, bind(N.slider({ label: 'Ses düzeyi', value: media.volume, step: 2, prefix: '%', change: vol }), el => { el.set(media.volume); el.input.disabled = media.muted; }, 'media'), mute(() => media.muted, () => { setMedia({ muted: !media.muted }); N.hud('volume'); }, 'Bilgisayarın')),
    ...media.apps.map(a => h('div', { class: 'app' }, bind(N.slider({ label: a.name, value: a.percent, step: 2, prefix: '%', change: v => { a.percent = v; N.emit('media'); } }), el => { el.set(a.percent); el.input.disabled = a.muted; }, 'media'), mute(() => a.muted, () => { a.muted = !a.muted; N.emit('media'); }, a.name)))];
};
const sign = N.crescent(48), ask_ = h('input', { class: 'field', type: 'text', placeholder: 'Ne yapayım?', 'aria-label': "Nyx'e komut", maxlength: 300, autocomplete: 'off', spellcheck: 'false' });
ask_.addEventListener('keydown', e => { if (e.key === 'Enter' && ask_.value.trim()) { N.send(ask_.value.trim()); ask_.value = ''; } });
const tries = h('div', { class: 'tries' }, ['Kübra, geçici dosyaları temizle', '20 saniye sonra müziği durdur', 'bugün ne var'].map(t => h('button', { type: 'button', onclick: () => N.send(t) }, t)));
const answer = h('p', { class: 'answer elide', role: 'status' });
hands.append(h('section', { class: 'hand', id: 'nyx', 'aria-label': 'Nyx' }, h('div', { class: 'row' }, sign, ask_, bind(btn('Dinle', N.talkOrStop), el => { const idle = nyx.mood === 'idle'; el.textContent = idle ? 'Dinle' : 'Dur'; el.ariaLabel = idle ? 'Nyx, dinle' : 'Dur'; }, 'nyx'), more('nyx', 'Asistan', 'Asistan ayarları')), tries, answer));
bind(answer, () => {
  const text = nyx.mood === 'listening' ? nyx.heard || 'Dinliyorum…' : nyx.mood === 'thinking' ? 'Düşünüyorum…' : nyx.said; answer.textContent = text; answer.hidden = !text; tries.hidden = !!text;
}, 'nyx');

/* Asistan and the self-check, both reached from Nyx */
panes.nyx = () => {
  const box = h('div'), bar = h('div', { style: 'margin-bottom:8px' });
  const draw = () => { if (bar.isConnected) bar.hidden = !!topic && !side; box.replaceChildren(...(side ? checks() : topic ? detail(N.TOPICS.find(t => t.id === topic)) : topics())); };
  const pick = N.choice({ label: 'Bölüm', options: ['Asistan', 'Sistem'], index: side, change: i => { side = i; topic = ''; draw(); } });
  const topics = () => [h('div', { class: 'topics' }, N.TOPICS.map(t => h('div', { class: 'topic' }, h('button', { class: 'name', type: 'button', onclick: () => { topic = t.id; draw(); $('.detail .btn', box).focus(); } }, h('span', {}, t.name), !t.flag && h('span', { class: 'quiet elide' }, t.value())), t.flag && N.toggle({ label: t.name, value: A[t.flag], change: v => setA({ [t.flag]: v }) }))))];
  const checks = () => { const list = N.CHECKS.slice().sort((a, b) => [2, 1, 0, 3][a.state] - [2, 1, 0, 3][b.state]); return [h('ul', { class: 'list2', 'aria-label': 'Kontrol sonuçları' }, list.map(c => h('li', { class: 'check' }, h('span', { class: 'sign', 'data-s': c.state }, glyph(c.state)), h('b', {}, c.name), h('span', { class: 'quiet' }, c.line), c.action && Object.assign(btn(c.action, () => solve(c.id), '', `${c.name}: ${c.action}`), { disabled: !!c.busy }))))]; };
  const field = (label, props) => h('input', { class: 'field', type: 'text', 'aria-label': label, autocomplete: 'off', spellcheck: 'false', ...props });
  const detail = t => {
    const kids = [h('div', { class: 'head' }, btn('Tüm konular', () => { topic = ''; draw(); $('.name', box).focus(); }), h('h3', {}, t.name))];
    if (t.flag) kids.push(N.toggle({ text: t.name, value: A[t.flag], change: v => setA({ [t.flag]: v }) }));
    if (t.pick) kids.push(N.choice({ label: t.name, options: t.options, index: A[t.pick], change: i => setA({ [t.pick]: i }) }));
    if (t.id === 'speak') kids.push(N.choice({ label: 'Ses', options: N.VOICES, index: A.voiceName, change: i => setA({ voiceName: i }) }), N.slider({ label: 'Hız', value: A.rate, min: 70, max: 150, step: 5, prefix: '%', change: v => setA({ rate: v }) }), N.slider({ label: 'Ton', value: A.pitch, min: 80, max: 125, step: 5, prefix: '%', change: v => setA({ pitch: v }) }));
    if (t.accounts) for (const [k, n] of [['agy', 'agy'], ['claude', 'Claude']]) kids.push(h('div', { class: 'line' }, h('span', { style: 'width:72px' }, n), btn(A[k] ? 'Çıkış yap' : 'Giriş yap', () => { setA({ [k]: !A[k] }); draw(); }, '', `${n} hesabı`)));
    if (t.text) { const f = field(t.label, { value: A[t.text], placeholder: t.place, class: `field ${t.mono ? 'mono' : ''}`, style: 'width:280px' }); f.addEventListener('change', () => setA({ [t.text]: f.value.trim() })); kids.push(h('label', { class: 'line' }, t.label, f)); }
    if (t.list) {
      const ins = t.labels.map((l, i) => field(l, { placeholder: t.places[i], maxlength: 200, style: `width:${i ? 240 : 160}px` })), wrong = h('p', { class: 'note', role: 'status' });
      const add = () => { const bad = N.addLine(t.list, ins.map(i => i.value.trim())); if (bad) { wrong.textContent = bad; ins[0].focus(); } else if (t.id === 'folders') { topic = ''; unfold(null); axis.focus({ preventScroll: true }); } else draw(); };
      ins.forEach(i => i.addEventListener('keydown', e => { if (e.key === 'Enter') add(); }));
      kids.push(h('div', { class: 'line' }, ins, btn('Ekle', add)), wrong, h('ul', { class: 'list' }, A[t.list].length ? A[t.list].map(r => { const [a, b] = [].concat(r); return h('li', {}, h('span', { class: 'grow elide' }, a, b && h('span', { class: 'quiet' }, `, ${b}`)), btn('Kaldır', () => { N.dropLine(t.list, r); draw(); }, 'plain', `${a}, kaldır`)); }) : h('li', { class: 'note' }, t.empty)));
    }
    kids.push(h('p', { class: 'note' }, t.note)); return [h('div', { class: 'detail' }, kids)];
  };
  const f = () => { if (box.isConnected && side) draw(); }; on('check', f);
  bar.append(pick); draw(); bar.hidden = !!topic && !side; return [bar, box];
};

/* The foot: how much of the day the window holds */
const names = Object.keys(SCALES);
const scale = N.choice({ label: 'Ölçek', options: names, index: 0, change: i => { mine = Math.log(SCALES[names[i]]()); home(); rescale(); } });
function syncScale() { let best = 0; names.forEach((n, i) => { if (Math.abs(Math.log(SCALES[n]()) - mine) < Math.abs(Math.log(SCALES[names[best]]()) - mine)) best = i; }); scale.set(best); }
$('footer').append(scale, btn('Zaman ekle', () => addAt(Math.ceil((T() + Math.max(0, off.value) + 45 * 60) / 300) * 300), 'plain'), h('div', { class: 'end' }, h('a', { href: 'index.html' }, 'Örnekler'), N.themeBtn()));

/* Kübra */
const asked = $('#ask'), sheet = h('p', { id: 'asked' });
const no = btn('İptal', () => N.deny(), ''), yes = btn('Onayla', () => {}, '');
const held = (v, down) => { hold = v; if (down !== holding) { holding = down; rescale(); } const t = v > 0 ? 'Tut…' : 'Onayla'; for (const b of [yes, yes2]) if (b.textContent !== t) b.textContent = t; dirty = true; };
asked.append(sheet, h('div', { class: 'line' }, no, yes));
on('ask', () => {
  const a = N.approval; asked.hidden = !a; holding = false; hold = 0;
  if (a) { open(null); sheet.textContent = a.text; no.focus({ preventScroll: true }); if (small) scrollTo({ top: 0, behavior: calm() ? 'auto' : 'smooth' }); if (!calm()) sheet.animate([{ clipPath: 'inset(0 100% 0 0)' }, { clipPath: 'inset(0 -4px -8px 0)' }], { duration: 700, easing: 'cubic-bezier(0.16,1,0.3,1)' }); say(`Kübra onayı. ${a.text}`); }
  else if (asked.contains(document.activeElement) || document.activeElement === document.body) axis.focus({ preventScroll: true });
  isleAim(); rescale(); dirty = true;
});

/* The island: the same axis, cut out small. Now is its middle; what passes through it depends on what goes on. */
const isle = $('#isle'), cut = h('div', { class: 'cut' }), film = h('canvas', { 'aria-hidden': true }), poke = h('button', { class: 'poke', type: 'button', 'aria-label': 'Adayı aç', 'aria-expanded': 'false', onclick: () => { spread = !spread; poke.setAttribute('aria-expanded', String(spread)); poke.ariaLabel = spread ? 'Adayı kapat' : 'Adayı aç'; isleAim(); } });
const face2 = N.crescent(24), title2 = h('span', { class: 'elide' }), spoken = h('p'), ask2 = h('p'), no2 = btn('İptal', () => N.deny()), yes2 = btn('Onayla', () => {}), hud2 = h('span');
N.holder(yes, held); N.holder(yes2, held);
const V = {
  music: h('div', { class: 'v' }), notch: h('div', { class: 'v' }),
  track: h('div', { class: 'v', style: 'width:300px' }, title2), hud: h('div', { class: 'v', style: 'width:260px' }, hud2),
  open: h('div', { class: 'v', style: 'width:300px' }, h('div', { style: 'left:64px;top:52px;display:flex;gap:4px;align-items:center' }, N.transport(), iconBtn('mic', 'Dinle', () => { spread = false; N.talk(); }))),
  voice: h('div', { class: 'v', style: 'width:300px' }, spoken), ask: h('div', { class: 'v', style: 'width:356px' }, ask2, no2, yes2),
};
face2.classList.add('face'); title2.style.cssText = 'left:12px;right:12px;top:30px;font-weight:500'; hud2.style.cssText = 'left:0;right:0;top:28px;font-weight:500'; spoken.style.cssText = 'left:16px;right:16px;top:34px;font-weight:500'; ask2.style.cssText = `left:12px;right:12px;top:${innerWidth <= 720 ? 5 : 10}px;font-weight:500`; no2.style.cssText = 'left:12px;top:40px;width:88px'; yes2.style.cssText = 'right:12px;top:40px;width:88px;touch-action:none';
cut.append(film, poke, ...Object.values(V), face2); isle.append(cut);
bind(title2, () => { title2.textContent = media.song.title; }, 'media');
let spread = false, view = 'music', level2 = 0;
const size = [new Spring(140, 420, 32), new Spring(18, 420, 32)], needle = new Spring(media.volume, 260, 30, 0.05), heard = Array(60).fill(0);
function isleAim() {
  view = spread && ['music', 'notch', 'track', 'hud'].includes(N.isle.view) ? 'open' : N.isle.view;
  const say_ = nyx.mood === 'listening' ? nyx.heard || 'Dinliyorum…' : nyx.mood === 'thinking' ? (nyx.about === 'ask' ? 'Kübra çalışıyor…' : 'Düşünüyorum…') : nyx.said; if (view === 'voice' && say_) spoken.textContent = say_;
  if (N.approval) { ask2.textContent = N.approval.text; }
  const rows = view === 'voice' ? clamp(Math.round(spoken.scrollHeight / 18), 1, 3) : 1;
  const [w, hh] = { notch: [72, 10], music: [140, 18], track: [300, 58], open: [300, 92], hud: [260, 56], voice: [300, 44 + rows * 18], ask: [356, small ? 44 : 84] }[view];
  size[0].to(w, w * hh > size[0].value * size[1].value ? 420 : 620, w * hh > size[0].value * size[1].value ? 32 : 50); size[1].to(hh, size[0].k, size[0].c);
  for (const [n, el] of Object.entries(V)) { el.classList.toggle('here', n === view); el.inert = n !== view; }
  poke.style.width = `${w}px`; poke.style.height = `${view === 'open' ? 48 : hh}px`; poke.style.marginLeft = `${-w / 2}px`; poke.style.visibility = ['voice', 'ask'].includes(view) ? 'hidden' : ''; dirty = true;
}
for (const n of ['isle', 'nyx', 'left']) on(n, isleAim);
on('hud', () => { const b = N.isle.hud === 'bright'; needle.to(b ? lamp.bright : media.muted ? 0 : media.volume); hud2.textContent = b ? `Parlaklık ${lamp.bright}` : media.muted ? 'Sessiz' : `Ses ${media.volume}`; });
let beat = 0, voiceA = 0, isleT = 0, isleRest = 0;
function isleFrame(dt) {
  const moving = [size[0].step(dt), size[1].step(dt), needle.step(dt)].some(Boolean), busy = nyx.mood !== 'idle' || view === 'voice';
  isleT += dt; sign.isConnected && sign.frame(isleT, nyx.mood === 'idle' ? 'idle' : nyx.mood, { voice: N.noise(isleT * 9, 1), jump: performance.now() / 1000 - nyx.jump });
  if (busy) { face2.frame(isleT, nyx.mood, { voice: N.noise(isleT * 9, 1) }); beat += dt; while (beat > 0.05) { beat -= 0.05; const s = nyx.mood === 'listening' ? (nyx.heard ? 0.9 : 0.25) : nyx.mood === 'speaking' ? 0.7 : 0.05; heard.push(calm() ? s * 0.5 : s * (0.25 + 0.75 * N.noise(isleT * 8, 4))); heard.shift(); } }
  isleRest += dt; if (!moving && !busy && isleRest < (calm() ? 0.5 : 0.1)) return; isleRest = 0;
  const w = size[0].value, hh = size[1].value, r = Math.min(12, hh * 0.45);
  cut.style.clipPath = `inset(0 ${(420 - w) / 2}px ${160 - hh}px ${(420 - w) / 2}px round 0 0 ${r}px ${r}px)`; face2.style.visibility = view === 'voice' ? 'visible' : 'hidden';
  const g = N.fit(film, 420, 160), C = 210, line = view === 'voice' ? 16 : view === 'notch' ? 5 : view === 'music' ? 9 : view === 'ask' ? (small ? 33 : 56) : 17, ink2 = '#EDEDED', soft = '#7A7A82';
  if (view === 'music' || view === 'track' || view === 'open') {
    // The song slides under now: gone to the left in the sleeve's colour, still to come to the right.
    const s = media.song, k = view === 'music' ? 0.9 : 1.1, a = C - media.pos * k, b = C + (s.total - media.pos) * k, tall = view === 'music' ? 6 : 10;
    g.fillStyle = s.accent; g.fillRect(a, line - tall / 2, C - a, tall); g.fillStyle = '#FFFFFF3D'; g.fillRect(C, line - tall / 2, b - C, tall);
    g.fillStyle = soft; for (let t = 0; t <= s.total; t += 30) { const x = C + (t - media.pos) * k; if (view !== 'music') g.fillRect(x, line + tall / 2 + 2, 1, 3); }
  } else if (view === 'hud') {
    for (let i = 0; i <= 100; i += 5) { const x = C + (i - needle.value) * 3, t = i % 25 ? 6 : 12; g.fillStyle = i <= needle.value ? ink2 : soft; g.fillRect(x, line - t / 2 - 1, i % 25 ? 1 : 2, t); }
  } else if (view === 'voice') {
    // Loudness is written into the past while she hears or speaks.
    g.fillStyle = ink2; for (let i = 0; i < 58; i++) { const v = heard[59 - i]; if (v === undefined) break; const x = C - 18 - i * 4 - (beat / 0.05) * 4; g.globalAlpha = 1 - i / 34 > 0 ? 1 - i / 34 : 0; g.fillRect(x, line - 1 - v * 9, 2, 2 + v * 18); } g.globalAlpha = 1;
    g.fillStyle = soft; g.fillRect(C + 18, line - 0.5, 120, 1);
  } else if (view === 'ask' && N.approval) {
    const leftS = clamp((N.approval.until - +now()) / 60000, 0, 1); g.fillStyle = hold > 0 ? '#FFFFFF3D' : ink2; g.fillRect(C, line - 5, 66 * leftS, 10); if (hold > 0) { g.fillStyle = ink2; g.fillRect(C, line - 5, 66 * (1 - hold), 10); }
    g.font = '400 13px "Geist Mono"'; g.textAlign = 'right'; g.fillStyle = '#A1A1A1'; g.fillText(`${N.approval.left} sn`, C - 14, line + 4.5); g.textAlign = 'left';
  } else { g.fillStyle = soft; g.fillRect(C - 24, line, 48, 1); }
  if (view !== 'voice') { g.fillStyle = '#FFF'; g.fillRect(C - 1, view === 'notch' ? 0 : line - (view === 'music' ? 7 : 11), 2, view === 'notch' ? 8 : view === 'music' ? 14 : 22); }
}

/* Begin */
inks(); measure(); mine = Math.log(SCALES['Gün']()); z.jump(mine); plan(); refresh(); paintTrouble(); isleAim(); size.forEach(s => s.jump(s.target)); layout(0);
addEventListener('resize', () => { const i = names.findIndex((n, j) => scale.children[j].getAttribute('aria-checked') === 'true'); measure(); mine = Math.log(SCALES[names[Math.max(0, i)]]()); z.jump(wanted()); });
document.fonts.load(`400 48px Geist`).then(() => { measure(); refresh(); });
run(frame); on('minute', () => { plan(); refresh(); });
