'use strict';
const { h, glyph, setGlyph, on, live, lamp, setLamp, setLook, media, setMedia, calm, clamp, Spring, run, A, setA, nyx } = N;
const $ = (s, el = document) => el.querySelector(s), $$ = (s, el = document) => [...el.querySelectorAll(s)];
const say = text => { $('#live').textContent = text; };
const upper = s => s[0].toLocaleUpperCase('tr') + s.slice(1);

/* Keys. Each control prints the key that presses it; codes are places on a Turkish Q keyboard. */
const keys = new Map();
const KBD = { BracketLeft: 'Ğ', BracketRight: 'Ü', Comma: 'Ö' };
const legend = code => KBD[code] ?? code.replace(/^(Key|Digit)/, '');
// Shift, space and Enter are drawn as on their key caps.
const SIGN = { shift: 'M10 3 L17 10 H13 V16 H7 V10 H3 Z', Space: 'M3 8 V13 H17 V8', Enter: 'M16 4 V11 H4 M8 7 L4 11 L8 15' };
const cap_ = name => { const s = glyph('play'); s.firstChild.setAttribute('d', SIGN[name]); return s; };
const bindKey = (code, el, shift = false) => { keys.set((shift ? 'S' : '') + code, el); return el; };
// A key of the surface: a word, its legend, what it does.
function key(text, code, act, { shift = false, label, cls = '', sign } = {}) {
  const el = h('button', { class: `k ${cls}`, type: 'button', 'aria-label': label ?? text, onclick: act },
    sign ? glyph(sign, true) : h('span', { class: 'elide' }, text), code && h('kbd', { class: shift ? 's' : '', 'aria-hidden': true }, shift && cap_('shift'), SIGN[code] ? cap_(code) : legend(code)));
  if (code) bindKey(code, el, shift);
  return el;
}
const head = (title, ...more) => h('div', { class: 'head' }, h('h2', {}, title), more);

/* Motor faders. The place of a cap is always a spring, so a hand can take it mid-flight and keep its speed. */
const faders = [];
function fader({ name, n, min, max, step, fine = 1, unit, get, set, off = () => false, cells, down: starts }) {
  const cap = h('div', { class: 'cap' }), canvas = h('canvas', { 'aria-hidden': true });
  const track = h('div', { class: 'fd', role: 'slider', tabindex: 0, 'aria-label': name, 'aria-orientation': 'vertical', 'aria-valuemin': min, 'aria-valuemax': max }, canvas, cap);
  const el = h('div', { class: 'ch' }, h('div', { class: 'n' }, h('kbd', { 'aria-hidden': true }, String(n)), h('span', { class: 'elide', title: name }, name)), track);
  const s = new Spring(0, 150, 20, 0.0006), mass = 1 + 0.14 * (n - 1);
  const f = { el, track, name, s, unit, get, off, grabbed: false, text: () => unit(get()) };
  let size = [0, 0], shown = '';
  const norm = v => (v - min) / (max - min), value = p => clamp(Math.round((min + p * (max - min)) / fine) * fine, min, max);
  // The motors: later channels are a little heavier, so a recall reads from left to right.
  const fly = to => { s.to(to, 105 / mass, 16.6 / Math.sqrt(mass)); run(f.paint); };
  const follow = to => { s.to(to, 1100, 62); run(f.paint); };
  f.sync = () => {
    const o = off(), v = get();
    track.setAttribute('aria-disabled', String(o)); track.setAttribute('aria-valuenow', v); track.setAttribute('aria-valuetext', o ? 'kapalı' : unit(v));
    if (!f.grabbed) { const to = clamp(norm(v), 0, 1); if (Math.abs(to - s.target) > 1e-6) (f.quick ? follow : fly)(to); }
    f.quick = false; run(f.paint);
  };
  f.paint = dt => {
    const moving = s.step(dt), [w, hh] = size;
    if (!w) return false;
    const ch = cap.offsetHeight || 28, y = (1 - s.value) * (hh - ch);
    cap.style.transform = `translateY(${y.toFixed(2)}px)`;
    const text = unit(value(clamp(s.value, 0, 1))); if (text !== shown) cap.textContent = shown = text;
    const more = cells(N.fit(canvas, w, hh), w, hh, s.value, dt, ch);
    return moving || more;
  };
  new ResizeObserver(() => { size = [track.offsetWidth, track.offsetHeight]; run(f.paint); }).observe(track);
  on('theme', () => run(f.paint));
  f.put = (v, quick = true) => { if (off() && !starts) return; f.quick = quick; set(clamp(v, min, max)); touch(f); };
  let from = 0;
  const place = y => { const r = track.getBoundingClientRect(), ch = cap.offsetHeight; return clamp(1 - (y - r.top - from - ch / 2) / (r.height - ch), 0, 1); };
  const move = e => { const p = place(e.clientY); follow(p); set(value(p)); touch(f); };
  track.addEventListener('pointerdown', e => {
    if (e.button || (off() && !starts?.())) return;
    const c = cap.getBoundingClientRect(), onCap = e.clientY >= c.top && e.clientY <= c.bottom;
    // A finger beside the cap scrolls the page; only a tap there moves the cap.
    if (e.pointerType !== 'mouse' && !onCap) return;
    from = onCap ? e.clientY - (c.top + c.height / 2) : 0; f.grabbed = true; track.setPointerCapture(e.pointerId); select(f); move(e);
  });
  track.addEventListener('pointermove', e => { if (f.grabbed) move(e); });
  const drop = () => { if (f.grabbed) { f.grabbed = false; f.sync(); } };
  track.addEventListener('pointerup', drop); track.addEventListener('pointercancel', drop); track.addEventListener('lostpointercapture', drop);
  track.addEventListener('click', e => { if (e.pointerType && e.pointerType !== 'mouse' && !cap.contains(e.target) && (!off() || starts?.())) { from = 0; const v = value(place(e.clientY)); set(v); touch(f); select(f); } });
  track.addEventListener('wheel', e => { if (off()) return; e.preventDefault(); f.put(get() + (e.deltaY < 0 ? fine : -fine) * 2); }, { passive: false });
  track.addEventListener('focus', () => select(f));
  f.nudge = (d, small) => { if (off() && !(d > 0 && starts?.())) return; f.put(get() + d * (small ? fine : step)); };
  f.end = v => f.put(v ? max : min);
  faders.push(f); bindKey(`Digit${n}`, track);
  return f;
}
let at = null;
function select(f) { if (at === f) return; at?.el.classList.remove('at'); at = f; f.el.classList.add('at'); }
let touched = null;
function touch(f) { touched = f; N.hud(f.name); drawHud(); }

