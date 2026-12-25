'use strict';
const { h, btn, iconBtn, glyph, setGlyph, on, media, setMedia, lamp, setLook, calm, clamp, smooth, Spring, run } = N;
const $ = (s, el = document) => el.querySelector(s);
const body = $('#body'), island = $('#island'), notch = $('#notch'), outline = $('#shape path');
const CX = 460;
const small = matchMedia('(max-width: 880px)');

/* The shapes of spring.rs: width, height, shoulder, radius */
const shapes = {
  notch: () => [120, 6, 3, 3], music: () => [100, 8, 3, 4], bar: () => [small.matches ? 356 : 400, 42, 9, 21], peek: () => [340, 34, 8, 17],
  voice: () => [280, 34 + voiceRows() * 16, 8, 17], hud: () => [220, 34, 8, 17], ask: () => [small.matches ? 358 : 420, 112, 12, 24],
  panel: () => small.matches ? [352, band ? 496 : 392, 12, 24] : [840, band ? 204 : 136, 12, 24],
};
const LEAN = { notch: [132, 9, 4, 4], music: [112, 10, 4, 5] };
// Where the cover and Nyx stand in each view: middle x from the centre, middle y, size, radius. They travel, they are not redrawn.
const coverAt = { music: () => [-38, 4, 4, 2], bar: () => [small.matches ? -155 : -177, 21, 26, 6], peek: () => [-149, 17, 22, 5], panel: () => small.matches ? [-176 + 68, 68, 88, 10] : [-352, 68, 88, 10] };
const nyxAt = { voice: () => [-115, 17, 24], panel: () => small.matches ? [0, 178, 76] : [0, 54, 76] };

let view = 'music', band = '', slow = false, girl = false;
let mood = 'idle', moodAt = 0, jumpAt = -9, time = 0, heard = 0, typed = '', task = -1;

const spring = (v, eps = 0.1) => new Spring(v, 480, 34, eps);
const shape = shapes.music().map(v => spring(v));
const cover = { p: coverAt.music().map(v => spring(v, 0.05)), a: spring(1, 0.01), face: spring(0, 0.01) };
const nyx = { p: [0, 3, 8].map(v => spring(v, 0.05)), a: spring(0, 0.01) };
const level = spring(media.volume, 0.1);
let from = shapes.music();

/* What stands in the island */
const levels = n => h('div', { class: 'levels', 'aria-hidden': true }, Array.from({ length: n }, () => h('i')));
const live = (el, fn, ...names) => { const f = () => fn(el); names.forEach(n => on(n, f)); f(); return el; };
const songName = (tag = 'span') => live(h(tag, { class: 'name elide' }), el => { el.textContent = el.title = media.song.title; }, 'media');
const songBy = () => live(h('span', { class: 'soft elide' }), el => { el.textContent = media.song.artist; }, 'media');
const clockText = () => live(h('span', { class: 'clock' }), el => { el.textContent = new Date().toLocaleTimeString('tr', { hour: '2-digit', minute: '2-digit' }); }, 'minute');

const views = {
  notch: h('div', { id: 'plain' }),
  music: h('div', { id: 'music' }, levels(3)),
  peek: h('div', { id: 'peek' }, songName(), songBy(), levels(4)),
  bar: h('div', { id: 'bar' }, h('div', { class: 'words' }, songName(), songBy()), N.seek(), N.transport(), clockText()),
  voice: h('div', { id: 'voice' }, h('p'), levels(4), h('div', { class: 'dots', 'aria-hidden': true }, h('i'), h('i'), h('i')),
    h('div', { class: 'task' }, h('span', { class: 'elide', style: 'font-weight:500' }), h('span', { class: 'soft' }, 'Esc ile durdur'), h('div', { class: 'rail', role: 'progressbar', 'aria-label': 'Ekran görevi' }, h('i')))),
  hud: h('div', { id: 'hud' }, glyph('speaker'), h('div', { class: 'rail plain' }, h('i')), h('span', { class: 'm' })),
  ask: askSheet(),
  panel: panelView(),
};
const opacity = {};
for (const [name, el] of Object.entries(views)) { el.classList.add('view'); el.inert = true; opacity[name] = 0; body.append(el); }
opacity.music = 1;
const coverEl = h('div', { id: 'cover', 'aria-hidden': true }, h('img', { alt: '' }));
const face = N.crescent(76), girlEl = h('div', { class: 'girl', hidden: true, role: 'img', 'aria-label': 'Nyx' });
const nyxEl = h('div', { id: 'nyx' }, face, girlEl);
body.append(coverEl, nyxEl);
live(coverEl, () => { $('img', coverEl).src = media.song.art; island.style.setProperty('--accent', media.song.accent); }, 'media');

