'use strict';
const { h, btn, slider, toggle, choice, glyph, on, lamp, setLamp, setLook, media, setMedia, calm, clamp, mix, Spring, run, flip } = N;
const $ = (s, el = document) => el.querySelector(s);
const main = $('main');
const say = text => { $('#live').textContent = text; };
Object.assign(lamp, { linked: false });

/* The strip: one canvas over the whole window, a thin line everywhere and light falling from it on the Işık page. */
const LAMP_NAME = 'Masa ışığı';
const strip = $('#strip'), leds = new N.Leds();
const open = new Spring(0, 210, 27, 0.002), slack = new Spring(lamp.linked ? 0 : 1, 90, 19, 0.002);
let unit = {};
const HANG = 15;
function drawStrip(dt) {
  const moving = [open.step(dt), slack.step(dt)].some(Boolean);
  // The light starts only once the ends have met.
  leds.lit.to(lamp.linked && lamp.power && slack.value < 0.06 ? 1 : 0);
  const more = leds.step(dt);
  const W = innerWidth, tall = parseFloat(unit.tall), H = Math.ceil(tall + 8), e = open.value, s = Math.max(0, slack.value);
  strip.style.height = `${H}px`;
  const g = N.fit(strip, W, H), nav = unit.nav, mid = nav + (W - nav) / 2, pitch = 12, half = Math.ceil(Math.max(mid, W - mid) / pitch);
  const high = mix(4, 6, e), reach = (W - nav) / 2 / pitch;
  // Where the loose ends hang, from the last fixed LED towards the cut.
  const hang = []; let hx = 0, hy = 0;
  for (let j = 0; j < HANG; j++) { const a = s * e * 1.42 * N.smooth(0, HANG, j + 1.5); hx += pitch * Math.cos(a); hy += pitch * Math.sin(a); hang.push([hx, hy, a]); }
  for (let side = -1; side <= 1; side += 2) for (let d = 0; d < half; d++) {
    if (d < 5 * s * (1 - e)) continue;
    let x = mid + side * (d + 0.5) * pitch, y = 0, turn = 0;
    if (d < HANG && s * e > 0.001) { const [ax, ay, a] = hang[HANG - 1 - d]; x = mid + side * ((HANG + 0.5) * pitch - ax); y = ay; turn = -side * a; }
    if (x < -pitch || x > W + pitch) continue;
    const i = side < 0 ? half - 1 - d : half + d, far = Math.min(1, d / reach);
    const [c, l] = leds.at((x - nav) / (W - nav), i, far);
    g.save(); g.translate(x, y); if (turn) g.rotate(turn);
    const lit = clamp(l * 8, 0, 1) * leds.lit.value;
    if (lit < 1) {
      g.globalAlpha = 1 - lit;
      if (e > 0.4) { g.strokeStyle = unit.edge; g.lineWidth = 1; g.beginPath(); g.roundRect(-3.5, 0.5, 7, high - 1, 1.5); g.stroke(); }
      else { g.fillStyle = unit.edge; g.fillRect(-4, 0, 8, 2); }
      g.globalAlpha = 1;
    }
    if (lit > 0) {
      const power = l * mix(0.25, 1, leds.bright.value);
      g.fillStyle = N.css(c, (0.4 + 0.6 * power) * lit); g.beginPath(); g.roundRect(-4, 0, 8, high, 1.5); g.fill();
      const ray = (tall - high - 4) * e * l ** 0.65 * mix(0.18, 1, leds.bright.value);
      if (ray > 1 && x > nav) {
        const fall = g.createLinearGradient(0, high, 0, high + 3 + ray);
        fall.addColorStop(0, N.css(c, 0.92)); fall.addColorStop(0.45, N.css(c, 0.5)); fall.addColorStop(1, N.css(c, 0));
        g.fillStyle = fall; g.fillRect(-4, high + 3, 8, ray);
      }
    }
    g.restore();
  }
  return moving || more;
}
function measure() {
  const probe = h('div', { style: 'position:absolute;height:var(--strip);width:var(--nav)' });
  document.body.append(probe);
  unit = { tall: probe.offsetHeight, nav: probe.offsetWidth, edge: N.token('--edge') };
  probe.remove(); run(drawStrip);
}
on('theme', measure); addEventListener('resize', measure);
on('lamp', () => {
  leds.sync();
  if (lamp.linked) slack.to(0, 110, 20); else if (lamp.linking) slack.to(0.86, 60, 12); else slack.to(1, 70, 7);
  strip.setAttribute('aria-label', `Işık şeridi: ${status()}`);
  run(drawStrip);
});
const status = () => lamp.linked ? `${LAMP_NAME} bağlı, ${N.doing()}` : `${LAMP_NAME}: ${N.doing()}`;
let linkTimer = 0;
function link() {
  if (lamp.linked || lamp.linking) return;
  setLamp({ linking: true }); say('Işığa bağlanıyor');
  linkTimer = setTimeout(() => { setLamp({ linking: false, linked: true, power: true }); say(status()); }, 1100);
}
function unlink() { clearTimeout(linkTimer); setLamp({ linking: false, linked: false }); say(status()); }

/* Small shared parts */
function bind(name, el, fn) { const f = () => fn(el); on(name, f); f(); return el; }
const powerSwitch = text => bind('lamp', toggle({ text, label: 'Işık', value: true, change: v => setLamp({ power: v }) }), el => { el.set(lamp.linked && lamp.power); el.disabled = !lamp.linked; });
const linkBtn = cls => bind('lamp', btn('Işığı bağla', link, cls), el => {
  el.hidden = lamp.linked; el.textContent = el.ariaLabel = lamp.linking ? 'Bağlanıyor…' : 'Işığı bağla';
});
const field = (label, props = {}) => h('input', { class: 'field', type: 'text', 'aria-label': label, autocomplete: 'off', spellcheck: false, ...props });
const onEnter = (el, fn) => { el.addEventListener('keydown', e => { if (e.key === 'Enter') fn(el.value.trim()); }); return el; };
const note = text => h('p', { class: 'note' }, text);
const options = (label, list, index, change) => {
  const items = list.map(([name, detail]) => h('button', { type: 'button', role: 'radio' }, h('span', {}, name), detail && h('small', { class: 'elide', title: detail }, detail)));
  const el = h('div', { class: 'options', role: 'radiogroup', 'aria-label': label }, items);
  el.set = i => items.forEach((b, j) => { b.setAttribute('aria-checked', String(i === j)); b.tabIndex = i === j || (i < 0 && !j) ? 0 : -1; });
  N.rove(items, i => { el.set(i); change?.(i); }, index); el.set(index);
  return el;
};