/* What stands behind the caps: a column of cells, as the strip is a row of them */
const PITCH = 8;
function column(g, w, hh, cap, paint) {
  const n = Math.floor((hh + 2) / PITCH), step = (hh + 2) / n;
  for (let i = 0; i < n; i++) { const p = (i + 0.5) / n; g.beginPath(); g.roundRect(0.5, hh - (i + 1) * step + 2.5, w - 1, step - 3, 1.5); paint(p, i, n); }
}
const ink = { edge: '', line: '', text: '', hover: '' };
const readInk = () => { for (const k in ink) ink[k] = N.token('--' + k); }; readInk(); on('theme', readInk);
const empty = g => { g.strokeStyle = ink.line; g.lineWidth = 1; g.stroke(); };
// A cell of a fader: `below` the cap it is part of the level, above it barely there.
const cell = (g, below) => { g.fillStyle = below ? ink.edge : ink.hover; g.globalAlpha = below ? 0.5 : 1; g.fill(); g.globalAlpha = 1; };
const plain = (g, w, hh, v, dt, cap) => { column(g, w, hh, cap, p => { cell(g, p <= v); }); return false; };

const leds = new N.Leds(), stack = new N.Leds();
const isOn = () => lamp.linked && lamp.power;
const bright = fader({ name: 'Parlaklık', n: 1, min: 0, max: 100, step: 5, unit: v => `%${v}`, get: () => isOn() ? lamp.bright : 0,
  set: v => setLamp({ bright: Math.max(1, v), power: true }), off: () => !lamp.linked,
  cells(g, w, hh, v, dt) { const more = stack.step(dt); column(g, w, hh, 0, (p, i) => { const [c, l] = stack.at(p, i, p); if (p <= v && l > 0.004) { g.fillStyle = N.css(c, 0.3 + 0.7 * l); g.fill(); } else cell(g, false); }); return more; } });
const white = fader({ name: 'Beyaz tonu', n: 2, min: 1800, max: 6500, step: 300, fine: 100, unit: v => `${v} K`, get: () => lamp.look.kelvin || 4000,
  set: v => { if (v === lamp.look.kelvin) return; const was = lamp.look.style < 0; setLook({ style: -1, color: N.kelvin(v), kelvin: v, live: was }); }, off: () => !lamp.linked,
  // Each cell in the white that stands at its height; only the chosen one is full while the lamp shows it.
  cells(g, w, hh, v) { const lit = isOn() && lamp.look.kelvin; column(g, w, hh, 0, p => { if (lit && p <= v) { g.fillStyle = N.css(N.kelvin(1800 + p * 4700)); g.fill(); } else cell(g, p <= v); }); return false; } });
const TURNS = ['Döngü', 'Nefes', 'Gökkuşağı'].map(N.styleOf);
const turns = fader({ name: 'Tur süresi', n: 3, min: 2, max: 120, step: 4, unit: v => `${v} sn`, get: () => lamp.look.period, set: v => setLook({ period: v, live: true }), off: () => !lamp.linked || !TURNS.includes(lamp.look.style), cells: plain });

let heardAt = 0;
const meter = (share, silent) => (g, w, hh, v) => {
  const m = media.playing && !silent() ? N.music.levels(heardAt) : null, loud = m ? clamp(m.bass * 0.55 + m.mid * 0.5 + m.high * 0.15, 0, 1) : 0, top = calm() ? (m ? 0.6 : 0) * v : loud * v * share();
  column(g, w, hh, 0, p => { if (p <= v && p <= top) { g.fillStyle = ink.text; g.fill(); } else cell(g, p <= v); });
  return false;
};
const master = fader({ name: 'Ses düzeyi', n: 4, min: 0, max: 100, step: 4, unit: v => `%${v}`, get: () => media.muted ? 0 : media.volume, set: v => setMedia({ volume: v, muted: false }), cells: meter(() => media.apps[0].muted ? 0 : 0.35 + 0.6 * media.apps[0].percent / 100, () => media.muted) });
const apps = media.apps.map((a, i) => fader({ name: a.name, n: 5 + i, min: 0, max: 100, step: 4, unit: v => `%${v}`, get: () => a.muted ? 0 : a.percent, set: v => { a.percent = v; a.muted = false; N.emit('media'); }, cells: meter(() => 0.95, () => i > 0 || a.muted) }));
const rate = fader({ name: 'Hız', n: 8, min: 70, max: 150, step: 5, fine: 5, unit: v => `%${v}`, get: () => A.rate, set: v => setA({ rate: v }), off: () => !A.speak, cells: plain });
const pitch = fader({ name: 'Ton', n: 9, min: 80, max: 125, step: 5, fine: 5, unit: v => `%${v}`, get: () => A.pitch, set: v => setA({ pitch: v }), off: () => !A.speak, cells: plain });
on('lamp', () => { stack.sync(); leds.sync(); [bright, white, turns].forEach(f => f.sync()); run(drawBridge); });
on('media', () => { [master, ...apps].forEach(f => f.sync()); run(hear); });
on('assistant', () => { rate.sync(); pitch.sync(); });