function panelView() {
  const speaker = iconBtn('speaker', 'Sesi kapat', () => { setMedia({ muted: !media.muted }); });
  const vol = N.slider({ label: 'Ses düzeyi', value: media.volume, step: 2, bare: true, shown: v => `Yüzde ${v}`, change: v => { setMedia({ volume: v, muted: false }); } });
  live(vol, () => { vol.set(media.volume); setGlyph(speaker, media.muted || !media.volume ? 'muted' : 'speaker'); speaker.ariaLabel = speaker.title = media.muted ? 'Sesi aç' : 'Sesi kapat'; vol.input.style.opacity = media.muted ? 0.45 : 1; }, 'media');
  const wake = h('button', { type: 'button', 'aria-label': 'Dinle', onclick: () => talk('panel') });
  const today = new Date(), first = new Date(today); first.setDate(today.getDate() - (today.getDay() + 6) % 7);
  const week = h('div', { class: 'week' }, ['P', 'S', 'Ç', 'P', 'C', 'C', 'P'].map(d => h('span', { class: 'soft', 'aria-hidden': true }, d)),
    Array.from({ length: 7 }, (_, i) => { const d = new Date(first); d.setDate(first.getDate() + i); const now = d.toDateString() === today.toDateString(); return h('b', { class: now ? 'today' : '', 'aria-label': `${now ? 'Bugün ' : ''}${d.getDate()}` }, String(d.getDate())); }));
  const ring = n => { const t = document.createElement('template'); t.innerHTML = `<span><svg viewBox="0 0 32 32" aria-hidden="true"><circle class="t" cx="16" cy="16" r="14.5"/><circle class="v" cx="16" cy="16" r="14.5" pathLength="100" stroke-dasharray="0 100"/><text x="16" y="19.6"></text></svg><small>${n}</small></span>`; return t.content.firstChild; };
  const rings = h('button', { class: 'rings', type: 'button', 'aria-label': 'Sistem ayrıntıları', 'aria-expanded': false, onclick: () => openBand('facts') }, ['CPU', 'GPU', 'RAM'].map(ring));
  const mixer = iconBtn('mixer', 'Uygulama sesleri', () => openBand('mixer')); mixer.setAttribute('aria-pressed', 'false');
  const gear = h('a', { class: 'icon', href: 'serit.html#6', 'aria-label': 'Ayarlar', title: 'Ayarlar' }, glyph('gear'));
  const fact = n => h('div', { class: 'fact' }, h('div', {}, h('span', { class: 'soft' }, n), h('span', { class: 'm elide' })), h('div', { class: 'rail plain' }, h('i')));
  const facts = h('div', { id: 'facts', hidden: true }, ['İşlemci', 'Ekran kartı', 'Bellek', 'Disk'].map(fact));
  const apps = h('div', { id: 'mixer', hidden: true }, media.apps.map(a => {
    const mute = iconBtn('speaker', '', () => { a.muted = !a.muted; paint(); }), out = h('span', { class: 'm soft' });
    const s = N.slider({ label: `${a.name} ses düzeyi`, value: a.percent, step: 2, bare: true, shown: v => `Yüzde ${v}`, change: v => { a.percent = v; paint(); } });
    const paint = () => { setGlyph(mute, a.muted ? 'muted' : 'speaker'); mute.ariaLabel = mute.title = `${a.name} ${a.muted ? 'sesini aç' : 'sesini kapat'}`; out.textContent = a.muted ? '—' : a.percent; s.input.disabled = a.muted; };
    paint();
    return h('div', { class: 'app' }, mute, h('div', {}, h('span', { class: 'elide' }, a.name), out), s);
  }));
  return h('div', { id: 'panel' },
    h('div', { class: 'zone z-music' }, h('div', { class: 'abs title' }, songName('h2'), songBy()), N.transport(), h('div', { class: 'abs vol' }, speaker, vol), N.seek()),
    h('div', { class: 'zone z-nyx' }, wake, h('p', { class: 'elide' })),
    h('div', { class: 'zone z-day' }, clockText(), h('span', { class: 'abs date soft' }, `${today.toLocaleDateString('tr', { weekday: 'short' })}, ${today.toLocaleDateString('tr', { day: 'numeric', month: 'long' })}`), rings, week, h('div', { class: 'abs tools' }, mixer, gear)),
    h('div', { class: 'band' }, facts, apps));
}
// Sample loads; the page cannot read the computer.
const loads = { t: 0, v: [23, 41, 62, 71] };
function paintLoads() {
  loads.t += 1; const v = loads.v = [16 + 22 * N.noise(loads.t * 0.6, 1), 34 + 18 * N.noise(loads.t * 0.4, 2), 62 + 2 * N.noise(loads.t * 0.2, 3), 71].map(Math.round);
  views.panel.querySelectorAll('.rings > span').forEach((s, i) => { $('.v', s).setAttribute('stroke-dasharray', `${v[i]} 100`); $('text', s).textContent = v[i]; });
  const words = [`%${v[0]}, 4,2 GHz`, `%${v[1]}, 54 °C`, `%${v[2]}, 19,8 GB`, `%${v[3]}, 268 GB boş`];
  views.panel.querySelectorAll('.fact').forEach((f, i) => { $('.m', f).textContent = words[i]; $('i', f).style.transform = `scaleX(${v[i] / 100})`; });
}
paintLoads(); setInterval(() => { if (view === 'panel' && !document.hidden) paintLoads(); }, 1000);
let minute = -1; setInterval(() => { const m = new Date().getMinutes(); if (m !== minute) { minute = m; N.emit('minute'); } }, 1000);
function openBand(which) {
  band = band === which ? '' : which;
  if (band) { $('#facts').hidden = band !== 'facts'; $('#mixer').hidden = band !== 'mixer'; }
  $('.rings').setAttribute('aria-expanded', String(band === 'facts')); $('.tools .icon').setAttribute('aria-pressed', String(band === 'mixer'));
  aim();
}