/* Hub */
function hubPage() {
  const bar = N.ledBar({ height: 40 });
  const light = h('section', { class: 'now' },
    h('div', { class: 'top' },
      h('div', { class: 'grow' }, h('h2', {}, 'Işık'), bind('lamp', h('p', { class: 'quiet elide' }), el => { const d = N.doing(); el.textContent = d[0].toLocaleUpperCase('tr') + d.slice(1); })),
      bind('lamp', h('span', { class: 'value', 'aria-hidden': true }), el => { el.textContent = `%${lamp.bright}`; el.hidden = !lamp.linked; }),
      bind('lamp', powerSwitch(), el => { el.hidden = !lamp.linked; }), linkBtn()),
    bar);

  const song = h('section', { class: 'now', 'aria-label': 'Şimdi çalıyor' },
    h('div', { class: 'top' }, N.cover(56),
      h('div', { class: 'grow' }, bind('media', h('h2', { class: 'elide' }), el => { el.textContent = el.title = media.song.title; }), bind('media', h('p', { class: 'quiet elide' }), el => { el.textContent = media.song.artist; })),
      N.transport()),
    N.seek());

  const face = N.crescent(48), title = h('h2', { class: 'elide', role: 'status' }), under = h('p', { class: 'quiet' });
  const bars = h('div', { class: 'bars', hidden: true, 'aria-hidden': true }, Array.from({ length: 24 }, () => h('i')));
  let state = 'idle', since = 0, clockNow = 0, typed = '';
  const listen = btn('Dinle', () => state === 'idle' ? hear() : rest(), '', 'Nyx, dinle');
  const timers = [];
  const later = (ms, fn) => timers.push(setTimeout(fn, ms));
  function set(next, head, text) {
    state = next; since = clockNow; title.textContent = head; under.textContent = text;
    bars.hidden = next !== 'listening'; listen.textContent = listen.ariaLabel = next === 'idle' ? 'Dinle' : 'Dur';
    run(animate);
  }
  function rest() { timers.splice(0).forEach(clearTimeout); set('idle', 'Nyx', '"Nyx" de ya da kısayolu basılı tut.'); }
  function hear() {
    const off = lamp.linked && lamp.power, words = off ? 'ışığı kapat' : 'ışığı aç';
    set('listening', 'Dinliyorum…', 'Ses bu bilgisayarda tanınır.');
    later(1900, () => { under.textContent = words; });
    later(2500, () => set('thinking', 'Düşünüyorum…', words));
    later(3500, () => {
      if (!lamp.linked) return set('speaking', 'Işık bağlı değil.', words);
      setLamp({ power: !off }); set('speaking', off ? 'Işığı kapattım.' : 'Işığı açtım.', words);
    });
    later(6200, rest);
  }
  const animate = dt => {
    if (!face.isConnected || !face.offsetParent && !face.getBoundingClientRect().width) return false;
    clockNow += dt;
    face.frame(clockNow, state, { voice: N.noise(clockNow * 9, 1), jump: state === 'listening' ? clockNow - since : 9 });
    if (state === 'listening') [...bars.children].forEach((b, i) => { b.style.transform = `scaleY(${calm() ? 0.4 : 0.12 + 0.88 * N.noise(i * 0.7 + clockNow * 3, clockNow * 6) * Math.sin((i + 0.5) / 24 * Math.PI)})`; });
    return !calm();
  };
  hubPage.wake = () => run(animate);
  const nyx = h('section', { class: 'now', 'aria-label': 'Asistan' }, h('div', { class: 'top' }, h('div', { class: 'nyxbox' }, face), h('div', { class: 'grow' }, title, under), bars, h('kbd', { title: 'Basılı tut, konuş' }, 'Win+Alt+N'), listen));
  rest();

  const wrong = h('div', { class: 'wrongs' });
  const page = h('div', {}, h('h1', { class: 'sr' }, 'Hub'), wrong, light, song, nyx);
  // Trouble stands first and leaves when it is solved.
  const sync = () => flip(() => page.querySelectorAll('.now'), () => {
    wrong.replaceChildren(...N.troubles().map(c => h('div', { class: 'now', 'data-id': c.id, style: 'padding:12px 0' }, h('div', { class: 'top', style: 'min-height:32px' },
      h('span', { class: 'sign', 'data-s': c.state }, glyph(c.state)), h('b', { style: 'font-weight:600;width:88px' }, c.name), h('p', { class: 'grow' }, c.line),
      btn(c.action, () => solve(c.id), '', `${c.name}: ${c.action}`)))));
  });
  on('check', sync); sync();
  return page;
}
function solve(id) { if (id === 'folders') { go(2); openTopic('Dosya klasörleri'); } else N.act(id); }

/* Işık */
const TABS = ['Işık', 'Müzik', 'Oyun', 'Zamanlama', 'Cihaz ve ayarlar', 'Oda'];
function lightPage() {
  const tabs = TABS.map((t, i) => h('button', { type: 'button', role: 'tab', id: `tab${i}`, 'aria-controls': `pane${i}` }, t));
  const row = h('div', { class: 'tabs', role: 'tablist', 'aria-label': 'Işık sayfaları' }, tabs), place = N.mark(row, tabs, 6);
  const panes = [colorTab, musicTab, gameTab, planTab, deviceTab, roomTab].map((make, i) => h('div', { class: 'tab', role: 'tabpanel', id: `pane${i}`, 'aria-labelledby': `tab${i}` }, make()));
  const show = i => {
    tabs.forEach((b, j) => { b.setAttribute('aria-selected', String(i === j)); b.tabIndex = i === j ? 0 : -1; panes[j].hidden = i !== j; });
    place(i); tabs[i].scrollIntoView({ block: 'nearest', inline: 'nearest' }); N.emit('shown');
  };
  N.rove(tabs, show, 0);
  const bright = bind('lamp', slider({ label: 'Parlaklık', min: 1, value: lamp.bright, prefix: '%', change: v => setLamp({ bright: v }) }), el => { el.set(lamp.bright); el.input.disabled = !lamp.linked; });
  const page = h('div', {}, h('div', { class: 'hang' }, linkBtn('primary')),
    h('div', { class: 'status' }, bind('lamp', h('p', { class: 'elide' }), el => { el.textContent = status(); }), bright, powerSwitch('Işık')),
    h('div', { class: 'tabrow' }, row), panes);
  show(0);
  return page;
}