/* Lamp */
const offKey = (n, name, sign, act) => {
  const el = key('', `Digit${n}`, act, { shift: true, sign, label: name }); el.firstChild.classList.remove('solid');
  return { el, sync: (text, lit, disabled) => { if ($('span', el)) $('span', el).textContent = text; else setGlyph(el, lit ? 'muted' : 'speaker'); el.setAttribute('aria-label', `${name}: ${text}`); el.title = text; el.setAttribute('aria-pressed', String(lit)); el.classList.toggle('lit', lit); el.disabled = !!disabled; } };
};
const power = offKey(1, 'Işık', null, () => setLamp({ power: !lamp.power }));
const wire = key('Işığı bağla', 'KeyB', () => lamp.linked ? N.unlink() : N.link(), { cls: 'span' });
const dot = h('i'), hue = bindKey('KeyH', h('div', { class: 'hue', tabindex: 0, role: 'slider', 'aria-label': 'Renk alanı', 'aria-valuemin': 0, 'aria-valuemax': 359 }, dot));
let hsv = N.toHsv(lamp.look.color), held = false;
const pick = (a, s, on_) => { if (!lamp.linked) return; hsv = [((a % 1) + 1) % 1, clamp(s, 0, 1), 1]; setLamp({ power: true }); setLook({ style: -1, color: N.hsv(...hsv), live: on_ }); };
const point = e => { const r = hue.getBoundingClientRect(); pick(clamp((e.clientX - r.left) / r.width, 0, 0.9999), 1 - (e.clientY - r.top) / r.height, held); held = true; };
hue.addEventListener('pointerdown', e => { hue.setPointerCapture(e.pointerId); held = lamp.look.style < 0; point(e); });
hue.addEventListener('pointermove', e => { if (hue.hasPointerCapture(e.pointerId)) point(e); });
hue.nudge = (x, y, small) => pick(hsv[0] + x * (small ? 1 : 10) / 360, hsv[1] + y * (small ? 0.01 : 0.1), true);
const placeDot = () => { dot.style.transform = `translate(${clamp(hsv[0] * hue.offsetWidth, 8, hue.offsetWidth - 8)}px, ${clamp((1 - hsv[1]) * hue.offsetHeight, 8, hue.offsetHeight - 8)}px)`; };
new ResizeObserver(placeDot).observe(hue);

const FXKEYS = ['KeyQ', 'KeyW', 'KeyE', 'KeyR', 'KeyA', 'KeyS', 'KeyD', 'KeyF', 'KeyZ', 'KeyX', 'KeyC', 'KeyV'];
const fx = FXKEYS.map((code, i) => {
  const el = key(N.EFFECTS[i][0], code, () => { if (lamp.linked) setLamp({ power: true, look: { ...lamp.look, kelvin: 0, style: i } }); });
  el.append(el.strip = h('canvas', { 'aria-hidden': true })); return el;
});
const mini = (i, t) => { const c = fx[i].strip, w = c.offsetWidth; if (!w) return; const g = N.fit(c, w, 4), n = Math.floor((w + 2) / 8), p = (w + 2) / n; for (let j = 0; j < n; j++) { const v = N.EFFECTS[i][1]((j + 0.5) / n, j * 3, t, lamp.look), m = Math.max(...v, 0.001); g.fillStyle = N.css(N.dim(v, 1 / m), 0.3 + 0.7 * m); g.fillRect(j * p, 0, p - 2, 4); } };
let fxTime = 7.3;
const playFx = dt => { const i = lamp.look.style; if (i < 0 || i > 11 || calm() || !isOn()) return false; fxTime += dt; mini(i, fxTime); };
const SCENEKEYS = ['KeyT', 'KeyY', 'KeyU', 'KeyI', 'KeyO'];
const scenes = N.SCENES.map((s, i) => key(s.name, SCENEKEYS[i], () => { if (lamp.linked) N.applyScene(s); }, { label: `${s.name} sahnesini uygula` }));
const rhythm = N.styleOf('müzik ritmi'); let before = lamp.look;
const beatKey = key('Müzik ritmi', 'KeyP', () => { if (!lamp.linked) return; if (lamp.look.style === rhythm) setLamp({ look: before }); else { before = lamp.look; setLook({ style: rhythm, palette: N.MOODS[0][1].map(N.rgb) }); } });
const state = h('p', { class: 'say elide' }), hex = h('span', { class: 'm' });
const lampBay = h('section', { class: 'bay', 'aria-label': 'Işık' },
  h('div', { class: 'up' }, head('Işık', state, hex, h('kbd', { 'aria-hidden': true }, 'H')), hue, h('div', { class: 'fx', role: 'group', 'aria-label': 'Animasyonlar' }, fx), h('div', { class: 'sc', role: 'group', 'aria-label': 'Sahneler' }, [...scenes, beatKey])),
  h('div', { class: 'low' }, h('div', { class: 'bank' }, bright.el, white.el, turns.el), h('div', { class: 'offs' }, power.el, wire)));