/* The morph: one path from four sprung numbers; what is inside follows the same springs */
let shrink = 0;
function aim(target = shapes[view](), k, c) {
  clearTimeout(shrink);
  const now = shape.map(s => s.value), grows = target[0] * target[1] >= now[0] * now[1];
  const move = () => {
    from = shape.map(s => s.value);
    const [sk, sc] = k ? [k, c] : grows ? [480, 34] : [720, 54];
    shape.forEach((s, i) => s.to(target[i], sk, i < 2 ? sc : 2 * Math.sqrt(sk)));
    const put = (who, place, home) => {
      const at = place[view]?.();
      // From nowhere it comes out of the middle of the edge, or of the dot's place.
      if (at && who.a.value < 0.02) who.p.forEach((s, i) => s.jump(home[i]));
      (at ?? home).forEach((v, i) => who.p[i]?.to(v, sk, i > 1 ? 2 * Math.sqrt(sk) : sc));
      who.a.to(at ? 1 : 0, at ? 300 : 900, at ? 34 : 60);
    };
    put(cover, coverAt, [-Math.min(now[0], target[0]) / 2 + 12, 4, 4, 2]); put(nyx, nyxAt, [0, 0, 8]);
    cover.face.to(view === 'music' || !coverAt[view] ? 0 : 1, 300, 34);
    run(frame);
  };
  // The content leaves before the box shrinks.
  if (grows || calm()) move(); else shrink = setTimeout(move, slow ? 300 : 60);
  run(frame);
}
function show(name) {
  if (view !== name) {
    const had = views[view].contains(document.activeElement);
    view = name;
    for (const [n, el] of Object.entries(views)) { el.classList.toggle('here', n === name); el.inert = n !== name; }
    views[name].style.visibility = 'visible'; // or it could not take the focus yet
    if (had && name !== 'ask') notch.focus({ preventScroll: true });
    if (name !== 'panel') { band = ''; $('.rings').setAttribute('aria-expanded', 'false'); $('.tools .icon').setAttribute('aria-pressed', 'false'); }
    notch.setAttribute('aria-expanded', String(name === 'panel')); notch.ariaLabel = name === 'panel' ? 'Adayı kapat' : 'Adayı aç';
    body.classList.toggle('solid', !['notch', 'music'].includes(name));
  }
  aim();
}
const resting = () => media.off ? 'notch' : 'music';