function colorTab() {
  const dot = h('i'), hue = h('div', { class: 'hue', tabindex: 0, role: 'slider', 'aria-label': 'Renk alanı', 'aria-valuemin': 0, 'aria-valuemax': 359 }, dot);
  const codes = ['HEX', 'R', 'G', 'B'].map((n, i) => field(['HEX renk kodu', 'Kırmızı, 0 ile 255 arası', 'Yeşil, 0 ile 255 arası', 'Mavi, 0 ile 255 arası'][i], { class: 'field mono', placeholder: '—', maxlength: i ? 3 : 7, inputmode: i ? 'numeric' : 'text' }));
  let at = N.toHsv(lamp.look.color), held = false;
  const pick = (a, s, live) => { at = [clamp(a, 0, 0.9999), clamp(s, 0, 1), 1]; setLook({ style: -1, color: N.hsv(...at), live }); };
  const point = e => { const r = hue.getBoundingClientRect(); pick((e.clientX - r.left) / r.width, 1 - (e.clientY - r.top) / r.height, held); held = true; };
  hue.addEventListener('pointerdown', e => { hue.setPointerCapture(e.pointerId); held = lamp.look.style < 0; point(e); });
  hue.addEventListener('pointermove', e => { if (hue.hasPointerCapture(e.pointerId)) point(e); });
  hue.addEventListener('keydown', e => {
    const d = { ArrowLeft: [-5 / 360, 0], ArrowRight: [5 / 360, 0], ArrowUp: [0, 0.05], ArrowDown: [0, -0.05] }[e.key];
    if (d) { e.preventDefault(); pick(at[0] + d[0], at[1] + d[1], lamp.look.style < 0); }
  });
  const put = () => { dot.style.transform = `translate(${clamp(at[0] * hue.offsetWidth, 8, hue.offsetWidth - 8)}px, ${clamp((1 - at[1]) * hue.offsetHeight, 8, hue.offsetHeight - 8)}px)`; };
  new ResizeObserver(put).observe(hue);
  const wrong = h('p', { class: 'note', role: 'status' });
  codes.forEach((f, i) => {
    const take = () => {
      const c = lamp.look.color.slice();
      if (!i) { const m = /^#?([0-9a-f]{6})$/i.exec(f.value.trim()); if (!m) { wrong.textContent = 'Renk kodu geçersiz. #FF8800 gibi altı haneli bir kod yaz.'; return; } setLook({ style: -1, color: N.rgb('#' + m[1]) }); }
      else { const v = +f.value; if (f.value.trim() === '' || !(v >= 0 && v <= 255)) { wrong.textContent = '0 ile 255 arasında bir sayı yaz.'; return; } c[i - 1] = v / 255; setLook({ style: -1, color: c }); }
      wrong.textContent = '';
    };
    f.addEventListener('change', take);
  });
  const white = slider({ label: 'Beyaz tonu', min: 1800, max: 6500, step: 100, value: 4000, suffix: ' K', change: v => setLook({ style: -1, color: N.kelvin(v), kelvin: v, live: lamp.look.style < 0 }) });

  const names = N.EFFECTS.slice(0, 12), minis = names.map(() => h('canvas', { 'aria-hidden': true }));
  const effects = names.map(([n], i) => h('button', { type: 'button', role: 'radio' }, n, minis[i]));
  // Every row shows its own effect; only the pointed and the running one move.
  let still = 0, pointed = -1;
  const mini = (i, t) => {
    const g = N.fit(minis[i], 68, 8);
    for (let j = 0; j < 9; j++) { const c = names[i][1](j / 8, j * 3, t, { ...lamp.look }); const m = Math.max(...c, 0.001); g.fillStyle = N.css(N.dim(c, 1 / m), 0.25 + 0.75 * m); g.beginPath(); g.roundRect(j * 7.6, 0, 5.6, 8, 1.5); g.fill(); }
  };
  const play = dt => { still += dt; const live = [...new Set([lamp.look.style, pointed])].filter(i => i >= 0 && i < 12); if (!minis[0].offsetWidth || !live.length || calm()) return false; live.forEach(i => mini(i, 7.3 + still)); };
  effects.forEach((b, i) => { b.addEventListener('pointerenter', () => { pointed = i; run(play); }); b.addEventListener('pointerleave', () => { if (pointed === i) pointed = -1; }); });
  const grid = h('div', { class: 'effects', role: 'radiogroup', 'aria-label': 'Animasyon türü' }, effects);
  N.rove(effects, i => setLook({ style: i, period: lamp.look.period }), lamp.look.style);
  const uses = ['Döngü', 'Nefes', 'Gökkuşağı'].map(N.styleOf), paints = ['Döngü', 'Nefes', 'Nabız', 'Plazma', 'Pırıltı', '4-7-8 nefes'].map(N.styleOf);
  const period = slider({ label: 'Tur süresi', min: 2, max: 120, value: 16, suffix: ' sn', change: v => setLook({ period: v }) });
  const swatches = h('div', { class: 'swatches' });
  let shownPalette = '';
  const paintSwatches = () => {
    const p = lamp.look.palette, key = p.map(N.hex).join();
    if (key === shownPalette) return; shownPalette = key;
    const set = list => setLook({ palette: list });
    if (swatches.contains(document.activeElement) && swatches.querySelectorAll('input').length === p.length) return;
    swatches.replaceChildren(h('span', { style: 'width:112px' }, 'Renkler'), ...p.map((c, i) => h('input', { type: 'color', value: N.hex(c).toLowerCase(), 'aria-label': `Palet rengi ${i + 1}`, oninput: e => set(lamp.look.palette.map((o, j) => j === i ? N.rgb(e.target.value) : o)) })),
      p.length < 8 && btn('Renk ekle', () => set([...lamp.look.palette, N.rgb('#FFFFFF')]), 'plain'), p.length > 1 && btn('Sonuncuyu sil', () => set(lamp.look.palette.slice(0, -1)), 'plain'));
    minis.forEach((_, i) => mini(i, 7.3));
  };
  const list = h('div', { class: 'cols' }), sceneName = field('Yeni sahnenin adı', { placeholder: 'Yeni sahnenin adı', maxlength: 40 });
  const save = btn('Şu anki ışığı kaydet', () => {
    const name = sceneName.value.trim(); if (!name) return;
    N.SCENES.push({ name, colors: lamp.look.style < 0 ? [N.hex(lamp.look.color)] : lamp.look.palette.map(N.hex), look: lamp.look, bright: lamp.bright });
    sceneName.value = ''; save.disabled = true; scenes(); say(`${name} sahnesi kaydedildi`);
  });
  save.disabled = true; sceneName.addEventListener('input', () => { save.disabled = !sceneName.value.trim(); });
  const scenes = () => list.replaceChildren(...N.SCENES.map(s => h('div', { class: 'item' }, h('span', { class: 'chips', 'aria-hidden': true }, s.colors.slice(0, 4).map(c => h('i', { style: `background:${c}` }))), h('span', { class: 'grow elide' }, s.name),
    btn('Uygula', () => s.look ? setLamp({ look: { ...s.look }, bright: s.bright, power: true }) : N.applyScene(s), 'plain', `${s.name} sahnesini uygula`),
    s.look && btn('Sil', () => { N.SCENES.splice(N.SCENES.indexOf(s), 1); scenes(); }, 'plain', `${s.name} sahnesini sil`))));
  scenes();
  const sync = () => {
    const l = lamp.look, solid = l.style < 0;
    if (solid && N.hex(N.hsv(...at)) !== N.hex(l.color)) at = N.toHsv(l.color);
    dot.hidden = !solid; put(); hue.setAttribute('aria-valuenow', Math.round(at[0] * 360)); hue.setAttribute('aria-valuetext', `Ton ${Math.round(at[0] * 360)} derece, doygunluk yüzde ${Math.round(at[1] * 100)}`);
    const c = l.color, texts = solid ? [N.hex(c), ...c.map(v => Math.round(v * 255))] : ['', '', '', ''];
    codes.forEach((f, i) => { if (f !== document.activeElement) f.value = texts[i]; });
    effects.forEach((b, i) => { b.setAttribute('aria-checked', String(i === l.style)); b.tabIndex = i === l.style || (l.style < 0 || l.style > 11) && !i ? 0 : -1; });
    period.hidden = !uses.includes(l.style); period.set(l.period); swatches.hidden = !paints.includes(l.style); white.set(l.kelvin || 4000);
    paintSwatches(); run(play);
  };
  on('lamp', sync); on('shown', sync); sync();
  return [h('div', { class: 'two' },
    h('div', { class: 'stack' }, h('h2', { class: 'sr' }, 'Renk'), h('div', { class: 'wide' }, hue), h('div', { class: 'codes' }, codes.map((f, i) => h('label', {}, ['HEX', 'R', 'G', 'B'][i], f))), wrong, white),
    h('div', { class: 'stack' }, h('h2', {}, 'Animasyonlar'), h('div', { class: 'wide' }, grid), swatches, period)),
  h('section', { class: 'part' }, h('h2', {}, 'Sahneler'), list, h('div', { class: 'line', style: 'margin-top:16px' }, sceneName, save))];
}

const REACTIONS = [['Müzikle yaşa', 'Bölüm, melodi ve vuruş birlikte'], ['Bas parlaklığı', 'Bas güçlendikçe renk parlar'], ['Bas vuruşu', 'Her bas vuruşunda parlar, söner'], ['Tizle renk', 'Tiz sesler rengi değiştirir'], ['Vuruşta renk', 'Her vuruşta sıradaki renge geçer'], ['Enerjiyle tur', 'Ses yükseldikçe renk hızlı döner'], ['Spektrum', 'Bas kırmızı, orta yeşil, tiz mavi']];
function musicTab() {
  const style = N.styleOf('müzik ritmi'); let before = lamp.look, mood = 0;
  const power = bind('lamp', toggle({ text: 'Müzik ritmi', change: v => { if (v) { before = lamp.look; setLook({ style, palette: N.MOODS[mood][1].map(N.rgb) }); } else setLamp({ look: { ...before } }); } }), el => el.set(lamp.look.style === style));
  const meters = ['Bas', 'Orta', 'Tiz'].map(n => { const bar = h('i'); const el = h('div', { class: 'meter' }, n, h('div', {}, bar)); el.bar = bar; return el; });
  let t = 0;
  const beat = dt => { if (!meters[0].offsetParent) return false; t += dt; const m = N.music.levels(t); ['bass', 'mid', 'high'].forEach((k, i) => { meters[i].bar.style.transform = `scaleX(${calm() ? (media.playing ? 0.5 : 0) : m[k]})`; }); return media.playing && !calm(); };
  on('shown', () => run(beat)); on('media', () => run(beat));
  return [h('div', { class: 'stack' }, power, h('div', { class: 'line' }, h('span', { style: 'width:112px' }, 'Ses kaynağı'), choice({ label: 'Ses kaynağı', options: ['Bilgisayarın sesi', 'Mikrofon'], index: 0 })),
    h('div', { class: 'wide' }, options('Işığın tepkisi', REACTIONS, 0)), slider({ label: 'Duyarlılık', value: 60, prefix: '%' }), slider({ label: 'Yumuşatma', value: 40, prefix: '%' })),
  h('section', { class: 'part two' }, h('div', { class: 'stack' }, h('h2', {}, 'Duyulan ses'), h('div', { class: 'wide' }, meters), note('Ses yalnızca bellekte işlenir, kaydedilmez.')),
    h('div', { class: 'stack' }, h('h2', {}, 'Hazır palet'), h('div', { class: 'wide' }, options('Hazır palet', N.MOODS.map(([n]) => [n]), 0, i => { mood = i; if (lamp.look.style === style) setLook({ palette: N.MOODS[i][1].map(N.rgb), style: lamp.look.style }); }))))];
}
function gameTab() {
  const rows = [['Can düşük', 'Can azaldıkça renk derinleşir', 1], ['Hasar', 'Vurulunca kısa bir parlama', 1], ['İyileşme', 'Can artınca yumuşak bir geçiş', 1], ['Bomba', 'Kurulunca hızlanan nabız (CS2)', 1], ['Raunt kazanıldı', 'Raunt sonunda kısa bir renk (CS2, Valorant)', 0], ['Ölüm', 'Işık birkaç saniye kararır', 1], ['Ekran rengi', 'Işık ekrana hâkim olan rengi izler', 0]];
  return [h('div', { class: 'stack' }, toggle({ text: 'Oyun tepkileri', value: true }), note('Ekran görüntüsü kaydedilmez ve bilgisayardan çıkmaz. Ani parlamalar saniyede en çok 3 ile sınırlıdır.')),
    h('ul', { class: 'cols', style: 'margin-top:16px' }, rows.map(([n, d, v]) => h('li', { class: 'item', style: 'min-height:56px' }, h('div', { class: 'grow' }, n, h('p', { class: 'note elide' }, d)), toggle({ label: n, value: v }))))];
}
function planTab() {
  const rows = [['07:30', 'Işığı aç', 'Hafta içi', true], ['23:45', 'Işığı kapat', 'Her gün', true]];
  const list = h('ul', {}), empty = note('Kayıtlı zaman yok. Işığı belli saatlerde açıp kapatmak için zaman ekle.');
  const time = h('input', { class: 'field mono', type: 'time', value: '22:30', 'aria-label': 'Saat' }), what = choice({ label: 'Yapılacak', options: ['Işığı aç', 'Işığı kapat'], index: 1, change: i => { act = i; } });
  let act = 1;
  const paint = () => {
    rows.sort((a, b) => a[0].localeCompare(b[0])); empty.hidden = rows.length > 0;
    list.replaceChildren(...rows.map(r => h('li', { class: 'item' }, h('span', { class: 'mono', style: 'font-size:20px;width:80px' }, r[0]), h('span', { class: 'grow' }, r[1], h('span', { class: 'quiet' }, `, ${r[2].toLocaleLowerCase('tr')}`)), btn('Sil', () => { rows.splice(rows.indexOf(r), 1); paint(); }, 'plain', `${r[0]} kaydını sil`), toggle({ label: `${r[0]} kaydı`, value: r[3], change: v => { r[3] = v; } }))));
  };
  paint();
  return [list, empty, h('div', { class: 'line', style: 'margin-top:24px' }, time, what, btn('Zaman ekle', () => { if (time.value) { rows.push([time.value, ['Işığı aç', 'Işığı kapat'][act], 'Her gün', true]); paint(); } }))];
}
function deviceTab() {
  const b = bind('lamp', btn('', () => lamp.linked ? unlink() : link()), el => { el.textContent = el.ariaLabel = lamp.linked ? 'Bağlantıyı kes' : lamp.linking ? 'Bağlanıyor…' : 'Bağlan'; });
  return [h('div', { class: 'item', style: 'min-height:60px' }, h('div', { class: 'grow' }, LAMP_NAME, bind('lamp', h('p', { class: 'note' }), el => { el.textContent = lamp.linked ? 'Bağlı' : lamp.linking ? 'Bağlanıyor' : 'Bağlı değil'; })), b),
    h('div', { class: 'stack', style: 'margin-top:24px' }, toggle({ text: 'Açılışta ışığı aç', value: true }), note('Uygulama başlayınca ışığa hemen bağlanır ve ışığı açar. Işık zaten açıksa rengi değişmez.')),
    h('section', { class: 'part stack' }, h('h2', {}, 'Kablo sırası'), note('Bir renk göster ve ışığa bak. Başka renk yanıyorsa sırayı değiştirip yeniden dene.'),
      h('div', { class: 'line' }, ['Kırmızı', 'Yeşil', 'Mavi'].map((n, i) => btn(n, () => setLook({ style: -1, color: [0, 1, 2].map(j => +(i === j)) }), '', `${n} göster`)), choice({ label: 'Kablo sırası', options: ['RGB', 'GRB', 'BRG'], index: 0 })))];
}
function roomTab() {
  const box = h('div');
  // The desk of room.slint, with the light behind it.
  box.innerHTML = `<svg class="room" viewBox="-20 -16 180 146" role="img" aria-label="Oda"><defs><radialGradient id="lit"><stop offset="0" stop-color="var(--glow)"/><stop offset=".56" stop-color="var(--glow)" stop-opacity=".3"/><stop offset="1" stop-color="var(--glow)" stop-opacity="0"/></radialGradient></defs>
  <g class="light"><circle cx="50" cy="44" r="54" fill="url(#lit)"/><circle cx="120" cy="32" r="40" fill="url(#lit)" opacity=".7"/><circle cx="120" cy="84" r="40" fill="url(#lit)" opacity=".7"/><ellipse cx="58" cy="112" rx="58" ry="24" fill="url(#lit)" opacity=".8"/></g>
  <g fill="var(--window)" stroke="var(--edge)" stroke-width=".6"><path d="M99 0h41v120H99zM102 24h35M102 48h35M102 71h35M102 95h35M2 76h23v44H2zM92 76h23v44H92zM0 67h117v9H0z"/><path d="M25 76h67v28H25z" fill="var(--hover)"/></g>
  <g fill="var(--line)" stroke="var(--edge)" stroke-width=".6"><rect x="28" y="33" width="45" height="26" rx="1"/><path d="M49 59h3v7h-3zM43 65h15v2H43zM73 60h32v3H73z"/><rect x="76" y="37" width="27" height="23" rx="1"/></g></svg>`;
  const svg = box.firstChild; let wait = 0;
  const paint = dt => { if (!svg.getBoundingClientRect().width) return false; if ((wait -= dt) < 0) { wait = 0.08; const c = N.colorAt(lamp.look, 0.5, 9, leds.time), m = Math.max(...c, 0.001); svg.style.setProperty('--glow', N.css(N.dim(c, 1 / m))); $('.light', svg).style.opacity = lamp.linked && lamp.power ? m * mix(0.2, 1, lamp.bright / 100) : 0; } return !calm() && lamp.linked && lamp.power && N.moves(lamp.look); };
  on('lamp', () => { wait = 0; run(paint); }); on('shown', () => { wait = 0; run(paint); });
  return [box, bind('lamp', h('p', { class: 'note', style: 'margin-top:12px' }), el => { el.textContent = !lamp.linked ? 'Işık bağlı değil.' : lamp.power ? '' : 'Işık kapalı.'; })];
}

/* Asistan */
const S = { voice: true, speak: true, voiceName: 0, talk: true, song: true, cloud: 0, agy: false, claude: false, memory: true, log: false, city: 'Ankara', calendar: '',
  sites: [['sitem', 'https://ornek.com']], folders: [], routines: [['çıkıyorum', 'ışığı kapat, müziği durdur']] };
const VOICES = ['Nyx Doğal', 'Nyx Doğal (hafif)'], CLOUDS = ['Kapalı', 'agy', 'Claude'];
const yes = v => v ? 'Açık' : 'Kapalı', count = (n, word, none) => n ? `${n} ${word}` : none;
const set = change => { Object.assign(S, change); N.emit('assistant'); };
// A list the user keeps, with a form to add to it.
const keep = (key, labels, places, ask, empty) => () => {
  const list = h('ul', { class: 'list wide' }), inputs = labels.map((l, i) => field(l, { placeholder: places[i], maxlength: 200, style: `width:${i ? 320 : labels.length > 1 ? 160 : 320}px` })), wrong = h('p', { class: 'note', role: 'status' });
  const paint = () => list.replaceChildren(...(S[key].length ? S[key].map(r => { const [a, b] = [].concat(r); return h('li', { class: 'item' }, h('span', { class: `elide ${b ? '' : 'grow mono'}`, style: b ? 'width:160px' : '' }, a), b && h('span', { class: 'grow elide quiet', title: b }, b), btn('Kaldır', () => { set({ [key]: S[key].filter(x => x !== r) }); paint(); }, 'plain', `${a}, kaldır`)); }) : [h('li', { class: 'note' }, empty)]));
  const add = () => {
    const v = inputs.map(i => i.value.trim()), bad = ask(v);
    if (bad) { wrong.textContent = bad; inputs[0].focus(); return; }
    set({ [key]: [...S[key], v.length > 1 ? v : v[0]] }); inputs.forEach(i => { i.value = ''; }); wrong.textContent = ''; paint();
  };
  inputs.forEach(i => onEnter(i, add)); paint();
  return [list, h('div', { class: 'line' }, inputs, btn('Ekle', add)), wrong];
};
const full = v => v.some(x => !x) && 'Boş bırakma, sonra ekle.';
const wipe = (text, ask, done) => { const box = h('div', { class: 'line' }), rest = () => box.replaceChildren(btn(text, () => { box.replaceChildren(btn('Evet, sil', () => { rest(); say(done); }, '', ask), btn('Vazgeç', rest, 'plain')); box.firstChild.focus(); })); rest(); return box; };
const flag = (key, text, line) => [toggle({ text, value: S[key], change: v => set({ [key]: v }) }), note(line)];
const account = (key, name) => { const paint = () => box.replaceChildren(h('span', { class: 'grow' }, name, h('span', { class: 'quiet' }, S[key] ? ', giriş yapıldı' : ', giriş yapılmadı')), btn(S[key] ? 'Çıkış yap' : 'Giriş yap', () => { set({ [key]: !S[key] }); paint(); $('button', box).focus(); }, '', `${name} hesabı`)); const box = h('div', { class: 'item wide' }); paint(); return box; };
const TOPICS = [
  ['Sesli komut', () => S.voice ? 'Açık, Win+Alt+N' : 'Kapalı', () => [...flag('voice', 'Sesli komut', '"Nyx" de, Win+Alt+N kısayolunu basılı tut ya da adadaki Nyx\'e dokun. Ses bu bilgisayarda tanınır, kaydedilmez.'), h('p', {}, 'Tanıma: Whisper, ekran kartında'), h('p', {}, 'Yerel model: Qwen hazır')]],
  ['Sesli yanıt', () => S.speak ? `Açık, ${VOICES[S.voiceName]}` : 'Kapalı', () => [...flag('speak', 'Sesli yanıt', 'Nyx komutların sonucunu sesle söyler. Ses bu bilgisayarda üretilir.'), choice({ label: 'Ses', options: VOICES, index: S.voiceName, change: i => set({ voiceName: i }) }), slider({ label: 'Hız', value: 100, min: 70, max: 150, step: 5, prefix: '%' }), slider({ label: 'Ton', value: 100, min: 80, max: 125, step: 5, prefix: '%' })]],
  ['Sohbet', () => yes(S.talk), () => flag('talk', 'Sohbet', 'Komut olmayan sözlere bu bilgisayardaki yapay zekâ karşılık verir. Dünyayla ilgili sorular, yalnızca Bulut yardımı açıksa, son birkaç bulut yanıtıyla birlikte seçtiğin hesaba gider.')],
  ['Şarkı tanıma', () => yes(S.song), () => flag('song', 'Şarkı tanıma', '"Bu şarkı ne?" dersen çalanı birkaç saniye dinler. Ses gitmez; ondan çıkarılan kısa bir iz Shazam\'ın sunucularına gider.')],
  ['Bulut yardımı', () => CLOUDS[S.cloud], () => [choice({ label: 'Bulut yardımı', options: CLOUDS, index: S.cloud, change: i => set({ cloud: i }) }), note('Birden çok komut ya da soru içeren cümleleri giriş yaptığın hesaba gönderir. Yalnızca söylediğin cümle gider.')]],
  ['Hesaplar', () => [S.agy && 'agy', S.claude && 'Claude'].filter(Boolean).join(', ') || 'Giriş yapılmadı', () => [account('agy', 'agy'), account('claude', 'Claude'), note('Giriş kendi penceresinde açılır. Nyx kodu ya da oturumu görmez, saklamaz.')]],
  ['Siteler', () => count(S.sites.length, 'site', 'Yok'), () => [note('"sitemi aç" gibi sesli komutlarda kullanılan kendi site adların.'), ...keep('sites', ['Site adı', 'Bağlantı'], ['sitem', 'https://ornek.com'], v => full(v) || !/^https?:\/\/\S+\.\S+/.test(v[1]) && 'Bağlantı https:// ile başlamalı.', 'Henüz site yok.')()]],
  ['Dosya klasörleri', () => count(S.folders.length, 'klasör', 'Seçilmedi'), () => [note('Dosya komutları yalnızca bu klasörlerde çalışır ve dosya içeriği buluta gitmez. Bulut yardımı açıksa bulunan dosya ve klasör adları gönderilebilir.'), ...keep('folders', ['Klasör yolu'], ['C:\\Projects'], v => full(v) || !/^[a-z]:\\/i.test(v[0]) && 'Yol C:\\ gibi bir sürücüyle başlamalı.', 'Klasör seçilmedi; dosya komutları çalışmaz.')()]],
  ['Rutinler', () => count(S.routines.length, 'rutin', 'Yok'), () => [note('Kendi sözün, yazdığın komutları sırayla yapar. Komutları virgülle ayır; en çok 6 komut.'), ...keep('routines', ['Rutinin sözü', 'Rutinin komutları'], ['çıkıyorum', 'ışığı kapat, müziği durdur'], v => full(v) || S.routines.some(r => r[0] === v[0]) && `"${v[0]}" için bir rutin zaten var.` || v[1].split(',').length > 6 && 'En çok 6 komut yazılabilir.', 'Henüz rutin yok.')()]],
  ['Kendi araçların (MCP)', () => 'Yok', () => [note('Her çağrı önce adada onayına sunulur; onayladığın aracın yanıtı buluta gider.'), h('p', {}, 'Henüz araç yok.')]],
  ['Hava durumu', () => S.city || 'Şehir yazılmadı', () => [h('label', { class: 'line' }, 'Şehir', bindInput(field('Hava durumu şehri', { placeholder: 'Ankara', value: S.city, maxlength: 60 }), v => set({ city: v }))), note('Yazdığın şehrin adı Open-Meteo\'ya gönderilir; veriler de oradan gelir.')]],
  ['Takvim', () => S.calendar || 'Dosya seçilmedi', () => [h('label', { class: 'line' }, 'Dosya', bindInput(field('Takvim dosyasının yolu', { class: 'field mono', placeholder: 'C:\\Takvim\\takvim.ics', value: S.calendar, style: 'width:320px' }), v => set({ calendar: v }))), note('Etkinlikler "bugün ne var" deyince söylenir; dosya yalnızca bu bilgisayarda okunur.')]],
  ['Hafıza', () => yes(S.memory), () => [...flag('memory', 'Hafıza', 'Söylediklerin ve yanıtlar yalnızca bu bilgisayarda saklanır. Bulut yardımı açıksa ilgili birkaç not cümleyle birlikte gönderilir.'), wipe('Hepsini sil', 'Hafızayı silmeyi onayla', 'Hafıza silindi')]],
  ['Komut kaydı', () => yes(S.log), () => [...flag('log', 'Komut kaydı', 'Duyulan cümleyi ve yapılanı bu bilgisayarda bir dosyaya yazar; ses yazılmaz.'), wipe('Kaydı sil', 'Komut kaydını silmeyi onayla', 'Komut kaydı silindi'), bind('assistant', h('p', { class: 'quiet' }), el => { el.textContent = S.log ? 'Henüz kayıt yok. Bir komut söyleyince burada görünür.' : 'Kayıt kapalı ve boş.'; })]],
];
function bindInput(el, fn) { el.addEventListener('change', () => fn(el.value.trim())); return el; }
let openTopic;
function assistantPage() {
  const here = h('div', { class: 'here' }), values = TOPICS.map(t => bind('assistant', h('span', { class: 'value elide' }), el => { el.textContent = t[1](); }));
  const rows = TOPICS.map((t, i) => h('button', { type: 'button', 'aria-expanded': false, onclick: () => at === i ? close() : show(i) }, h('span', { class: 'elide' }, t[0]), values[i]));
  const index = h('div', { class: 'index' }, here, rows), detail = h('div', { class: 'detail', hidden: true }), box = h('div', { class: 'topics' }, index, detail);
  let at = -1;
  // The current value is one thing in two places: it travels between the row and the open topic.
  const fly = (el, from) => {
    if (calm() || !from.width) return;
    const to = el.getBoundingClientRect(), x = new Spring(from.left - to.left, 340, 33), y = new Spring(from.top - to.top, 340, 33);
    x.to(0); y.to(0); el.style.transform = `translate(${x.value}px, ${y.value}px)`;
    run(dt => { const m = [x.step(dt), y.step(dt)].some(Boolean); el.style.transform = m ? `translate(${x.value}px, ${y.value}px)` : ''; return m && el.isConnected; });
  };
  const show = i => {
    const from = (at < 0 ? values[i] : rows[i]).getBoundingClientRect(), was = at; at = i;
    box.classList.add('open'); detail.hidden = false;
    rows.forEach((b, j) => b.setAttribute('aria-expanded', String(i === j)));
    if (was < 0) here.style.transition = 'none';
    here.style.transform = `translateY(${i * 38}px)`; here.style.opacity = 1; here.offsetWidth; here.style.transition = '';
    const value = bind('assistant', h('span', { class: 'value elide' }), el => { el.textContent = TOPICS[i][1](); });
    const body = h('div', { class: 'stack' }, TOPICS[i][2]());
    detail.replaceChildren(h('header', {}, h('h2', { tabindex: -1 }, TOPICS[i][0]), value, btn('Tüm konular', close, 'plain')), body);
    if (was < 0) fly(value, from);
    if (!calm()) body.animate([{ clipPath: 'inset(0 0 100% 0)' }, { clipPath: 'inset(0 -8px -8px -8px)' }], { duration: 360, easing: 'cubic-bezier(0.16,1,0.3,1)' });
    if (getComputedStyle(index).display === 'none') { main.scrollTop = 0; $('h2', detail).focus(); }
  };
  const close = () => {
    if (at < 0) return;
    const from = $('.value', detail).getBoundingClientRect(), i = at; at = -1;
    box.classList.remove('open'); detail.hidden = true; here.style.opacity = 0;
    rows[i].setAttribute('aria-expanded', 'false'); fly(values[i], from); rows[i].focus({ preventScroll: true });
  };
  box.addEventListener('keydown', e => {
    if (e.key === 'Escape') return close();
    const i = rows.indexOf(document.activeElement), d = { ArrowDown: 1, ArrowUp: -1 }[e.key];
    if (i >= 0 && d) { e.preventDefault(); rows[(i + d + rows.length) % rows.length].focus(); }
  });
  openTopic = name => show(TOPICS.findIndex(t => t[0] === name));
  // The folders are also a row of the self-check.
  on('assistant', () => { const c = N.CHECKS.find(x => x.id === 'folders'), n = S.folders.length; const line = n ? `${n} klasör seçili.` : 'Klasör seçilmedi; dosya komutları çalışmaz.'; if (c.line !== line) { Object.assign(c, { state: n ? 0 : 2, line, action: n ? '' : 'Klasör seç' }); N.emit('check'); } });
  return h('div', {}, h('h1', {}, 'Asistan'), box);
}

/* Medya */
function mediaPage() {
  const volume = bind('media', slider({ label: 'Ses düzeyi', value: media.volume, step: 2, prefix: '%', change: v => setMedia({ volume: v }) }), el => el.set(media.volume));
  const apps = media.apps.map(a => {
    const s = slider({ label: a.name, value: a.percent, step: 2, prefix: '%', change: v => { a.percent = v; } }), b = btn('', () => { a.muted = !a.muted; sync(); }, 'plain');
    const sync = () => { s.input.disabled = a.muted; b.textContent = a.muted ? 'Sesi aç' : 'Sessiz'; b.ariaLabel = `${a.name} ${a.muted ? 'sesini aç' : 'sesini kapat'}`; };
    b.style.width = '76px'; sync(); s.style.flex = 1;
    return h('div', { class: 'line', style: 'flex-wrap:nowrap' }, s, b);
  });
  const id = field('Spotify Client ID', { class: 'field mono', placeholder: '32 karakter', maxlength: 32, style: 'width:300px' }), state = h('p', { role: 'status' }, 'Durum: Kurulmadı.');
  const lists = h('ul', { class: 'wide' }), join = btn('Bağlan', () => {
    if (join.textContent === 'Bağlantıyı kes') { join.textContent = 'Bağlan'; state.textContent = 'Durum: Bağlı değil.'; lists.replaceChildren(); return; }
    if (!/^[0-9a-z]{32}$/i.test(id.value)) { state.textContent = 'Client ID 32 harf ve rakamdan oluşur.'; id.focus(); return; }
    join.textContent = 'Bağlantıyı kes'; state.textContent = 'Durum: Bağlı.';
    lists.replaceChildren(...['Örnek liste bir', 'Örnek liste iki'].map((n, i) => h('li', { class: 'item' }, h('span', { class: 'grow elide' }, n), btn('Çal', () => setMedia({ at: i, pos: 0, playing: true }), 'plain', `${n} listesini çal`))));
  });
  return h('div', {}, h('h1', { class: 'sr' }, 'Medya'),
    h('div', { style: 'display:flex;gap:24px;align-items:center;flex-wrap:wrap' }, N.cover(136), h('div', { class: 'grow', style: 'flex-basis:260px' },
      bind('media', h('h2', { class: 'elide', style: 'font-size:24px;line-height:32px;letter-spacing:-.02em' }), el => { el.textContent = el.title = media.song.title; }), bind('media', h('p', { class: 'quiet elide' }), el => { el.textContent = media.song.artist; }),
      h('div', { style: 'margin:12px 0 0 -6px' }, N.transport()), N.seek())),
    h('section', { class: 'part', style: '--label:var(--wide,160px)' }, h('h2', {}, 'Ses'), h('div', { class: 'main-volume' }, volume), h('div', { style: 'margin-top:12px' }, apps)),
    h('section', { class: 'part stack' }, h('h2', {}, 'Spotify'), h('label', { class: 'line' }, 'Client ID', id, join), state, note('Çalma kontrolü Premium ister. Anahtarlar bu Windows hesabına şifreli saklanır.'), lists));
}

/* Sistem */
function systemPage() {
  const list = h('ul', { 'aria-label': 'Kontrol sonuçları' }), line = h('p', { class: 'grow', role: 'status' }), rows = new Map();
  let busy = false;
  const make = c => { const el = h('li', { class: 'check' }, h('span', { class: 'sign' }), h('b', {}, c.name), h('span', { class: 'word quiet' }), h('span', { class: 'said' })); rows.set(c.id, el); return el; };
  const fill = (c, fresh) => {
    const el = rows.get(c.id), sign = $('.sign', el), before = sign.dataset.s;
    el.classList.remove('wait'); sign.dataset.s = c.state;
    if (fresh || before !== String(c.state)) { sign.replaceChildren(glyph(c.state)); N.draw(sign); }
    $('.word', el).textContent = N.WORDS[c.state]; $('.said', el).textContent = c.line; $('.btn', el)?.remove();
    if (c.action) { const b = btn(c.action, () => solve(c.id), '', `${c.name}: ${c.action}`); b.disabled = !!c.busy; el.append(b); }
  };
  // Trouble first, broken before care, the rest in its usual order.
  const order = done => { const rank = c => done.has(c.id) ? [2, 1, 0, 2][c.state] : 2; return [...N.CHECKS].sort((a, b) => (rank(a) === 0 ? -1 : 0) - (rank(b) === 0 ? -1 : 0) || rank(a) % 2 * -1 - rank(b) % 2 * -1); };
  const sort = done => flip(() => list.children, () => list.append(...order(done).map(c => rows.get(c.id))));
  N.CHECKS.forEach(c => { list.append(make(c)); fill(c, true); });
  const all = () => new Set(N.CHECKS.map(c => c.id));
  list.append(...order(all()).map(c => rows.get(c.id))); line.textContent = N.verdict();
  const again = btn('Yeniden bak', async () => {
    if (busy) return; busy = true; again.textContent = 'Bakılıyor…'; line.textContent = 'Bakılıyor…';
    const done = new Set();
    flip(() => list.children, () => { list.append(...N.CHECKS.map(c => rows.get(c.id))); });
    for (const el of rows.values()) { el.classList.add('wait'); const s = $('.sign', el); s.dataset.s = 3; s.replaceChildren(glyph('idle')); $('.word', el).textContent = ''; $('.said', el).textContent = ''; $('.btn', el)?.remove(); }
    for (const c of N.CHECKS) { await new Promise(r => setTimeout(r, calm() ? 0 : 170)); done.add(c.id); fill(c, true); if (c.state === 1 || c.state === 2) sort(done); }
    busy = false; again.textContent = 'Yeniden bak'; line.textContent = N.verdict();
  });
  on('check', () => { if (busy) return; N.CHECKS.forEach(c => fill(c)); sort(all()); line.textContent = N.verdict(); });
  const copy = btn('Raporu kopyala', async () => {
    const text = `Nyx 0.2.0 kontrolü\n${N.CHECKS.map(c => `${c.name}: ${N.WORDS[c.state]}. ${c.line}`).join('\n')}`;
    try { await navigator.clipboard.writeText(text); copy.textContent = 'Kopyalandı'; } catch { copy.textContent = 'Kopyalanamadı'; }
    setTimeout(() => { copy.textContent = 'Raporu kopyala'; }, 2000);
  });
  const kubra = toggle({ text: 'Kübra', change: v => { state.textContent = `Güvenlik kodu kayıtlı. Kübra ${v ? 'açık' : 'kapalı'}.`; } }); kubra.disabled = true;
  const state = h('p', { role: 'status' }, 'Güvenlik kodu yok. Kübra kapalı.');
  const code = h('input', { class: 'field', type: 'password', autocomplete: 'off', placeholder: 'Yeni kod', 'aria-label': 'Güvenlik kodu' });
  const keepCode = btn('Kodu kaydet', () => { if (!/^[\p{L}\d]{4,}$/u.test(code.value)) { state.textContent = 'En az 4 harf ya da rakam yaz.'; code.focus(); return; } code.value = ''; kubra.disabled = false; state.textContent = 'Güvenlik kodu kaydedildi.'; });
  return h('div', {}, h('div', { class: 'line', style: 'margin-bottom:20px;align-items:baseline' }, h('h1', {}, 'Sistem'), h('span', { class: 'quiet mono' }, '0.2.0')),
    h('div', { class: 'line', style: 'margin-bottom:12px' }, line, again, copy), list,
    h('section', { class: 'part stack' }, h('h2', {}, 'Kübra'), note('"Kübra" deyince bilgisayar yönetimi modu dinler. Her işlem adada basılı tutarak onaylanır; kod hiçbir yere gitmez.'), state, h('div', { class: 'line' }, code, keepCode), kubra,
      h('label', { class: 'line' }, 'Kök klasör', field('Kök klasör', { class: 'field mono', placeholder: 'C:\\Kullanıcılar\\sen\\Lutheus Manage', style: 'width:340px' })), note('Dosya açma, listeleme, çalıştırma ve silme yalnız bu klasörün içinde çalışır.')),
    h('section', { class: 'part stack' }, h('h2', {}, 'Denetim günlüğü'), h('p', { class: 'quiet' }, 'Kayıt yok.')));
}

/* Pano, Ayarlar */
const setting = (text, value, line, inner) => {
  const extra = inner && h('div', { class: 'inner', hidden: !value }, inner);
  return h('li', {}, toggle({ text, value, change: v => { if (extra) extra.hidden = !v; } }), note(line), extra);
};
const clipPage = () => h('div', {}, h('h1', {}, 'Pano'), h('ul', { class: 'toggles' },
  setting('Pano geçmişi ve ekrandan metin', true, 'Kopyaladığın son 50 metni tutar. Yalnız bellekte durur; diske yazılmaz, kapatınca silinir.', h('div', { class: 'line', style: 'padding-top:8px' }, h('kbd', {}, 'Win+Alt+V'), 'geçmişi açar', h('kbd', {}, 'Win+Alt+O'), 'ekrandaki yazıyı okur')),
  setting('Duraklat', false, 'Duraklatınca yeni kopyalar eklenmez. Nyx yeniden açılınca devam eder.'),
  setting('Seçince yapıştır', true, 'Geçmişten seçilen metin, önceki pencereye Ctrl+V ile yapıştırılır.')),
h('div', { class: 'stack', style: 'margin-top:20px' }, h('label', { for: 'exclude' }, 'Hariç programlar'), field('Hariç programlar', { id: 'exclude', class: 'field mono', placeholder: 'KeePass.exe, Bitwarden.exe', style: 'width:min(420px,100%)' }), note('Bu programlardan kopyalananlar alınmaz; virgülle ayır. Şifre olarak işaretlenen kopyalar zaten alınmaz.'), wipe('Temizle', 'Pano geçmişini silmeyi onayla', 'Pano geçmişi temizlendi')));
const settingsPage = () => h('div', {}, h('h1', {}, 'Ayarlar'), h('ul', { class: 'toggles' },
  setting('Windows ile başlat', true, 'Pencere açılmadan bildirim alanında başlar.'),
  setting('Dinamik ada', true, 'Ekranın üstünde medya, sistem ve ışık özeti. Tam ekran uygulamalarda gizlenir.', h('div', { class: 'line', style: 'padding-top:8px' }, 'Maskot', choice({ label: 'Maskot', options: ['Hilal', 'Nyx kız'], index: 0 }))),
  setting('Uyarılar', true, 'Disk dolunca, bellek azalınca ya da ekran kartı ısınınca Nyx söyler. Dinlerken, oyunda ve tam ekranda bekler.', slider({ label: 'Günde en çok', min: 1, max: 10, value: 4 })),
  setting('Sessiz saatler', true, 'Bu saatlerde uyarı gelmez.', [slider({ label: 'Başlangıç', max: 23, value: 23, shown: v => `${String(v).padStart(2, '0')}:00` }), slider({ label: 'Bitiş', max: 23, value: 8, shown: v => `${String(v).padStart(2, '0')}:00` })])));

/* The window */
const PAGES = [['Hub', hubPage], ['Işık', lightPage, 'light'], ['Asistan', assistantPage], ['Medya', mediaPage], ['Sistem', systemPage], ['Pano', clipPage], ['Ayarlar', settingsPage]];
const tabs = PAGES.map(([n]) => h('button', { type: 'button' }, n)), pages = $('.pages');
pages.append(...tabs);
const place = N.mark(pages, tabs, 6);
$('.sample').append(N.themeBtn());
const views = PAGES.map(([, make, cls = '']) => { const el = make(); el.className = `page ${cls}`; el.hidden = true; main.append(el); return el; });
function go(i) {
  tabs.forEach((b, j) => { if (i === j) b.setAttribute('aria-current', 'page'); else b.removeAttribute('aria-current'); views[j].hidden = i !== j; });
  place(i); tabs[i].scrollIntoView({ block: 'nearest', inline: 'nearest' });
  main.scrollTop = 0; open.to(i === 1 ? 1 : 0); run(drawStrip); N.emit('shown');
  if (!i) hubPage.wake();
  history.replaceState(null, '', `#${i}`);
}
tabs.forEach((b, i) => b.addEventListener('click', () => go(i)));
pages.addEventListener('keydown', e => { const i = tabs.indexOf(document.activeElement), d = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key]; if (d && i >= 0) { e.preventDefault(); const n = (i + d + tabs.length) % tabs.length; tabs[n].focus(); go(n); } });
// The light falls behind the page; it leaves with the content as that scrolls.
main.addEventListener('scroll', () => { strip.style.transform = views[1].hidden ? '' : `translateY(${-Math.min(main.scrollTop, unit.tall - 8)}px)`; });
measure(); go(PAGES[+location.hash.slice(1)] ? +location.hash.slice(1) || (location.hash ? 0 : 1) : 1); open.jump(open.target);
N.emit('lamp');