let sceneNow = '';
live(lampBay, () => {
  const l = lamp.look, palette = l.palette.map(N.hex).join();
  state.textContent = lamp.linked ? upper(N.doing()) : lamp.linking ? 'Bağlanıyor…' : 'Bağlı değil';
  hex.textContent = lamp.linked && l.style < 0 && !l.kelvin ? N.hex(l.color) : ''; if (hex.textContent) state.textContent = 'Renk';
  power.sync(lamp.linked && !lamp.power ? 'Aç' : 'Kapat', lamp.linked && !lamp.power, !lamp.linked);
  const w = lamp.linked ? 'Bağlantıyı kes' : lamp.linking ? 'Bağlanıyor…' : 'Işığı bağla'; $('span', wire).textContent = w; wire.setAttribute('aria-label', w); wire.classList.toggle('lit', !lamp.linked);
  fx.forEach((b, i) => { const v = isOn() && l.style === i; b.classList.toggle('lit', v); b.setAttribute('aria-pressed', String(v)); b.disabled = !lamp.linked; });
  scenes.forEach((b, i) => { const s = N.SCENES[i], v = isOn() && l.style === 0 && l.period === s.period && lamp.bright === s.bright && palette === s.colors.join(); b.classList.toggle('lit', v); b.setAttribute('aria-pressed', String(v)); b.disabled = !lamp.linked; });
  if (l.style < 0 && N.hex(N.hsv(...hsv)) !== N.hex(l.color)) hsv = N.toHsv(l.color);
  dot.hidden = l.style >= 0 || !lamp.linked; hue.setAttribute('aria-disabled', String(!lamp.linked)); hue.setAttribute('aria-valuenow', Math.round(hsv[0] * 360)); hue.setAttribute('aria-valuetext', `Ton ${Math.round(hsv[0] * 360)} derece, doygunluk yüzde ${Math.round(hsv[1] * 100)}`);
  if (palette !== sceneNow) { sceneNow = palette; fx.forEach((_, i) => mini(i, 7.3)); }
  placeDot(); run(playFx);
}, 'lamp');
new ResizeObserver(() => fx.forEach((_, i) => mini(i, 7.3))).observe(fx[0]);

/* Sound */
const cover = h('img', { alt: '' }), title = h('b'), artist = h('span', { class: 'quiet elide' });
const play = key('Duraklat', 'KeyK', () => setMedia({ playing: !media.playing }), { sign: 'pause' });
const jump = d => { N.isle.hud = null; N.skip(d); N.emit('track'); };
const bands = ['Bas', 'Orta', 'Tiz'].map(n => { const i = h('i'); const el = h('div', {}, n, h('u', {}, i)); el.bar = i; return el; });
let reaction = 0;
const reactions = N.REACTIONS.map(([n, d], i) => h('button', { class: 'k', type: 'button', title: d, onclick: () => { reaction = i; paintReactions(); } }, h('span', {}, n, h('small', {}, d))));
const paintReactions = () => reactions.forEach((b, i) => { b.classList.toggle('lit', i === reaction); b.setAttribute('aria-pressed', String(i === reaction)); }); paintReactions();
const mutes = [offKey(4, 'Ses düzeyi', 'speaker', () => setMedia({ muted: !media.muted })), ...media.apps.map((a, i) => offKey(5 + i, a.name, 'speaker', () => { a.muted = !a.muted; N.emit('media'); }))];
const soundBay = h('section', { class: 'bay', 'aria-label': 'Ses ve medya' },
  h('div', { class: 'up' }, head('Medya', h('p', { class: 'say' })), h('div', { class: 'song' }, cover, h('div', { class: 'txt' }, title, artist)), N.seek(),
    h('div', { class: 'three' }, key('Önceki parça', 'KeyJ', () => jump(-1), { sign: 'prev' }), play, key('Sonraki parça', 'KeyL', () => jump(1), { sign: 'next' })),
    h('div', { class: 'hear' }, bands)),
  h('div', { class: 'low' }, h('div', { class: 'bank' }, master.el, apps.map(f => f.el)), h('div', { class: 'offs' }, mutes.map(m => m.el))));
live(soundBay, () => {
  const s = media.song; if (cover.getAttribute('src') !== s.art) cover.src = s.art; title.textContent = title.title = s.title; artist.textContent = s.artist;
  setGlyph(play, media.playing ? 'pause' : 'play'); play.setAttribute('aria-label', media.playing ? 'Duraklat' : 'Oynat'); $('.say', soundBay).textContent = media.playing ? 'Şimdi çalıyor' : 'Duraklatıldı';
  mutes[0].sync(media.muted ? 'Aç' : 'Kapat', media.muted); media.apps.forEach((a, i) => mutes[i + 1].sync(a.muted ? 'Aç' : 'Kapat', a.muted));
}, 'media');
live(beatKey, () => { const v = isOn() && lamp.look.style === rhythm; beatKey.classList.toggle('lit', v); beatKey.setAttribute('aria-pressed', String(v)); beatKey.disabled = !lamp.linked; }, 'lamp');
const hear = dt => {
  heardAt += dt; const m = N.music.levels(heardAt);
  ['bass', 'mid', 'high'].forEach((k, i) => { bands[i].bar.style.transform = `scaleX(${calm() ? (media.playing ? 0.5 : 0) : clamp(m[k], 0, 1)})`; });
  if (tapeBars.offsetParent) [...tapeBars.children].forEach((b, i) => { b.style.transform = `scaleY(${calm() ? 0.5 : clamp([m.bass, m.mid, m.high, m.bass * 0.8][i], 0.12, 1)})`; });
  [master, apps[0]].forEach(f => run(f.paint));
  return media.playing && !calm();
};