function outlinePath([w, hgt, s, r]) {
  w = Math.max(0, w); hgt = Math.max(0, hgt); s = clamp(s, 0, hgt / 2); r = clamp(r, 0, Math.min(hgt - s, w / 2));
  const l = CX - w / 2 + 0.5, e = l + w - 1, b = hgt - 0.5, n = v => v.toFixed(2);
  return `M${n(l - s - 0.5)} 0H${n(e + s + 0.5)}Q${n(e)} 0 ${n(e)} ${n(s)}V${n(b - r)}A${n(r)} ${n(r)} 0 0 1 ${n(e - r)} ${n(b)}H${n(l + r)}A${n(r)} ${n(r)} 0 0 1 ${n(l)} ${n(b - r)}V${n(s)}Q${n(l)} 0 ${n(l - s - 0.5)} 0Z`;
}
const GIRL = { idle: [0, [1800, 70, 70, 70]], listening: [2, [220, 220, 220]], thinking: [3, [300, 300, 300]], speaking: [4, [140, 140, 180]], sleeping: [5, [520, 520, 520]], happy: [6, [130, 200, 160]] };
function frame(raw) {
  const dt = slow ? raw * 0.16 : raw; time += raw;
  let moving = false;
  for (const s of [...shape, ...cover.p, cover.a, cover.face, ...nyx.p, nyx.a, level]) moving = s.step(dt) || moving;
  const now = shape.map(s => s.value), path = outlinePath(now);
  outline.setAttribute('d', path); body.style.clipPath = `path("${path}")`;
  // `content` of island.slint: in with the growth, out in 100 ms.
  const goal = shape.map(s => s.target), i = Math.abs(goal[0] - from[0]) > Math.abs(goal[1] - from[1]) ? 0 : 1;
  const way = Math.abs(goal[i] - from[i]) < 1 ? 1 : clamp(1 - Math.abs(goal[i] - now[i]) / Math.abs(goal[i] - from[i]), 0, 1);
  for (const [name, el] of Object.entries(views)) {
    const was = opacity[name], next = name === view ? Math.max(was, smooth(0.55, 0.98, way)) : Math.max(0, was - dt / 0.1);
    if (name !== view && next > 0) moving = true;
    opacity[name] = calm() ? +(name === view) : next;
    el.style.visibility = name === view || opacity[name] > 0 ? 'visible' : 'hidden'; el.style.opacity = opacity[name];
    el.style.transform = `translate(-50%, ${((1 - opacity[name]) * -6).toFixed(2)}px)`;
  }
  const strip = band ? smooth(small.matches ? 400 : 142, small.matches ? 480 : 196, now[1]) : 0;
  $('.band').style.opacity = strip; $('.band').style.visibility = strip ? 'visible' : 'hidden';

  const [x, y, size, r] = cover.p.map(s => s.value), scale = Math.max(0.01, size / 88);
  coverEl.style.transform = `translate(${CX + x - size / 2}px, ${y - size / 2}px) scale(${scale})`;
  coverEl.style.borderRadius = `${Math.max(0, r) / scale}px`; coverEl.style.opacity = clamp(cover.a.value, 0, 1) * (media.playing || view !== 'music' ? 1 : 0.4);
  coverEl.firstChild.style.opacity = clamp(cover.face.value, 0, 1);

  const [nx, ny, ns] = nyx.p.map(s => s.value), shown = clamp(nyx.a.value, 0, 1);
  nyxEl.style.opacity = shown; nyxEl.style.visibility = shown > 0.01 ? 'visible' : 'hidden';
  const jump = time - jumpAt, voice = mood === 'speaking' ? N.noise(time * 9, 1) : 0;
  if (shown > 0.01) {
    nyxEl.style.transform = `translate(${CX + nx - ns / 2}px, ${ny - ns / 2}px) scale(${Math.max(0.01, ns / 76)})`;
    if (girl) {
      const [row, ms] = GIRL[mood] ?? GIRL.idle, total = ms.reduce((a, b) => a + b); let p = calm() ? 0 : (time - moodAt) * 1000 % total, f = 0;
      while (f < ms.length - 1 && p >= ms[f]) p -= ms[f++];
      const hop = !calm() && jump < 0.42 ? -Math.sin(jump / 0.42 * Math.PI) * 10 : 0, big = ns > 48;
      // Whole pixels: her 128 px frame in the panel, her 32 px one in the pill.
      girlEl.style.backgroundImage = `url(assets/nyx_mate_${big ? 128 : 32}.png)`; const cell = big ? 128 : 32, k = big ? 1 : 76 / 24;
      Object.assign(girlEl.style, { width: `${cell}px`, height: `${big ? 107 : 32}px`, margin: `${big ? -58 : -16}px ${-cell / 2}px`, backgroundPosition: `${-f * cell}px ${-row * cell}px`, transform: `translateY(${hop}px) scale(${k})` });
    } else { face.weight(Math.max(16, ns)); face.frame(time, mood, { voice, jump }); }
  }
  // Bars that hear: the speakers in the music views, the microphone while Nyx listens.
  const m = N.music.levels(time), loud = [m.bass, m.mid, m.high, m.bass * 0.8];
  const bars = (el, value) => [...el.children].forEach((b, j) => { b.style.transform = `scaleY(${clamp(value(j), 0.2, 1)})`; });
  if (view === 'music' || view === 'peek') bars($('.levels', views[view]), j => calm() ? 0.5 : loud[j]);
  if (view === 'voice') {
    bars($('.levels', views.voice), j => calm() ? 0.6 : heard * (0.35 + 0.65 * N.noise(time * 9, j * 3)) + 0.1);
    [...$('.dots', views.voice).children].forEach((d, j) => { const hop = calm() ? 0 : Math.max(0, Math.sin(time * 8.4 - j)); d.style.transform = `translateY(${-3 * hop}px)`; d.style.opacity = 0.5 + 0.5 * hop; });
  }
  $('.rail i', views.hud).style.transform = `scaleX(${clamp(level.value / 100, 0, 1)})`;
  const alive = !calm() && (shown > 0.01 || ((view === 'music' || view === 'peek') && media.playing));
  return moving || alive;
}