/* Nyx */
const face = N.crescent(44), words = h('p'), log = h('ol', { class: 'log', 'aria-label': "Nyx'in yaptıkları" }), field = h('input', { class: 'field', type: 'text', 'aria-label': "Nyx'e komut", placeholder: 'Ne yapayım?', maxlength: 300, autocomplete: 'off', spellcheck: false });
const talkKey = key('Konuş', 'Space', () => N.talkOrStop()), typeKey = key('Yaz', 'Enter', () => { if (document.activeElement === field && field.value.trim()) submit(); else field.focus(); });
typeKey.addEventListener('pointerdown', e => e.preventDefault()); // the field keeps the keyboard
const noKey = h('button', { class: 'no', type: 'button', onclick: () => N.deny() }, h('span', {}, 'İptal'), h('kbd', { 'aria-hidden': true }, 'Esc'));
const push = h('span', { class: 'push' }, h('span', {}, 'Onayla'), h('small', { 'aria-hidden': true }, 'Basılı tut')), rise = h('canvas', { 'aria-hidden': true }), yesKey = h('button', { class: 'yes', type: 'button' }, rise, push);
const askers = h('div', { class: 'askers', hidden: true, role: 'alertdialog', 'aria-label': 'Kübra onayı' }, noKey, yesKey);
// Holding pushes the fader up; let go and it falls back.
const lift = v => {
  const w = yesKey.offsetWidth, hh = yesKey.offsetHeight; if (!w) return;
  push.style.transform = `translateY(${-v * (hh - 52)}px)`; push.firstChild.textContent = v > 0 ? 'Tut…' : 'Onayla'; yesKey.classList.toggle('down', v > 0);
  const top = (v * (hh - 52) + 26) / hh; column(N.fit(rise, w, hh), w, hh, 0, p => { if (p <= top && v > 0) { ctxOf(rise).fillStyle = ink.text; ctxOf(rise).fill(); } else cell(ctxOf(rise), false); });
};
const ctxOf = c => c.getContext('2d');
N.holder(yesKey, lift); new ResizeObserver(() => lift(0)).observe(yesKey);
[noKey, yesKey].forEach((b, i) => b.addEventListener('keydown', e => { if (e.key.startsWith('Arrow')) { e.preventDefault(); e.stopPropagation(); [yesKey, noKey][i].focus(); } }));
const phrases = [...A.routines.map(([p], i) => key(upper(p), ['BracketLeft', 'BracketRight'][i], () => N.send(p), { label: `${p} rutinini çalıştır` })), key('Kübra, geçici dosyaları temizle', 'Comma', () => N.ask('clean'))];
const clock = live(h('span', { class: 'big' }), el => { el.textContent = N.hm(); }, 'minute');
const nyxBay = h('section', { class: 'bay', 'aria-label': 'Nyx' },
  h('div', { class: 'up' }, h('div', { class: 'face' }, face, h('div', {}, clock, words)), log, field, h('div', { class: 'said' }, phrases)),
  h('div', { class: 'low' }, h('div', { class: 'bank' }, rate.el, pitch.el), h('div', { class: 'offs', id: 'main2' }, talkKey, typeKey), askers));
function submit() { const t = field.value.trim(); if (!t) return; field.value = ''; N.send(t); }
field.addEventListener('keydown', e => { if (e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); if (!e.repeat) { tap(typeKey); submit(); } } else if (e.key === 'Escape') { field.blur(); } });
live(log, () => log.replaceChildren(...N.DIARY.slice(-Math.max(1, Math.min(14, Math.floor((log.clientHeight + 1) / ((log.firstChild?.offsetHeight) || 20))))).map(e => h('li', { title: `${e.heard}: ${e.said}` }, h('span', { class: 'm' }, N.hm(e.at)), h('span', { class: 'elide' }, e.said, h('small', { class: 'elide' }, e.heard))))), 'diary', 'logsize');
new ResizeObserver(() => N.emit('logsize')).observe(log);
let clockNow = 0;
const animate = dt => {
  clockNow = performance.now() / 1000; const voice = nyx.mood === 'speaking' ? N.noise(clockNow * 9, 1) : 0;
  for (const f of [face, tapeFace]) if (f.getBoundingClientRect().width) f.frame(clockNow, nyx.mood, { voice, jump: clockNow - nyx.jump });
  return !calm();
};
live(nyxBay, () => {
  const t = { listening: nyx.heard || 'Dinliyorum…', thinking: nyx.heard || 'Düşünüyorum…', speaking: nyx.said, happy: nyx.said, error: nyx.said }[nyx.mood];
  words.textContent = t ?? ''; words.hidden = !t; clock.hidden = !!t;
  const busy = ['listening', 'thinking', 'speaking'].includes(nyx.mood); $('span', talkKey).textContent = busy ? 'Dur' : 'Konuş'; talkKey.setAttribute('aria-label', busy ? 'Dur' : 'Konuş'); talkKey.classList.toggle('lit', nyx.mood === 'listening');
  if (nyx.said) say(nyx.said); run(animate);
}, 'nyx');
let backTo = null;
on('ask', () => {
  const a = !!N.approval; if (a) backTo = document.activeElement;
  askers.hidden = !a; rate.el.inert = pitch.el.inert = talkKey.inert = typeKey.inert = a;
  if (a && !calm()) askers.animate([{ clipPath: 'inset(100% 0 0 0)' }, { clipPath: 'inset(0)' }], { duration: 420, easing: 'cubic-bezier(0.16,1,0.3,1)' });
  if (a) { noKey.focus({ preventScroll: true }); say(`Kübra onayı. ${N.approval.text}`); } else if (backTo?.isConnected && backTo !== document.body) backTo.focus({ preventScroll: true });
});

/* Self-check */
const verdict = h('p', { class: 'say' }), bad = h('ul', { class: 'bad' }), good = h('ul', { class: 'ok' });
let checking = false;
const again = key('Yeniden bak', 'KeyN', async () => {
  if (checking) return; checking = true; $('span', again).textContent = 'Bakılıyor…'; bad.replaceChildren(); keys.delete('KeyM');
  const rows = N.CHECKS.map(c => h('li', { class: 'wait' }, h('span', { class: 'sign', 'data-s': 3 }, glyph('idle')), c.name)); good.replaceChildren(...rows);
  for (let i = 0; i < rows.length; i++) { await new Promise(r => setTimeout(r, calm() ? 0 : 120)); const s = N.CHECKS[i].state, g = $('.sign', rows[i]); rows[i].className = ''; g.dataset.s = s; g.replaceChildren(glyph(s)); N.draw(g); }
  await new Promise(r => setTimeout(r, calm() ? 0 : 260)); checking = false; $('span', again).textContent = 'Yeniden bak'; paintCheck(); say(N.verdict());
});
const FOLDER = 'C:\\Projects';
function paintCheck() {
  if (checking) return; const wrong = N.troubles(); keys.delete('KeyM');
  bad.replaceChildren(...wrong.map((c, i) => {
    // The sample stands in for the folder window of Windows.
    const b = key(c.action, i ? '' : 'KeyM', () => c.id === 'folders' ? setA({ folders: [FOLDER] }) : N.act(c.id), { label: `${c.name}: ${c.action}` }); b.disabled = !!c.busy;
    return h('li', {}, h('span', { class: 'sign', 'data-s': c.state }, glyph(c.state)), h('p', {}, h('b', {}, c.name), h('span', {}, c.line.replace(/;.*/, ''), c.line.includes(';') ? h('span', { class: 'rest' }, c.line.replace(/^[^;]*|\.$/g, '')) : '', c.line.includes(';') ? '.' : '')), b);
  }));
  good.replaceChildren(...N.CHECKS.filter(c => !wrong.includes(c)).map(c => h('li', { title: `${N.WORDS[c.state]}. ${c.line}` }, h('span', { class: 'sign', 'data-s': c.state }, glyph(c.state)), h('span', { class: 'elide' }, c.name, h('span', { class: 'sr' }, `, ${N.WORDS[c.state]}`)), h('em', { class: 'elide' }, c.line))));
}
on('check', paintCheck);

/* Switches of Asistan, Pano, Ayarlar and Oyun, on the Shift layer of the same letters */
const SWITCHES = [['voice', 'Sesli komut'], ['speak', 'Sesli yanıt'], ['talk', 'Sohbet'], ['song', 'Şarkı tanıma'], ['cloud', 'Bulut'], ['memory', 'Hafıza'], ['log', 'Komut kaydı'], ['game', 'Oyun tepkileri'],
  ['clip', 'Pano geçmişi'], ['clipPause', 'Panoyu duraklat'], ['clipPaste', 'Seçince yapıştır'], ['boot', 'Windows ile başlat'], ['island', 'Dinamik ada'], ['warn', 'Uyarılar'], ['quiet', 'Sessiz saatler'], ['saves', 'Oyunu yedekle']];
const LABELS = { cloud: 'Bulut yardımı', saves: 'Oyun kapanınca yedekle' };
const SWKEYS = ['KeyQ', 'KeyW', 'KeyE', 'KeyR', 'KeyT', 'KeyY', 'KeyU', 'KeyI', 'KeyA', 'KeyS', 'KeyD', 'KeyF', 'KeyG', 'KeyH', 'KeyJ', 'KeyK'];
const switches = SWITCHES.map(([id, name], i) => {
  const text = h('span', { class: 'elide', title: LABELS[id] ?? name }, name);
  const el = h('button', { type: 'button', role: id === 'cloud' ? 'button' : 'switch', 'aria-label': LABELS[id] ?? name, onclick: () => { setA({ [id]: id === 'cloud' ? (A.cloud + 1) % 3 : !A[id] }); say(`${LABELS[id] ?? name}: ${id === 'cloud' ? N.CLOUDS[A.cloud] : A[id] ? 'açık' : 'kapalı'}`); } }, h('i'), text, h('kbd', { 'aria-hidden': true }, legend(SWKEYS[i])));
  live(el, () => { el.setAttribute('aria-checked', String(!!A[id])); if (id === 'cloud') { el.setAttribute('aria-label', `Bulut yardımı: ${N.CLOUDS[A.cloud]}`); text.textContent = A.cloud ? `Bulut: ${N.CLOUDS[A.cloud]}` : 'Bulut yardımı'; } }, 'assistant');
  return bindKey(SWKEYS[i], el, true);
});
const plans = h('div', { class: 'plans', role: 'group', 'aria-label': 'Zamanlama' });
live(plans, () => {
  const next = [...N.REMIND, ...N.TIMERS.map(t => ({ at: t.at, text: upper(t.does) }))].sort((a, b) => a.at - b.at)[0];
  plans.replaceChildren(...N.PLANS.slice(0, 3).map(p => h('button', { type: 'button', role: 'switch', 'aria-checked': p.on, title: `${N.planText(p)}, ${N.daysText(p.days).toLocaleLowerCase('tr')}`, 'aria-label': `${p.time} ${N.planText(p)}`, onclick: e => { const i = [...plans.children].indexOf(e.currentTarget); N.setPlan(p, { on: !p.on }); plans.children[i].focus({ preventScroll: true }); } }, h('i'), h('span', { class: 'm' }, p.time), h('span', { class: 'elide' }, N.planText(p)))),
    next && h('p', { title: `Hatırlatma: ${next.text}` }, h('span'), h('span', { class: 'm' }, N.hm(next.at)), h('span', { class: 'elide' }, next.text)));
}, 'plan', 'timer');
const checkBay = h('section', { class: 'bay', 'aria-label': 'Kontrol ve ayarlar' },
  h('div', { class: 'up' }, head('Kendini kontrol', verdict, again), bad, good),
  h('div', { class: 'low' }, head('Anahtarlar', h('p', { class: 'say' }), h('kbd', { class: 's', 'aria-hidden': true }, 'Shift ile')), h('div', { class: 'sw' }, switches), plans));