/* Words of Nyx */
function voiceRows() { const p = $('p', views.voice); return task >= 0 || !p ? 0 : clamp(Math.round(p.scrollHeight / 16) - 1, 0, 4); }
function feel(next, words = '') {
  mood = next; moodAt = time; typed = words;
  const p = $('p', views.voice); p.textContent = words; p.hidden = task >= 0;
  views.voice.classList.toggle('short', next === 'listening' || next === 'thinking');
  $('.levels', views.voice).hidden = next !== 'listening'; $('.dots', views.voice).hidden = next !== 'thinking' || task >= 0; $('.task', views.voice).hidden = task < 0;
  const line = $('.z-nyx p', views.panel);
  line.textContent = words || { idle: 'Dokun, dinleyeyim', sleeping: 'Dokun, dinleyeyim' }[next] || ''; line.style.color = next === 'listening' ? 'var(--accent)' : next === 'idle' ? '' : 'var(--ink)';
  if (view === 'voice') aim(); else run(frame);
}
feel('idle');
const say = text => { $('#live').textContent = text; };

/* Sequences: a new one cancels the one that runs */
let turn = 0, stopTask = null;
const wait = ms => new Promise(r => setTimeout(r, ms));
class Gone extends Error {}
async function play(fn) {
  const me = ++turn; stopTask = null; task = -1; clearTimeout(back);
  if (asking) endAsk();
  const step = async ms => { await wait(ms); if (me !== turn) throw new Gone(); };
  try { await fn(step); } catch (e) { if (!(e instanceof Gone)) throw e; }
}
let back = 0;
function settle(ms = 0) { clearTimeout(back); back = setTimeout(() => { if (hovering && view === 'panel') return; feel('idle'); show(resting()); mark(-1); }, ms); }
async function write(step, text) {
  if (calm()) feel('speaking', text); else for (let i = 1; i <= text.length; i++) { const keep = moodAt; feel('speaking', text.slice(0, i)); if (i > 1) moodAt = keep; await step(34); }
}
const changed = () => play(async step => {
  if (!media.playing || media.off) { setMedia({ playing: true, off: false }); show('bar'); await step(2600); } else { N.skip(1); show('peek'); say(`Çalıyor: ${media.song.title}`); await step(2300); }
  settle();
});
const talk = where => play(async step => {
  const inPanel = where === 'panel' && view === 'panel';
  jumpAt = time; heard = 0; if (!inPanel) show('voice');
  feel('listening', 'Dinliyorum…'); say('Nyx dinliyor');
  await step(500); heard = 1;
  await step(1500); heard = 0.15; feel('listening', 'ışığı mavi yap');
  await step(700); feel('thinking', 'Düşünüyorum…');
  await step(1100); setLook({ style: -1, color: N.rgb('#0A3CFF') });
  await write(step, 'Işığı mavi yaptım. Çalışan animasyonu durdurdum.'); say('Işığı mavi yaptım.');
  await step(400); feel('happy', typed); await step(1700); settle();
});
const volume = d => play(async step => {
  const keep = hovering && view === 'panel';
  setMedia({ volume: clamp(media.volume + d, 0, 100), muted: false }); level.to(media.volume, 420, 38);
  $('.m', views.hud).textContent = media.volume; $('svg path', views.hud).setAttribute('d', glyph(media.volume ? 'speaker' : 'muted').firstChild.getAttribute('d'));
  say(`Ses yüzde ${media.volume}`);
  if (!keep) { show('hud'); await step(1500); settle(); }
});
const STEPS = ['Ekran ajanı hazırlanıyor…', 'Ekrana bakıyorum…', 'Ekrana bakıyorum…', 'Ekrana bakıyorum…', 'Ekrana bakıyorum…'];
const screen = () => play(async step => {
  task = 0; show('voice'); feel('thinking');
  const words = $('.task .elide', views.voice), rail = $('.rail', views.voice);
  stopTask = () => play(async s => { feel('idle', 'Tamam durdum.'); show('voice'); say('Tamam durdum.'); await s(1500); settle(); });
  for (let i = 0; i < STEPS.length; i++) {
    task = (i + 0.4) / STEPS.length; words.textContent = STEPS[i]; rail.setAttribute('aria-valuenow', Math.round(task * 100)); rail.firstChild.style.transform = `scaleX(${task})`;
    if (!i) say('Ekran görevi başladı. Esc ile durdur.');
    await step(1300);
  }
  rail.firstChild.style.transform = 'scaleX(1)'; await step(420);
  stopTask = null; task = -1; feel('happy', 'Tamam.'); say('Tamam.'); await step(1500); settle();
});