again.style.cssText = 'height:24px;margin:-4px 0'; paintCheck();

/* Only on wide screens: the last copies, the game */
const clips = h('ul', { class: 'clips' }, N.CLIPS.map(c => h('li', {}, h('span', { class: 'elide', title: c.text }, c.text.replace(/\n/g, ', '), h('small', {}, c.app)), h('span', { class: 'm' }, `${c.ago} dk`))));
const games = N.GAME.map(g => { const el = h('button', { type: 'button', role: 'switch', 'aria-checked': g.on, title: g.line, onclick: () => { g.on = !g.on; el.setAttribute('aria-checked', String(g.on)); } }, h('i'), h('span', { class: 'elide' }, g.name)); return el; });
const wideBay = h('section', { class: 'bay wide', 'aria-label': 'Pano ve oyun' },
  h('div', { class: 'up' }, head('Pano', h('p', { class: 'say elide' }, 'Son kopyalar')), clips),
  h('div', { class: 'low' }, head('Işığın tepkisi', h('p', { class: 'say elide' }, 'Müzik ritmi açıkken')), h('div', { class: 'list' }, reactions), h('div', { style: 'margin-top:auto;display:grid;gap:12px' }, head('Oyun tepkileri'), h('div', { class: 'sw', style: 'grid-template-rows:repeat(4, 28px)' }, games))));

$('main').append(lampBay, soundBay, nyxBay, checkBay, wideBay);
$('footer').append(...N.LOADS.map(([id, name, show]) => { const v = h('span', { class: 'm' }), c = h('span', { class: 'cells', 'aria-hidden': true }, Array.from({ length: 8 }, () => h('i'))); live(v, () => { v.textContent = show(N.loads[id]); [...c.children].forEach((x, i) => x.classList.toggle('f', i < Math.round(N.loads[id] / 12.5))); }, 'loads'); return h('span', { class: 'ld' }, name, c, v); }),
  h('span', { class: 'tip elide' }, 'Ok tuşları seçili sürgüyü yürütür, Shift ile ince ayar olur.'), h('span', { class: 'end' }, h('a', { href: 'index.html' }, 'Örnekler'), N.themeBtn()));