/* Kübra asks. İptal is the default; Onayla counts only while held. */
let asking = null;
function askSheet() {
  const hold = h('button', { type: 'button', 'aria-label': 'Onayla, 1,2 saniye basılı tut' }, h('span', { class: 'fill' }), h('b', {}, 'Onayla'));
  const no = h('button', { type: 'button', onclick: () => denied('Tamam, bir şey yapmadım.') }, 'İptal');
  let held = 0, down = false;
  const pour = dt => {
    held = clamp(held + (down ? dt / 1.2 : -dt / 0.35), 0, 1);
    $('.fill', hold).style.transform = `scaleX(${held})`; $('b', hold).textContent = held > 0 ? 'Tut…' : 'Onayla';
    if (held >= 1 && down) { down = false; held = 0; $('.fill', hold).style.transform = 'scaleX(0)'; $('b', hold).textContent = 'Onayla'; approved(); return false; }
    return down || held > 0;
  };
  const press = v => { if (!v && !down) return; down = v && !!asking; run(pour); };
  hold.addEventListener('pointerdown', e => { if (e.button === 0) press(true); });
  for (const n of ['pointerup', 'pointerleave', 'pointercancel', 'blur']) hold.addEventListener(n, () => press(false));
  hold.addEventListener('contextmenu', e => e.preventDefault());
  hold.addEventListener('keydown', e => { if (e.key === ' ' || e.key === 'Enter') { e.preventDefault(); if (!e.repeat) press(true); } });
  hold.addEventListener('keyup', e => { if (e.key === ' ' || e.key === 'Enter') press(false); });
  const el = h('div', { id: 'ask', role: 'alertdialog', 'aria-labelledby': 'asker', 'aria-describedby': 'asked' }, h('h2', { id: 'asker' }, 'Kübra onayı'), h('span', { class: 'm' }), h('p', { id: 'asked' }, 'Bir günden eski geçici dosyalar silinecek.'), h('div', { class: 'two' }, no, hold));
  el.reset = () => { down = false; held = 0; $('.fill', hold).style.transform = 'scaleX(0)'; };
  el.first = no;
  return el;
}
function endAsk() { clearInterval(asking?.timer); asking = null; views.ask.reset(); }
const ask = () => play(async () => {
  let left = 60; const out = $('.m', views.ask); out.textContent = '60 sn'; views.ask.reset();
  asking = { timer: setInterval(() => { left -= 1; out.textContent = `${left} sn`; if (left <= 0) denied('Onay gelmedi; Kübra bir şey yapmadı.'); }, 1000) };
  show('ask'); views.ask.first.focus({ preventScroll: true });
});
const denied = text => play(async step => { feel('idle', text); show('voice'); say(text); await step(1900); settle(); });
const approved = () => play(async step => { feel('thinking', 'Kübra çalışıyor…'); show('voice'); say('Kübra çalışıyor'); await step(1400); feel('happy', 'Tamam.'); say('Tamam.'); await step(1500); settle(); });

/* The pointer, as hover.rs: 160 ms before it opens, 350 ms before it closes */
let hovering = false, dwell = 0, linger = 0;
const free = () => ['notch', 'music', 'bar', 'peek'].includes(view);
function enter() {
  hovering = true; clearTimeout(linger);
  if (!free()) return;
  if (LEAN[view]) aim(LEAN[view], 600, 44);
  clearTimeout(dwell); dwell = setTimeout(openPanel, 160);
}
function leave() {
  hovering = false; clearTimeout(dwell);
  if (LEAN[view]) aim();
  clearTimeout(linger); linger = setTimeout(() => { if (view === 'panel' && !hovering && !views.panel.contains(document.activeElement)) closePanel(); }, 350);
}
function openPanel() { if (free()) play(async () => { feel('idle'); show('panel'); mark(-1); }); }
function closePanel() { play(async () => { feel('idle'); show(resting()); }); }
for (const el of [notch, body]) { el.addEventListener('pointerenter', e => { if (e.pointerType === 'mouse') enter(); }); el.addEventListener('pointerleave', e => { if (e.pointerType === 'mouse') leave(); }); }
notch.addEventListener('click', e => {
  clearTimeout(dwell);
  if (view === 'panel') { if (e.detail === 0 || !hovering) closePanel(); return; }
  openPanel(); if (e.detail === 0) $('button', views.panel).focus({ preventScroll: true });
});
addEventListener('pointerdown', e => { if (view === 'panel' && !island.contains(e.target)) { document.activeElement?.blur(); closePanel(); } });