/* The bridge and its scribble strip */
const bridge = $('.bridge canvas'), tape = $('#tape'), CELL = 12;
const wideTape = () => Math.min(60, Math.floor((innerWidth - 24) / CELL / 2) * 2);
const drawBridge = dt => {
  const more = leds.step(dt), W = innerWidth, H = $('.bridge').offsetHeight - 1, g = N.fit(bridge, W, H), mid = W / 2, half = Math.ceil(mid / CELL), rows = 2, tall = (H - 12 - 4) / rows;
  for (let i = 0; i < half * 2; i++) {
    const x = mid + (i - half) * CELL, u = (x + 6) / W, far = Math.abs(u * 2 - 1), [c, l] = leds.at(clamp(u, 0, 1), i, far), level = l * N.mix(0.35, 1, leds.bright.value);
    // The upper row lights only where the light is strong, as the second lamp of a meter does.
    for (let r = 0; r < rows; r++) { const y = 6 + (rows - 1 - r) * (tall + 4), v = r ? clamp((level - 0.42) * 3, 0, 1) : clamp(level * 2.4, 0, 1); g.beginPath(); g.roundRect(x + 2.5, y + 0.5, 7, tall - 1, 1.5); empty(g); if (v > 0.02) { g.fillStyle = N.css(c, v); g.fill(); } }
  }
  return more;
};
const tapeFace = N.crescent(22), tapeWords = h('span', { class: 'elide' }), tapeBars = h('span', { class: 'bars', 'aria-hidden': true }, Array.from({ length: 4 }, () => h('i')));
const art = () => live(h('img', { alt: '' }), el => { el.src = media.song.art; }, 'media');
const hudName = h('b'), hudCells = h('span', { class: 'cells', 'aria-hidden': true }, Array.from({ length: 20 }, () => h('i'))), hudValue = h('span', { class: 'm' });
const askText = h('b', { class: 'elide' }), askLeft = h('span', { class: 'm' });
const V = {
  notch: [() => 6, h('div', { class: 'v' }, live(h('span', { class: 'm' }), el => { el.textContent = N.hm(); }, 'minute'))],
  music: [() => 6, h('div', { class: 'v' }, art(), tapeBars)],
  track: [() => 26, h('div', { class: 'v' }, art(), h('span', { class: 'two' }, live(h('b', { class: 'elide' }), el => { el.textContent = media.song.title; }, 'media'), live(h('span', { class: 'elide' }), el => { el.textContent = media.song.artist; }, 'media')))],
  hud: [() => 26, h('div', { class: 'v' }, hudName, h('span', { style: 'flex:1' }), hudCells, hudValue)],
  voice: [() => measureText(tapeWords.textContent) + 62, h('div', { class: 'v' }, tapeFace, tapeWords), true],
  ask: [() => 40, h('div', { class: 'v' }, h('span', { class: 'two', style: 'flex:1' }, h('b', {}, 'Kübra onayı'), askText), askLeft)],
};
askText.style.fontWeight = 400; askLeft.style.fontSize = '16px';
for (const [, el] of Object.values(V)) tape.append(el);
const ruler = document.createElement('canvas').getContext('2d');
const measureText = t => { ruler.font = `400 ${getComputedStyle(document.body).fontSize} Geist`; return ruler.measureText(t).width; };
const span = new Spring(6, 420, 38, 0.05);
const drawTape = dt => { const more = span.step(dt), n = clamp(Math.round(span.value / 2) * 2, 2, wideTape()), full = tape.offsetWidth; tape.style.clipPath = `inset(0 ${(full - n * CELL) / 2}px)`; return more; };
function paintTape() {
  const view = N.isle.view, [cells, el, px] = V[view];
  if (view === 'voice') tapeWords.textContent = { listening: nyx.heard || 'Dinliyorum…', thinking: nyx.heard || 'Düşünüyorum…' }[nyx.mood] ?? nyx.said;
  if (view === 'ask' && N.approval) { askText.textContent = N.approval.text; askLeft.textContent = `${N.approval.left} sn`; }
  const n = clamp(px ? Math.ceil(cells() / CELL / 2) * 2 : cells(), 6, wideTape());
  for (const [name, [, v]] of Object.entries(V)) v.classList.toggle('on', name === view);
  el.style.width = `${n * CELL}px`; span.to(n); run(drawTape); run(hear); run(animate);
}
function drawHud() { if (!touched) return; hudName.textContent = touched.name; hudValue.textContent = touched.text(); const r = +touched.track.getAttribute('aria-valuenow'), a = +touched.track.getAttribute('aria-valuemin'), b = +touched.track.getAttribute('aria-valuemax'); [...hudCells.children].forEach((x, i) => x.classList.toggle('f', i < Math.round((r - a) / (b - a) * 20))); }
for (const n of ['isle', 'nyx', 'left', 'ask', 'hud']) on(n, paintTape);

/* The keyboard */
const tap = el => { el.classList.add('down'); setTimeout(() => el.classList.remove('down'), 120); };
const pressed = new Map();
addEventListener('keydown', e => {
  if (e.key === 'Shift') document.body.classList.add('shift');
  if (N.approval || e.ctrlKey || e.altKey || e.metaKey || e.target.matches('input[type=text]')) return;
  const el = document.activeElement, arrows = { ArrowUp: [0, 1], ArrowDown: [0, -1], ArrowLeft: [-1, 0], ArrowRight: [1, 0] }[e.key];
  if (e.target.matches('input[type=range]') && (arrows || e.key === 'Home' || e.key === 'End')) return;
  if (arrows) {
    e.preventDefault();
    if (el === hue) return hue.nudge(...arrows, e.shiftKey);
    const f = at ?? bright;
    if (arrows[1]) { select(f); f.nudge(arrows[1], e.shiftKey); } else faders[(faders.indexOf(f) + arrows[0] + faders.length) % faders.length].track.focus();
    return;
  }
  const own = faders.find(f => f.track === el);
  if (own && (e.key === 'Home' || e.key === 'End')) { e.preventDefault(); return own.end(e.key === 'End'); }
  // A key reached with Tab is pressed by Space and Enter as everywhere; else they belong to Nyx.
  if ((e.code === 'Space' || e.code === 'Enter') && el.matches('button:focus-visible, a:focus-visible')) return;
  const code = e.code.replace(/^Numpad(?=\d)/, 'Digit').replace('NumpadEnter', 'Enter'), hit = keys.get((e.shiftKey ? 'S' : '') + code);
  if (!hit) return;
  e.preventDefault(); if (e.repeat) return;
  if (hit.tagName !== 'BUTTON') return hit.focus();
  hit.classList.add('down'); pressed.set(e.code, hit); if (!hit.disabled) hit.click();
});
const up = e => { if (e.key === 'Shift') document.body.classList.remove('shift'); pressed.get(e.code)?.classList.remove('down'); pressed.delete(e.code); };
addEventListener('keyup', up); addEventListener('blur', () => { document.body.classList.remove('shift'); pressed.forEach(b => b.classList.remove('down')); pressed.clear(); });

on('theme', () => run(drawBridge)); addEventListener('resize', () => { run(drawBridge); paintTape(); });
stack.sync(); leds.sync(); faders.forEach(f => f.sync()); select(bright);
span.jump(6); paintTape(); run(drawTape); run(drawBridge); run(hear); run(animate);