/* The stage */
const PLAYS = [['Şarkı değişti', changed], ['Nyx, ışığı mavi yap', () => talk()], ['Sesi aç', () => volume(8)], ['Sesi kıs', () => volume(-8)], ['Kübra onayı', ask], ['Ekran görevi', screen]];
const buttons = PLAYS.map(([n], i) => h('button', { class: 'btn', type: 'button', onclick: () => start(i) }, h('kbd', { 'aria-hidden': true }, String(i + 1)), n));
$('.plays').append(...buttons);
function mark(i) { buttons.forEach((b, j) => { if (i === j) b.setAttribute('aria-current', 'true'); else b.removeAttribute('aria-current'); }); }
function start(i) { mark(i); PLAYS[i][1](); }
addEventListener('keydown', e => {
  if (e.key === 'Escape') { if (asking) denied('Tamam, bir şey yapmadım.'); else if (stopTask) stopTask(); else if (view === 'panel') { closePanel(); notch.focus({ preventScroll: true }); } return; }
  if (!e.ctrlKey && !e.altKey && !e.metaKey && !e.repeat && /^[1-6]$/.test(e.key) && !e.target.matches('input:not([type=range])')) start(e.key - 1);
});
$('.set').append(h('div', { style: 'display:flex;align-items:center;gap:12px' }, 'Maskot', N.choice({ label: 'Maskot', options: ['Hilal', 'Nyx kız'], index: 0, change: i => { girl = !!i; face.style.display = girl ? 'none' : ''; girlEl.hidden = !girl; if (free()) openPanel(); run(frame); } })),
  live(N.toggle({ text: 'Müzik', value: true, change: v => { setMedia({ playing: v, off: !v }); if (free()) { if (v) play(async step => { show('bar'); await step(2600); settle(); }); else show(resting()); } } }), el => el.set(!media.off), 'media'),
  N.toggle({ text: 'Yavaş çekim', change: v => { slow = v; } }), h('div', { class: 'end' }, h('a', { href: 'index.html' }, 'Örnekler'), N.themeBtn()));
on('media', () => run(frame));
small.addEventListener('change', () => aim());

/* The lamp on the wall behind the desk */
lamp.look = { ...lamp.look, style: -1 };
const leds = new N.Leds(), wall = $('#lamp');
const glow = dt => {
  const more = leds.step(dt), w = innerWidth, n = Math.ceil(w / 12), g = N.fit(wall, w, 6);
  for (let i = 0; i < n; i++) { const x = (i + 0.5) / n, [c, l] = leds.at(x, i, Math.abs(x * 2 - 1)); g.fillStyle = N.css(c, 0.3 + 0.7 * l); g.beginPath(); g.roundRect(i * 12 + 2, 0, 8, 6, 1.5); g.fill(); }
  return more;
};
on('lamp', () => { leds.sync(); run(glow); }); addEventListener('resize', () => run(glow)); leds.sync(); run(glow);
views.music.classList.add('here'); views.music.inert = false;
$('.band').style.visibility = 'hidden';
run(frame);
