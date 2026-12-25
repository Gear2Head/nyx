'use strict';
const { h, btn, iconBtn, setGlyph, slider, toggle, choice, glyph, on, live, lamp, setLamp, setLook, media, setMedia, calm, clamp, mix, Spring, run, flip, A, setA, nyx } = N;
const $ = (s, el = document) => el.querySelector(s);
const main = $('main');
const say = text => { $('#live').textContent = text; };

/* ---- The strip: one canvas. Its two halves end at the island; plugged in, the light starts there and falls on the Işık page. */
const strip = $('#strip'), leds = new N.Leds();
const open = new Spring(0, 170, 25, 0.002), slack = new Spring(lamp.linked ? 0 : 1, 90, 19, 0.002);
let unit = {}, hangMax = 15;
function drawStrip(dt) {
  const moving = [open.step(dt), slack.step(dt)].some(Boolean);
  leds.lit.to(lamp.linked && lamp.power && slack.value < 0.05 ? 1 : 0); // light only once both ends are in
  const more = leds.step(dt), W = innerWidth, e = open.value, s = Math.max(0, slack.value), gap = Ada.half;
  const tall = mix(unit.band, Math.max(unit.band, unit.fall - main.scrollTop), e), droop = s * hangMax * 12, H = Math.ceil(Math.max(tall, Math.min(droop, unit.fall)) + 8);
  strip.style.height = `${H}px`;
  const g = N.fit(strip, W, H), nav = unit.nav, mid = unit.mid, pitch = 12, half = Math.ceil((Math.max(mid, W - mid) - gap) / pitch) + 1, reach = (W - nav) / 2 / pitch;
  const count = Math.max(4, Math.min(hangMax, Math.floor(((W - nav) / 2 - gap) / pitch) - 1)), bend = mix(0.26, 1.36, e), hang = [];
  let hx = 0, hy = 0;
  for (let j = 0; j < count; j++) { const a = s * bend * N.smooth(0, count, j + 1.5); hx += pitch * Math.cos(a); hy += pitch * Math.sin(a); hang.push([hx, hy, a]); }
  for (let side = -1; side <= 1; side += 2) {
    for (let d = 0; d < half; d++) {
      let x = mid + side * (gap + 6 + (d + 0.5) * pitch), y = 0, angle = 0;
      if (d < count && s > 0.001) { const [ax, ay, a] = hang[count - 1 - d]; x = mid + side * (gap + 6 + (count + 0.5) * pitch - ax); y = ay; angle = -side * a; }
      if (x < -pitch || x > W + pitch) continue;
      const i = side < 0 ? half - 1 - d : half + d, [c, l] = leds.at((x - nav) / (W - nav), i, Math.min(1, d / reach));
      const lit = clamp(l * 8, 0, 1) * leds.lit.value, high = 6;
      if (angle) { g.save(); g.translate(x, y); g.rotate(angle); } else { g.save(); g.translate(x, y); }
      if (lit < 1) { g.globalAlpha = 1 - lit; g.strokeStyle = unit.edge; g.lineWidth = 1; g.beginPath(); g.roundRect(-3.5, 0.5, 7, high - 1, 1.5); g.stroke(); g.globalAlpha = 1; }
      if (lit > 0) {
        const power = l * mix(0.25, 1, leds.bright.value);
        g.fillStyle = N.css(c, (0.4 + 0.6 * power) * lit); g.beginPath(); g.roundRect(-4, 0, 8, high, 1.5); g.fill();
        const ray = (tall - high - 6) * l ** 0.65 * mix(0.18, 1, leds.bright.value) * mix(0.62, 1, e);
        if (ray > 1 && x > nav) {
          const fall = g.createLinearGradient(0, high, 0, high + 3 + ray), k = mix(0.5, 1, e);
          fall.addColorStop(0, N.css(c, 0.92 * k)); fall.addColorStop(0.45, N.css(c, 0.46 * k)); fall.addColorStop(1, N.css(c, 0));
          g.fillStyle = fall; g.fillRect(-4, high + 3, 8, ray);
        }
      }
      if (!d) { g.fillStyle = unit.text; g.beginPath(); g.roundRect(side < 0 ? 4 : -8, 0, 4, 10, 1); g.fill(); } // the plug at the end
      g.restore();
    }
  }
  return moving || more;
}
function measure() {
  const probe = h('div', { style: 'position:absolute;height:var(--fall);width:var(--nav)' }); document.body.append(probe);
  const nav = probe.offsetWidth, W = innerWidth; unit = { band: 56, fall: probe.offsetHeight, nav, mid: Math.round(nav + (W - nav) / 2), edge: N.token('--edge'), text: N.token('--text') };
  probe.remove(); hangMax = W < 760 ? 9 : 14; Ada.place(unit.mid, W - nav); run(drawStrip);
}
document.documentElement.style.setProperty('--fall', 'clamp(132px, 21vh, 280px)');
on('theme', measure); addEventListener('resize', measure); Ada.moved = () => run(drawStrip);
on('lamp', () => {
  leds.sync();
  if (lamp.linked) slack.to(0, 130, 19); else if (lamp.linking) slack.to(0.8, 60, 12); else slack.to(1, 70, 7);
  strip.setAttribute('aria-label', `Işık şeridi: ${status()}`); run(drawStrip);
});
const status = () => lamp.linked ? `${N.LAMP_NAME} bağlı, ${N.doing()}` : `${N.LAMP_NAME}: ${N.doing()}`;
const cap = s => s[0].toLocaleUpperCase('tr') + s.slice(1);
on('linked', () => { N.hud('bright'); say(status()); });
on('nyx', () => { if (nyx.said) say(nyx.said); });

/* ---- Shared parts */
const lampOnly = el => live(el, () => { for (const x of [el, ...el.querySelectorAll('button, input')]) if ('disabled' in x) x.disabled = !lamp.linked; }, 'lamp');
const powerSwitch = text => live(toggle({ text, label: 'Işık', change: v => setLamp({ power: v }) }), el => { el.set(lamp.linked && lamp.power); el.disabled = !lamp.linked; }, 'lamp');
const linkBtn = cls => live(btn('', N.link, cls), el => { el.hidden = lamp.linked; el.textContent = el.ariaLabel = lamp.linking ? 'Bağlanıyor…' : 'Işığı bağla'; }, 'lamp');
const field = (label, props = {}) => h('input', { class: 'field', type: 'text', 'aria-label': label, autocomplete: 'off', spellcheck: false, ...props });
const note = (text, cls = 'note') => h('p', { class: cls }, text);
const chips = colors => h('span', { class: 'chips', 'aria-hidden': true }, colors.map(c => h('i', { style: `background:${c}` })));
const text = (tag, cls, fn, ...names) => live(h(tag, { class: cls }), el => { el.textContent = el.title = fn(); }, ...names);
const pill = (key, options, label) => live(choice({ label, options, index: A[key], change: i => setA({ [key]: i }) }), el => el.set(A[key]), 'assistant');
const flag = (key, label, cls = '') => { const el = live(toggle({ label, change: v => setA({ [key]: v }) }), el => el.set(A[key]), 'assistant'); if (cls) el.classList.add(cls); return el; };
// A level as a filled field with its name in it; the name turns as the fill passes.
function fill({ label, get, set, off, size = '', suffix = '', prefix = '%', min = 0, max = 100, step = 1, events }) {
  const bar = h('i'), input = h('input', { type: 'range', min, max, step, 'aria-label': label }), over = h('span', { class: 'in', 'aria-hidden': true }, label, h('output')), under = h('span', { 'aria-hidden': true }, label, h('output')), el = h('div', { class: `fill ${size}` }, under, bar, over, input);
  const at = new Spring(0, 520, 46, 0.05); let first = true;
  const paint = dt => { const more = at.step(dt), v = clamp(at.value, 0, 100); bar.style.transform = `scaleX(${v / 100})`; over.style.clipPath = `inset(0 ${100 - v}% 0 0)`; return more; };
  input.addEventListener('input', () => { set(+input.value); });
  return live(el, () => {
    const v = get(), p = (v - min) / (max - min) * 100; input.value = v; if (first) at.jump(p); else at.to(p); first = false;
    const words = off?.() || `${prefix}${v}${suffix}`; $('output', over).textContent = $('output', under).textContent = words; input.setAttribute('aria-valuetext', words);
    el.classList.toggle('off', !!off?.()); run(paint);
  }, ...events);
}
const volumeBar = size => fill({ label: 'Ses düzeyi', size, get: () => media.volume, set: v => { setMedia({ volume: v, muted: false }); if (!Ada.open) N.hud('volume'); }, off: () => media.muted && 'Sessiz', events: ['media'] });
const brightBar = height => { const b = N.ledBar({ height }); b.input.addEventListener('input', () => { if (!Ada.open) N.hud('bright'); }); return b; };
const songTitle = () => text('p', 'title', () => media.song.title, 'media');
const songBy = () => text('p', 'quiet elide', () => media.song.artist, 'media');
// The one place where Nyx is drawn on a page; follows the shared state.
function faceOf(size, mood = () => nyx.mood) {
  const moon = N.crescent(size), girl = h('div', { class: 'girl', role: 'img', 'aria-label': 'Nyx' }), el = h('div', { class: 'face', style: `width:${size + 24}px;height:${size + 24}px` }, moon, girl);
  const draw = () => { if (!el.isConnected || !el.offsetParent) return false; const t = performance.now() / 1000; if (el.girl ?? A.mascot) Ada.girlFrame(girl, mood(), t - nyx.since, size > 48); else moon.frame(t, mood(), { voice: N.noise(t * 9, 1), jump: t - nyx.jump }); return !calm(); };
  live(el, () => { const g = el.girl ?? A.mascot; moon.style.display = g ? 'none' : ''; girl.hidden = !g; run(draw); }, 'assistant', 'nyx', 'shown');
  el.draw = draw; return el;
}
function solve(id) { if (id === 'folders') { go(2); openTopic('folders'); $('.detail input')?.focus(); } else N.act(id); }
// Rows of a list change places by springs.
const wipe = (label, ask, done) => { const box = h('div', { class: 'line' }), rest = () => box.replaceChildren(btn(label, () => { box.replaceChildren(btn('Evet, sil', () => { done(); rest(); }, '', ask), btn('Vazgeç', rest, 'plain')); box.firstChild.focus(); })); rest(); return box; };

/* ---- Hub */
function hubPage() {
  const wrongs = h('div', { class: 'wrongs' });
  const cover = N.cover(280); cover.dataset.fly = 'cover';
  const song = h('section', { class: 'song', 'aria-label': 'Şimdi çalıyor' }, cover, h('div', { class: 'rest' }, h('div', { class: 'words' }, songTitle(), songBy(), N.transport()), N.seek(), h('div', { style: 'height:12px' }), volumeBar()));
  const box = field('Nyx\'e komut', { placeholder: 'Ne yapayım?', maxlength: 300 });
  const talk = live(btn('Dinle', N.talkOrStop, 'primary', 'Nyx, dinle'), el => { const busy = ['listening', 'thinking', 'speaking'].includes(nyx.mood); el.textContent = busy ? 'Dur' : 'Dinle'; el.ariaLabel = busy ? 'Dinlemeyi bırak' : 'Nyx, dinle'; }, 'nyx');
  box.addEventListener('keydown', e => { if (e.key === 'Enter' && box.value.trim()) { N.send(box.value.trim()); box.value = ''; } });
  const words = text('p', 'big', () => nyx.said || nyx.heard || { listening: 'Dinliyorum…', thinking: 'Düşünüyorum…' }[nyx.mood] || '"Nyx" de ya da kısayolu basılı tut.', 'nyx'); words.setAttribute('role', 'status');
  const tries = h('div', { class: 'tries', role: 'group', 'aria-label': 'Örnekler' }, ['Işığı mavi yap', 'Bugün ne var?', 'Bu şarkı ne?', '10 dakika sonra müziği durdur', 'Kübra, geçici dosyaları temizle'].map(t => h('button', { type: 'button', onclick: () => N.send(t) }, t)));
  const side = h('section', { class: 'nyx-side', 'aria-label': 'Asistan' }, h('div', { class: 'who' }, faceOf(64), words), h('div', { class: 'ask' }, box, h('kbd', { title: 'Basılı tut, konuş', style: 'align-self:center' }, 'Win+Alt+N'), talk), tries,
    live(h('ul', { class: 'did', 'aria-label': 'Son komutlar' }), el => { el.replaceChildren(...N.DIARY.slice(-8).reverse().map(e => h('li', {}, h('span', { class: 'mono' }, N.hm(e.at)), h('span', { class: 'elide' }, e.heard), h('span', { class: 'elide quiet', title: e.said }, e.said)))); }, 'diary'));
  const bar = brightBar(48);
  const foot = h('section', { class: 'lamp-foot', 'aria-label': 'Işık' }, h('div', { class: 'top' }, text('h2', 'big grow elide', () => lamp.linked ? cap(N.doing().replace('animasyon: ', '')) : `Işık ${N.doing()}`, 'lamp'),
    lampOnly(h('div', { class: 'scenes' }, N.SCENES.slice(0, 5).map(s => h('button', { class: 'scene', type: 'button', 'aria-label': `${s.name} sahnesini uygula`, onclick: () => N.applyScene(s) }, chips(s.colors), s.name)))),
    live(h('span', { class: 'value' }), el => { el.textContent = `%${lamp.bright}`; el.hidden = !lamp.linked; }, 'lamp'), live(powerSwitch(), el => { el.hidden = !lamp.linked; }, 'lamp'), linkBtn('primary')), bar);
  const page = h('div', {}, h('h1', { class: 'sr' }, 'Hub'), wrongs, song, side, foot);
  live(wrongs, () => flip(() => wrongs.children, () => wrongs.replaceChildren(...N.troubles().map(c => { const b = btn(c.action, () => solve(c.id), '', `${c.name}: ${c.action}`); b.disabled = !!c.busy; return h('div', { class: 'wrong' }, h('span', { class: 'sign', 'data-s': c.state }, glyph(c.state)), h('b', {}, c.name), h('p', { class: 'grow quiet' }, c.line), b); }))), 'check');
  return page;
}

/* ---- Işık */
const TABS = [['Işık', colorTab], ['Müzik', musicTab], ['Oyun', gameTab], ['Zamanlama', planTab], ['Cihaz ve ayarlar', deviceTab], ['Oda', roomTab]];
let showTab;
function lightPage() {
  const tabs = TABS.map(([t], i) => h('button', { type: 'button', role: 'tab', id: `tab${i}`, 'aria-controls': `pane${i}` }, t));
  const row = h('div', { class: 'tabs', role: 'tablist', 'aria-label': 'Işık sayfaları' }, tabs), place = N.mark(row, tabs, 8);
  const panes = TABS.map(([, make], i) => h('div', { class: 'tab', role: 'tabpanel', id: `pane${i}`, 'aria-labelledby': `tab${i}` }, make()));
  showTab = i => { tabs.forEach((b, j) => { b.setAttribute('aria-selected', String(i === j)); b.tabIndex = i === j ? 0 : -1; panes[j].hidden = i !== j; }); place(i); tabs[i].scrollIntoView({ block: 'nearest', inline: 'nearest' }); N.emit('shown'); };
  N.rove(tabs, showTab, 0);
  const bright = live(slider({ label: 'Parlaklık', min: 1, value: lamp.bright, prefix: '%', change: v => { setLamp({ bright: v }); if (!Ada.open) N.hud('bright'); } }), el => { el.set(lamp.bright); el.input.disabled = !lamp.linked; }, 'lamp');
  bright.style.setProperty('--label', '72px');
  const page = h('div', {}, h('div', { class: 'hang' }), h('div', { class: 'status' }, text('h1', 'elide', () => lamp.linked ? cap(N.doing().replace('animasyon: ', '')) : cap(N.doing()), 'lamp'), bright, h('div', { class: 'line' }, linkBtn('primary'), live(powerSwitch('Işık'), el => { el.hidden = !lamp.linked; }, 'lamp'))), h('div', { class: 'tabrow' }, row), panes);
  showTab(0); return page;
}
function colorTab() {
  const dot = h('i'), hue = h('div', { class: 'hue', tabindex: 0, role: 'slider', 'aria-label': 'Renk alanı', 'aria-valuemin': 0, 'aria-valuemax': 359 }, dot), names = ['HEX', 'R', 'G', 'B'];
  const codes = names.map((n, i) => field(['HEX renk kodu', 'Kırmızı, 0 ile 255 arası', 'Yeşil, 0 ile 255 arası', 'Mavi, 0 ile 255 arası'][i], { class: 'field mono', maxlength: i ? 3 : 7, inputmode: i ? 'numeric' : 'text' }));
  let at = N.toHsv(lamp.look.color);
  const pick = (a, s) => { at = [clamp(a, 0, 0.9999), clamp(s, 0, 1), 1]; setLook({ style: -1, color: N.hsv(...at) }); };
  const point = e => { const r = hue.getBoundingClientRect(); pick((e.clientX - r.left) / r.width, 1 - (e.clientY - r.top) / r.height); };
  hue.addEventListener('pointerdown', e => { hue.setPointerCapture(e.pointerId); point(e); }); hue.addEventListener('pointermove', e => { if (hue.hasPointerCapture(e.pointerId)) point(e); });
  hue.addEventListener('keydown', e => { const d = { ArrowLeft: [-5 / 360, 0], ArrowRight: [5 / 360, 0], ArrowUp: [0, 0.05], ArrowDown: [0, -0.05] }[e.key]; if (d) { e.preventDefault(); pick(at[0] + d[0], at[1] + d[1]); } });
  const put = () => { dot.style.transform = `translate(${clamp(at[0] * hue.offsetWidth, 10, Math.max(10, hue.offsetWidth - 10))}px, ${clamp((1 - at[1]) * hue.offsetHeight, 10, Math.max(10, hue.offsetHeight - 10))}px)`; };
  new ResizeObserver(put).observe(hue);
  const wrong = h('p', { class: 'note', role: 'status' });
  codes.forEach((f, i) => f.addEventListener('change', () => {
    const c = lamp.look.color.slice();
    if (!i) { const m = /^#?([0-9a-f]{6})$/i.exec(f.value.trim()); if (!m) { wrong.textContent = 'Renk kodu geçersiz. #FF8800 gibi altı haneli bir kod yaz.'; return; } setLook({ style: -1, color: N.rgb('#' + m[1]) }); }
    else { const v = +f.value; if (f.value.trim() === '' || !(v >= 0 && v <= 255)) { wrong.textContent = '0 ile 255 arasında bir sayı yaz.'; return; } c[i - 1] = v / 255; setLook({ style: -1, color: c }); }
    wrong.textContent = '';
  }));
  const white = slider({ label: 'Beyaz tonu', min: 1800, max: 6500, step: 100, value: 4000, suffix: ' K', change: v => setLook({ style: -1, color: N.kelvin(v), kelvin: v }) });
  const list = N.EFFECTS.slice(0, 12), minis = list.map(() => h('canvas', { 'aria-hidden': true })), effects = list.map(([n], i) => h('button', { type: 'button', role: 'radio' }, n, minis[i]));
  let still = 0, pointed = -1;
  const mini = (i, t) => { const w = minis[i].offsetWidth; if (!w) return; const g = N.fit(minis[i], w, 12), n = Math.floor((w + 3) / 10), p = (w + 3) / n; for (let j = 0; j < n; j++) { const c = list[i][1]((j + 0.5) / n, j * 3, t, lamp.look), m = Math.max(...c, 0.001); g.fillStyle = N.css(N.dim(c, 1 / m), 0.25 + 0.75 * m); g.beginPath(); g.roundRect(j * p, 0, p - 3, 12, 1.5); g.fill(); } };
  const all = () => minis.forEach((_, i) => mini(i, 7.3));
  // Every row shows its own effect; only the pointed and the running one move.
  const play = dt => { still += dt; const go_ = [...new Set([lamp.look.style, pointed])].filter(i => i >= 0 && i < 12); if (!minis[0].offsetWidth || !go_.length || calm()) return false; go_.forEach(i => mini(i, 7.3 + still)); };
  effects.forEach((b, i) => { b.addEventListener('pointerenter', () => { pointed = i; run(play); }); b.addEventListener('pointerleave', () => { if (pointed === i) pointed = -1; }); });
  const grid = h('div', { class: 'effects', role: 'radiogroup', 'aria-label': 'Animasyon türü' }, effects);
  N.rove(effects, i => setLamp({ power: true, look: { ...lamp.look, kelvin: 0, style: i } }), lamp.look.style); new ResizeObserver(all).observe(grid);
  const uses = ['Döngü', 'Nefes', 'Gökkuşağı'].map(N.styleOf), paints = ['Döngü', 'Nefes', 'Nabız', 'Plazma', 'Pırıltı', '4-7-8 nefes'].map(N.styleOf);
  const period = slider({ label: 'Tur süresi', min: 2, max: 120, value: 16, suffix: ' sn', change: v => setLook({ period: v }) }), swatches = h('div', { class: 'swatches' });
  let key = '';
  const paintSwatches = () => {
    const p = lamp.look.palette, now = p.map(N.hex).join(); if (key === now) return; key = now; all();
    if (swatches.contains(document.activeElement) && swatches.querySelectorAll('input').length === p.length) return;
    const set = l => setLook({ palette: l });
    swatches.replaceChildren(...[h('span', { style: 'width:120px' }, 'Renkler'), ...p.map((c, i) => h('input', { type: 'color', value: N.hex(c).toLowerCase(), 'aria-label': `Palet rengi ${i + 1}`, oninput: e => set(lamp.look.palette.map((o, j) => j === i ? N.rgb(e.target.value) : o)) })), p.length < 8 && btn('Renk ekle', () => set([...lamp.look.palette, N.rgb('#FFFFFF')]), 'plain'), p.length > 1 && btn('Sonuncuyu sil', () => set(lamp.look.palette.slice(0, -1)), 'plain')].filter(Boolean));
  };
  const box = h('div', { class: 'list' }), name = field('Yeni sahnenin adı', { placeholder: 'Yeni sahnenin adı', maxlength: 40, style: 'flex:1' });
  const save = btn('Şu anki ışığı kaydet', () => { const n = name.value.trim(); if (!n) return; N.SCENES.push({ name: n, colors: lamp.look.style < 0 ? [N.hex(lamp.look.color)] : lamp.look.palette.map(N.hex), look: lamp.look, bright: lamp.bright }); name.value = ''; save.disabled = true; scenes(); say(`${n} sahnesi kaydedildi`); });
  save.disabled = true; name.addEventListener('input', () => { save.disabled = !name.value.trim(); });
  const scenes = () => box.replaceChildren(...N.SCENES.map(s => h('div', { class: 'item', style: 'break-inside:avoid' }, h('span', { style: 'width:64px' }, chips(s.colors.slice(0, 4))), h('span', { class: 'grow elide' }, s.name), s.look && btn('Sil', () => { N.SCENES.splice(N.SCENES.indexOf(s), 1); scenes(); }, 'plain', `${s.name} sahnesini sil`), btn('Uygula', () => s.look ? setLamp({ look: { ...s.look }, bright: s.bright, power: true }) : N.applyScene(s), '', `${s.name} sahnesini uygula`))));
  scenes();
  const sync = () => {
    const l = lamp.look, solid = l.style < 0; if (solid && N.hex(N.hsv(...at)) !== N.hex(l.color)) at = N.toHsv(l.color);
    dot.hidden = !solid; put(); hue.setAttribute('aria-valuenow', Math.round(at[0] * 360)); hue.setAttribute('aria-valuetext', `Ton ${Math.round(at[0] * 360)} derece, doygunluk yüzde ${Math.round(at[1] * 100)}`);
    const c = l.color, vals = solid ? [N.hex(c), ...c.map(v => Math.round(v * 255))] : ['', '', '', '']; codes.forEach((f, i) => { f.placeholder = i ? Math.round(c[i - 1] * 255) : N.hex(c); if (f !== document.activeElement) f.value = vals[i]; });
    effects.forEach((b, i) => { b.setAttribute('aria-checked', String(i === l.style)); b.tabIndex = i === l.style || (l.style < 0 || l.style > 11) && !i ? 0 : -1; });
    period.hidden = !uses.includes(l.style); period.set(l.period); swatches.hidden = !paints.includes(l.style); white.set(l.kelvin || 4000); paintSwatches(); run(play);
  };
  on('lamp', sync); on('shown', () => { sync(); all(); }); sync();
  return h('div', { class: 'three' }, h('div', { class: 'stack' }, h('h2', { class: 'sr' }, 'Renk'), hue, h('div', { class: 'codes' }, codes.map((f, i) => h('label', {}, names[i], f))), wrong, white),
    h('div', { class: 'stack' }, h('h2', { class: 'sr' }, 'Animasyonlar'), grid, swatches, period), h('div', { class: 'stack scene-col' }, h('h2', {}, 'Sahneler'), box, h('div', { class: 'line wide' }, name, save)));
}
function musicTab() {
  const style = N.styleOf('müzik ritmi'); let before = lamp.look, mood = 0, tune = 0, tempo = [];
  const power = live(toggle({ text: 'Müzik ritmi', change: v => { if (v) { before = lamp.look; setLook({ style, palette: N.MOODS[mood][1].map(N.rgb) }); } else setLamp({ look: { ...before } }); } }), el => el.set(lamp.look.style === style), 'lamp');
  const keys = ['bass', 'mid', 'high'], cans = keys.map(() => h('canvas', { 'aria-hidden': true })), spec = h('div', { class: 'spectrum', role: 'img', 'aria-label': 'Duyulan ses: bas, orta, tiz' }, cans.map((c, i) => h('div', {}, c, h('span', {}, ['Bas', 'Orta', 'Tiz'][i]))));
  let t = 0; const soft = keys.map(() => 0);
  // Three columns of LEDs, in the colours of the palette, as loud as what is heard.
  const beat = dt => {
    const w = cans[0].offsetWidth, hh = cans[0].offsetHeight; if (!w) return false; t += dt; const m = N.music.levels(t), pal = N.MOODS[mood][1], edge = N.token('--edge');
    keys.forEach((k, i) => { const v = calm() ? (media.playing ? 0.55 : 0) : m[k]; soft[i] = Math.max(v, soft[i] - dt * 1.4); const g = N.fit(cans[i], w, hh), n = Math.floor((hh + 4) / 12), p = (hh + 4) / n; for (let j = 0; j < n; j++) { const y = hh - (j + 1) * p + 4; g.beginPath(); g.roundRect(0.5, y + 0.5, w - 1, p - 5, 2); if ((j + 0.5) / n < soft[i]) { g.fillStyle = pal[i]; g.fill(); } else { g.strokeStyle = edge; g.globalAlpha = 0.5; g.stroke(); g.globalAlpha = 1; } } });
    return !calm() && (media.playing || soft.some(v => v > 0.01));
  };
  on('shown', () => run(beat)); on('media', () => run(beat)); on('theme', () => run(beat));
  const opts = (label, items, i0, change) => { const b = items.map(([n, d, c]) => h('button', { type: 'button', role: 'radio' }, h('span', {}, n), d && h('small', {}, d), c && chips(c))), el = h('div', { class: 'options', role: 'radiogroup', 'aria-label': label }, b); const set = i => b.forEach((x, j) => { x.setAttribute('aria-checked', String(i === j)); x.tabIndex = i === j ? 0 : -1; }); N.rove(b, i => { set(i); change(i); }, i0); set(i0); return el; };
  const bpm = h('output', { class: 'value huge' }, '120'), tap = btn('Ritme dokun', () => { const now = performance.now(); tempo = tempo.filter(x => now - x < 3000).concat(now); if (tempo.length > 2) bpm.textContent = Math.round(60000 / ((tempo.at(-1) - tempo[0]) / (tempo.length - 1))); });
  return h('div', { class: 'three' },
    h('div', { class: 'stack' }, h('div', { class: 'line', style: 'gap:12px 32px' }, power, choice({ label: 'Ses kaynağı', options: ['Bilgisayarın sesi', 'Mikrofon'], index: 0 })), spec, slider({ label: 'Duyarlılık', value: 60, prefix: '%' }), slider({ label: 'Yumuşatma', value: 40, prefix: '%' }), note('Ses yalnızca bellekte işlenir, kaydedilmez.')),
    h('div', { class: 'stack' }, h('h2', {}, 'Işığın tepkisi'), opts('Işığın tepkisi', N.REACTIONS, 0, i => { tune = i; })),
    h('div', { class: 'stack' }, h('h2', {}, 'Hazır palet'), opts('Hazır palet', N.MOODS.map(([n, c]) => [n, '', c]), 0, i => { mood = i; if (lamp.look.style === style) setLook({ palette: N.MOODS[i][1].map(N.rgb), style }); run(beat); }), h('h2', { style: 'margin-top:8px' }, 'Tempo'), h('div', { class: 'line' }, bpm, tap), note('Tempo için en az üç kez dokun.')));
}
function gameTab() {
  // Shows a reaction on the strip once, then gives the light back.
  let kept = null, timer = 0;
  const tryIt = g => { if (!lamp.linked) return; clearTimeout(timer); kept ??= { look: lamp.look, power: lamp.power }; setLamp({ power: true, look: { ...lamp.look, style: -1, kelvin: 0, color: N.rgb(g.color) } }); timer = setTimeout(() => { setLamp(kept); kept = null; }, 1400); };
  const list = h('div', { class: 'list' }, N.GAME.map(g => h('div', { class: 'react' }, h('i', { style: `background:${g.color}` }), h('div', {}, g.name, note(g.line)), lampOnly(btn('Dene', () => tryIt(g), 'plain', `${g.name} tepkisini dene`)), toggle({ label: g.name, value: g.on, change: v => { g.on = v; } }))));
  // The health bar and the limit on it: below the limit the red deepens, as the light would.
  let health = 64; const can = h('canvas', { 'aria-hidden': true }), hp = h('input', { type: 'range', min: 0, max: 100, value: health, 'aria-label': 'Can' }), lim = h('input', { type: 'range', min: 5, max: 90, step: 5, value: A.lowHealth, 'aria-label': 'Düşük can sınırı' });
  const box = h('div', { class: 'health' }, can, hp, lim), words = h('p', { class: 'quiet', role: 'status' });
  const paint = () => {
    const w = box.offsetWidth; if (!w) return false; const g = N.fit(can, w, 88), n = Math.floor((w + 4) / 12), p = (w + 4) / n, edge = N.token('--edge'), ink = N.token('--text'), low = health <= A.lowHealth;
    for (let i = 0; i < n; i++) { const on_ = (i + 0.5) / n * 100 <= health; g.beginPath(); g.roundRect(i * p + 0.5, 0.5, p - 5, 43, 2); if (on_) { g.fillStyle = low ? N.css(N.dim([0.96, 0.05, 0.08], 0.45 + 0.55 * health / Math.max(1, A.lowHealth))) : ink; g.fill(); } else { g.strokeStyle = edge; g.stroke(); } }
    const x = A.lowHealth / 100 * w; g.fillStyle = ink; g.fillRect(x - 1, 48, 2, 14); g.font = '500 13px "Geist Mono"'; g.textAlign = x > w - 40 ? 'right' : x < 40 ? 'left' : 'center'; g.fillText(`${A.lowHealth}`, x, 80);
    words.textContent = low ? `Can ${health}: ışık koyu kırmızıya iner.` : `Can ${health}: ışık değişmez.`; return false;
  };
  hp.addEventListener('input', () => { health = +hp.value; run(paint); }); lim.addEventListener('input', () => { setA({ lowHealth: +lim.value }); run(paint); });
  on('shown', () => run(paint)); on('theme', () => run(paint)); new ResizeObserver(() => run(paint)).observe(box);
  const cs = btn('CS2 bağlantısını kur', () => { cs.textContent = cs.textContent.includes('kur') ? 'Bağlantıyı kapat' : 'CS2 bağlantısını kur'; });
  return h('div', { class: 'two' }, h('div', { class: 'stack' }, live(toggle({ text: 'Oyun tepkileri', change: v => setA({ game: v }) }), el => el.set(A.game), 'assistant'), live(list, () => { list.style.opacity = A.game ? 1 : 0.5; }, 'assistant'), note('Ani parlamalar saniyede en çok 3 ile sınırlıdır. Ekran görüntüsü kaydedilmez ve bilgisayardan çıkmaz.')),
    h('div', { class: 'stack' }, h('h2', {}, 'Düşük can sınırı'), box, words, slider({ label: 'Geçiş yumuşaklığı', value: 50, prefix: '%' }),
      h('h2', { style: 'margin-top:16px' }, 'Ekran rengi'), choice({ label: 'Ekran rengi ne zaman izlensin', options: ['Yalnız oyunda', 'Her zaman'], index: 0 }), note('Her zaman: filmde ve masaüstünde de izler.'),
      h('h2', { style: 'margin-top:16px' }, 'Counter-Strike 2'), note('Kurulum, CS2 klasörüne gamestate_integration_lantern.cfg dosyasını yazar. Bu, Valve’ın resmi yöntemidir; oyunun başka dosyasına dokunulmaz.'), cs));
}
function planTab() {
  const mins = t => +t.slice(0, 2) * 60 + +t.slice(3), clock = m => `${String(Math.floor(m / 60)).padStart(2, '0')}:${String(m % 60).padStart(2, '0')}`;
  let picked = N.PLANS[0].id;
  const days = h('div', { class: 'days' }), list = h('div', { class: 'list' }), edit = h('div', { class: 'stack' });
  const today = (N.now().getDay() + 6) % 7;
  const drag = (stop, p) => {
    const track = () => stop.parentElement.getBoundingClientRect();
    stop.addEventListener('pointerdown', e => { stop.setPointerCapture(e.pointerId); picked = p.id; const r = track(); let last = p.time;
      const move = v => { const m = clamp(Math.round((v.clientX - r.left) / r.width * 1440 / 15) * 15, 0, 1425), t = clock(m); if (t !== last) { last = p.time = t; days.querySelectorAll(`[data-id="${p.id}"]`).forEach(x => { x.style.left = `${m / 14.4}%`; }); spans(); rows(); editor(); } };
      stop.addEventListener('pointermove', move); stop.addEventListener('pointerup', () => { stop.removeEventListener('pointermove', move); N.setPlan(); }, { once: true }); });
    stop.addEventListener('keydown', e => { const d = { ArrowLeft: -15, ArrowRight: 15 }[e.key]; if (!d) return; e.preventDefault(); picked = p.id; const day = stop.dataset.day; N.setPlan(p, { time: clock((mins(p.time) + d + 1440) % 1440) }); days.querySelector(`[data-id="${p.id}"][data-day="${day}"]`)?.focus(); });
    stop.addEventListener('click', () => { picked = p.id; rows(); editor(); marks(); });
  };
  const tracks = N.DAYS.map(() => h('div', { class: 'track' }));
  // From the last "on" until the next "off" the lamp is lit; a day begins with what the day before left.
  function spans() {
    let lit = false; const all = [];
    for (let round = 0; round < 2; round++) for (let d = 0; d < 7; d++) { let from = 0; const day = N.PLANS.filter(p => p.on && p.days[d]).sort((a, b) => mins(a.time) - mins(b.time)), own = []; for (const p of day) { const m = mins(p.time); if (p.act === 1) { if (lit) own.push([from, m]); lit = false; } else { if (!lit) from = m; lit = true; } } if (lit) own.push([from, 1440]); if (round) all.push(own); }
    tracks.forEach((t, d) => { t.querySelectorAll('.span').forEach(x => x.remove()); t.prepend(...all[d].map(([a, b]) => h('div', { class: 'span', style: `left:${a / 14.4}%;width:${(b - a) / 14.4}%` }))); });
  }
  const marks = () => days.querySelectorAll('.stop').forEach(x => x.classList.toggle('on', +x.dataset.id === picked));
  function week() {
    tracks.forEach((t, d) => { t.replaceChildren(...N.PLANS.filter(p => p.days[d]).map(p => { const s = h('button', { class: `stop ${p.on ? '' : 'off'}`, type: 'button', 'data-id': p.id, 'data-day': d, 'data-act': p.act, style: `left:${mins(p.time) / 14.4}%`, 'aria-label': `${N.DAYS[d]} ${p.time}, ${N.planText(p)}. Ok tuşları saati değiştirir.`, title: `${p.time} ${N.planText(p)}` }); drag(s, p); return s; })); if (d === today) t.append(h('div', { class: 'now', style: `left:${mins(N.hm()) / 14.4}%` })); });
    spans(); marks();
  }
  days.append(h('span'), h('div', { class: 'hours', 'aria-hidden': true }, [0, 6, 12, 18, 24].map(x => h('span', { style: `left:${x / 0.24}%` }, `${String(x).padStart(2, '0')}:00`))), ...N.DAYS.flatMap((d, i) => [h('span', { class: `name ${i === today ? 'now' : ''}` }, d), tracks[i]]));
  function rows() {
    list.replaceChildren(...(N.PLANS.length ? N.PLANS.map(p => h('div', { class: `when ${p.on ? '' : 'off'}` }, h('button', { class: 'at', type: 'button', 'aria-label': `${p.time} kaydını düzenle`, 'aria-pressed': p.id === picked, onclick: () => { picked = p.id; editor(); marks(); } }, p.time), h('div', { class: 'grow what' }, N.planText(p), note(N.daysText(p.days))), toggle({ label: `${p.time} ${N.planText(p)}`, value: p.on, change: v => N.setPlan(p, { on: v }) })))
      : [note('Kayıtlı zaman yok. Işığı belli saatlerde açıp kapatmak için zaman ekle.')]));
  }
  let edited = '';
  function editor() {
    const p = N.PLANS.find(x => x.id === picked); if (!p) { edited = ''; edit.replaceChildren(); return; }
    const key = `${p.id}${p.time}${p.act}${p.scene}${p.days}`; if (key === edited) return; edited = key;
    const time = field('Saat, örneğin 22:30', { class: 'field mono', value: p.time, maxlength: 5, style: 'width:72px', onchange: e => { const m = /^([01]?\d|2[0-3])[:.]([0-5]\d)$/.exec(e.target.value.trim()); if (m) N.setPlan(p, { time: `${m[1].padStart(2, '0')}:${m[2]}` }); else e.target.value = p.time; } });
    edit.replaceChildren(h('h2', {}, 'Zamanı düzenle'), h('div', { class: 'line' }, time, h('div', { class: 'daypick', role: 'group', 'aria-label': 'Günler' }, N.DAYS.map((d, i) => { const b = btn(d, () => { N.setPlan(p, { days: p.days.map((v, j) => j === i ? +!v : v) }); $('.daypick', edit).children[i].focus(); }); b.setAttribute('aria-pressed', String(!!p.days[i])); return b; }))),
      choice({ label: 'Yapılacak', options: N.ACTS, index: p.act, change: i => N.setPlan(p, { act: i, scene: p.scene ?? N.SCENES[0].name }) }), p.act === 2 ? h('div', { class: 'scenes' }, N.SCENES.slice(0, 5).map(s => { const b = h('button', { class: 'scene', type: 'button', 'aria-pressed': p.scene === s.name, onclick: () => N.setPlan(p, { scene: s.name }) }, chips(s.colors), s.name); if (p.scene === s.name) b.style.outline = '2px solid var(--text)'; return b; })) : '',
      btn('Sil', () => { N.dropPlan(p); picked = N.PLANS[0]?.id; edited = ''; editor(); }, 'plain', `${p.time} kaydını sil`));
  }
  const all = () => { week(); rows(); editor(); }; on('plan', all); all();
  return h('div', { class: 'plan' }, h('div', { class: 'stack', style: 'justify-items:stretch' }, days), h('div', { class: 'stack', style: 'justify-items:stretch' }, list, h('div', {}, btn('Zaman ekle', () => { N.addPlan({ time: '22:30' }); picked = N.PLANS.reduce((a, b) => b.id > a.id ? b : a).id; edited = ''; editor(); marks(); rows(); })), edit));
}
function deviceTab() {
  const b = live(btn('', () => lamp.linked ? N.unlink() : N.link()), el => { el.textContent = el.ariaLabel = lamp.linked ? 'Bağlantıyı kes' : lamp.linking ? 'Bağlanıyor…' : 'Bağlan'; }, 'lamp');
  const shown = [['Kırmızı', '#FF0000'], ['Yeşil', '#00FF00'], ['Mavi', '#0000FF']];
  const pads = lampOnly(h('div', { class: 'pads' }, shown.map(([n, c]) => live(h('button', { type: 'button', 'aria-label': `${n} göster`, onclick: () => setLook({ style: -1, color: N.rgb(c) }) }, h('i', { style: `background:${c};width:100%` }), h('span', {}, n)), el => el.setAttribute('aria-pressed', String(lamp.look.style < 0 && N.hex(lamp.look.color) === c)), 'lamp'))));
  return h('div', { class: 'two' }, h('div', { class: 'stack' }, h('div', { class: 'line wide' }, h('div', { class: 'grow' }, h('p', { class: 'big' }, N.LAMP_NAME), text('p', 'quiet', () => lamp.linked ? 'Bağlı' : lamp.linking ? 'Bağlanıyor' : 'Bağlı değil', 'lamp')), b), h('div', { class: 'rule wide' }), toggle({ text: 'Açılışta ışığı aç', value: true }), note('Uygulama başlayınca ışığa hemen bağlanır ve ışığı açar. Işık zaten açıksa rengi değişmez.'),
    h('div', { class: 'rule wide' }), h('h2', {}, 'Şerit ayarı'), note('Karanlıkta parlayan veya rengi ekrana uymayan şerit için altı kısa soru. Şeride bakarak cevaplarsın, sonunda ışık eski hâline döner.'), h('p', {}, 'Ayarlanmadı')),
  h('div', { class: 'stack' }, h('h2', {}, 'Kablo sırası'), note('Bir renk göster ve ışığa bak. Başka renk yanıyorsa sırayı değiştirip yeniden dene. Sıra kumandanın belleğine yazılır.'), pads, choice({ label: 'Kablo sırası', options: ['RGB', 'RBG', 'GRB', 'GBR', 'BRG', 'BGR'], index: 0 })));
}
function roomTab() {
  const box = h('div');
  // The desk of room.slint, with the light behind it.
  box.innerHTML = `<svg class="room" viewBox="-150 -34 440 174" preserveAspectRatio="xMidYMax slice" role="img" aria-label="Oda"><defs><radialGradient id="lit"><stop offset="0" stop-color="var(--glow)"/><stop offset=".56" stop-color="var(--glow)" stop-opacity=".3"/><stop offset="1" stop-color="var(--glow)" stop-opacity="0"/></radialGradient></defs>
  <path d="M-150 120h440v20h-440z" fill="var(--hover)"/><path d="M-150 120h440" stroke="var(--edge)" stroke-width=".5"/>
  <g class="light"><ellipse cx="50" cy="40" rx="104" ry="70" fill="url(#lit)"/><ellipse cx="120" cy="50" rx="72" ry="88" fill="url(#lit)" opacity=".7"/><ellipse cx="58" cy="118" rx="82" ry="20" fill="url(#lit)" opacity=".9"/></g>
  <g fill="var(--window)" stroke="var(--edge)" stroke-width=".6"><path d="M99 0h41v120H99zM102 24h35M102 48h35M102 71h35M102 95h35M2 76h23v44H2zM92 76h23v44H92zM0 67h117v9H0z"/><path d="M25 76h67v28H25z" fill="var(--hover)"/></g>
  <g fill="var(--line)" stroke="var(--edge)" stroke-width=".6"><rect x="28" y="33" width="45" height="26" rx="1"/><path d="M49 59h3v7h-3zM43 65h15v2H43zM73 60h32v3H73z"/><rect x="76" y="37" width="27" height="23" rx="1"/></g></svg>`;
  const svg = box.firstChild; let wait = 0;
  const paint = dt => { if (!svg.getBoundingClientRect().width) return false; if ((wait -= dt) < 0) { wait = 0.08; const c = N.colorAt(lamp.look, 0.5, 9, leds.time), m = Math.max(...c, 0.001); svg.style.setProperty('--glow', N.css(N.dim(c, 1 / m))); $('.light', svg).style.opacity = lamp.linked && lamp.power ? m * mix(0.2, 1, lamp.bright / 100) : 0; } return !calm() && lamp.linked && lamp.power && N.moves(lamp.look); };
  on('lamp', () => { wait = 0; run(paint); }); on('shown', () => { wait = 0; run(paint); });
  return h('div', {}, box, text('p', 'note', () => !lamp.linked ? 'Işık bağlı değil.' : lamp.power ? '' : 'Işık kapalı.', 'lamp'));
}

/* ---- Asistan */
const TRY = { voice: 'Işığı mavi yap', song: 'Bu şarkı ne?', weather: 'Yarın hava nasıl?', calendar: 'Bugün ne var?' };
let openTopic;
function keep(t) {
  const list = h('div', { class: 'steps' }), wrong = h('p', { class: 'note', role: 'status' }), inputs = t.labels.map((l, i) => field(l, { placeholder: t.places[i], maxlength: 200, style: i || t.labels.length === 1 ? 'flex:2 1 200px' : 'flex:1 1 120px' }));
  const paint = () => list.replaceChildren(...(A[t.list].length ? A[t.list].map(r => {
    const [a, b] = [].concat(r), drop = btn('Kaldır', () => { N.dropLine(t.list, r); paint(); }, 'plain', `${a}, kaldır`);
    if (t.list === 'routines') return h('div', { class: 'routine' }, h('b', {}, a), h('div', { class: 'line' }, btn('Çalıştır', () => N.doIt(a), '', `${a} rutinini çalıştır`), drop), h('ol', {}, b.split(',').map(s => h('li', {}, s.trim()))));
    return h('div', { class: 'item' }, h('span', { class: `elide grow ${b ? '' : 'mono'}` }, a), b && h('span', { class: 'grow elide quiet' }, b), drop);
  }) : [h('p', {}, t.empty)]));
  const add = () => { const bad = N.addLine(t.list, inputs.map(i => i.value.trim())); wrong.textContent = bad; if (bad) return inputs[0].focus(); inputs.forEach(i => { i.value = ''; }); paint(); };
  inputs.forEach(i => i.addEventListener('keydown', e => { if (e.key === 'Enter') add(); })); paint();
  return [list, h('div', { class: 'line wide' }, inputs, btn('Ekle', add)), wrong];
}
// How the chosen voice moves: speed packs the wave, pitch raises it. Dinle plays it through.
function voiceBox() {
  const can = h('canvas', { class: 'wave', role: 'img', 'aria-label': 'Sesin örnek dalgası' }); let at = 1;
  const paint = dt => { const w = can.offsetWidth; if (!w) return false; if (at < 1) at = calm() ? 1 : Math.min(1, at + dt / (2.6 * 100 / A.rate)); const g = N.fit(can, w, 72), n = Math.floor(w / 6), ink = N.token('--text'), dim = N.token('--edge'), long = 100 / A.rate; for (let i = 0; i < n; i++) { const x = i / n, inside = x < Math.min(1, long * 0.66), v = inside ? 0.1 + 0.9 * N.noise(x / long * 26, A.voiceName * 9) * (0.4 + 0.6 * N.noise(x / long * 6, 4)) * A.pitch / 110 : 0.03; const hh = Math.max(2, Math.min(72, v * 72)); g.fillStyle = at < 1 && x < at * Math.min(1, long * 0.66) ? ink : at >= 1 && inside ? ink : dim; g.beginPath(); g.roundRect(i * 6, 36 - hh / 2, 3, hh, 1.5); g.fill(); } return at < 1; };
  on('assistant', () => run(paint)); on('theme', () => run(paint)); new ResizeObserver(() => run(paint)).observe(can);
  return [pill('voiceName', N.VOICES, 'Ses'), can, slider({ label: 'Hız', value: A.rate, min: 70, max: 150, step: 5, prefix: '%', change: v => setA({ rate: v }) }), slider({ label: 'Ton', value: A.pitch, min: 80, max: 125, step: 5, prefix: '%', change: v => setA({ pitch: v }) }), btn('Dinle', () => { at = 0; run(paint); }, '', 'Seçili sesi dinle')];
}
function topicBody(t) {
  const out = [];
  if (t.flag) out.push(h('div', { class: 'switch' }, flag(t.flag, t.name, 'large'), text('span', 'state', () => A[t.flag] ? 'Açık' : 'Kapalı', 'assistant')));
  if (t.pick) out.push(pill(t.pick, t.options, t.name));
  out.push(h('p', { class: 'lead' }, t.note));
  if (t.id === 'voice') out.push(h('div', { class: 'list wide' }, h('div', { class: 'item' }, h('span', { style: 'width:120px' }, 'Tanıma'), h('span', { class: 'quiet' }, 'Whisper, ekran kartında')), h('div', { class: 'item' }, h('span', { style: 'width:120px' }, 'Yerel model'), h('span', { class: 'quiet' }, 'Qwen hazır; kuralların anlamadığı cümleleri o yorumlar.'))));
  if (t.id === 'speak') out.push(...voiceBox());
  if (t.accounts) out.push(...[['agy', 'agy'], ['claude', 'Claude']].map(([k, n]) => h('div', { class: 'item wide' }, h('span', { class: 'grow' }, n, text('span', 'quiet', () => A[k] ? ', giriş yapıldı' : ', giriş yapılmadı', 'assistant')), live(btn('', () => setA({ [k]: !A[k] })), el => { el.textContent = A[k] ? 'Çıkış yap' : 'Giriş yap'; el.ariaLabel = `${n}: ${el.textContent}`; }, 'assistant'))));
  if (t.list) out.push(...keep(t));
  if (t.text) out.push(h('label', { class: 'line wide' }, h('span', { style: 'width:72px' }, t.label), field(t.name, { class: t.mono ? 'field mono' : 'field', value: A[t.text], placeholder: t.place, style: 'flex:1', onchange: e => setA({ [t.text]: e.target.value.trim() }) })));
  if (t.id === 'mcp') out.push(h('p', {}, 'Henüz araç yok.'));
  if (t.id === 'memory' || t.id === 'log') {
    const rows = live(h('div', { class: 'list wide' }), el => { const show = t.id === 'memory' || A.log; el.replaceChildren(...(show && N.DIARY.length ? N.DIARY.slice(-5).reverse().map(e => h('div', { class: 'item' }, h('span', { class: 'mono quiet', style: 'width:48px' }, N.hm(e.at)), h('span', { class: 'grow elide' }, e.heard), h('span', { class: 'grow elide quiet' }, e.said))) : [h('p', { class: 'quiet' }, t.id === 'log' && !A.log ? 'Kayıt kapalı ve boş.' : 'Henüz kayıt yok. Bir komut söyleyince burada görünür.')])); }, 'diary', 'assistant');
    out.push(rows, wipe(t.id === 'memory' ? 'Hepsini sil' : 'Kaydı sil', t.id === 'memory' ? 'Hafızayı silmeyi onayla' : 'Komut kaydını silmeyi onayla', () => { N.DIARY.length = 0; N.emit('diary'); }));
  }
  if (TRY[t.id]) out.push(h('div', { class: 'line' }, btn(`"${TRY[t.id]}"`, () => N.talk(TRY[t.id].replace('?', '').toLocaleLowerCase('tr')), '', `Söyle: ${TRY[t.id]}`)));
  return out;
}
function assistantPage() {
  const here = h('div', { class: 'here' }), rows = N.TOPICS.map((t, i) => h('button', { type: 'button', onclick: () => show(i) }, h('span', { class: 'elide' }, t.name), text('span', 'v elide', () => t.value(), 'assistant'))), index = h('div', { class: 'index', role: 'group', 'aria-label': 'Asistan konuları' }, here, rows), detail = h('div', { class: 'detail' }), page = h('div', {}, h('h1', { class: 'sr' }, 'Asistan'), index, detail);
  let at = -1;
  const place = () => { const b = rows[Math.max(0, at)]; here.style.height = `${b.offsetHeight}px`; here.style.transform = `translateY(${b.offsetTop}px)`; };
  const show = (i, quiet) => {
    if (i !== at) {
      const down = i > at; at = i; rows.forEach((b, j) => { if (i === j) b.setAttribute('aria-current', 'true'); else b.removeAttribute('aria-current'); });
      const body = h('div', { class: 'stack' }, h('div', { class: 'backrow' }, btn('Tüm konular', () => { page.classList.remove('deep'); rows[at].focus(); }, 'plain')), h('h1', { tabindex: -1 }, N.TOPICS[i].name), topicBody(N.TOPICS[i])); detail.replaceChildren(body); detail.scrollTop = 0;
      if (!calm() && !quiet) body.animate([{ clipPath: down ? 'inset(0 0 100% 0)' : 'inset(100% 0 0 0)' }, { clipPath: 'inset(-8px -40px -8px -8px)' }], { duration: 420, easing: 'cubic-bezier(0.16,1,0.3,1)' });
      place();
    }
    if (!quiet) page.classList.add('deep');
  };
  index.addEventListener('keydown', e => { const i = rows.indexOf(document.activeElement), d = { ArrowDown: 1, ArrowUp: -1 }[e.key]; if (i >= 0 && d) { e.preventDefault(); const n = (i + d + rows.length) % rows.length; rows[n].focus(); show(n); } });
  openTopic = id => show(N.TOPICS.findIndex(t => t.id === id)); show(0, true); on('shown', place); new ResizeObserver(place).observe(index);
  return page;
}

/* ---- Medya */
function mediaPage() {
  const cover = N.cover(480); cover.dataset.fly = 'cover';
  const mute = (label, get, set) => live(iconBtn('speaker', label, set), el => { setGlyph(el, get() ? 'muted' : 'speaker'); el.ariaLabel = el.title = `${label} ${get() ? 'sesini aç' : 'sesini kapat'}`; }, 'media');
  const id = field('Spotify Client ID', { class: 'field mono', placeholder: '32 karakter', maxlength: 32, style: 'flex:1' }), state = h('p', { role: 'status' }, 'Durum: Kurulmadı.'), lists = h('div', { class: 'wide' });
  const join = btn('Bağlan', () => {
    if (join.textContent === 'Bağlantıyı kes') { join.textContent = 'Bağlan'; state.textContent = 'Durum: Bağlı değil.'; lists.replaceChildren(); return; }
    if (!/^[0-9a-z]{32}$/i.test(id.value)) { state.textContent = 'Client ID 32 harf ve rakamdan oluşur.'; id.focus(); return; }
    join.textContent = 'Bağlantıyı kes'; state.textContent = 'Durum: Bağlı.'; const c = N.CHECKS.find(x => x.id === 'spotify'); Object.assign(c, { state: 0, line: 'Bağlı.' }); N.emit('check');
    lists.replaceChildren(...['Örnek liste bir', 'Örnek liste iki'].map((n, i) => h('div', { class: 'item' }, h('span', { class: 'grow elide' }, n), btn('Çal', () => { setMedia({ at: i, pos: 0, playing: true }); N.emit('track'); }, 'plain', `${n} listesini çal`))));
  });
  return h('div', {}, h('h1', { class: 'sr' }, 'Medya'), h('section', { class: 'play', 'aria-label': 'Şimdi çalıyor' }, cover, h('div', { class: 'words' }, songTitle(), songBy()), N.transport(), N.seek()),
    h('div', { class: 'media-side' }, h('section', {}, h('h2', {}, 'Ses'), h('div', { class: 'mixer' }, h('div', { class: 'mix' }, volumeBar('tall'), mute('Bilgisayarın', () => media.muted, () => setMedia({ muted: !media.muted }))),
      media.apps.map(a => h('div', { class: 'mix' }, fill({ label: a.name, size: 'small', get: () => a.percent, set: v => { Object.assign(a, { percent: v, muted: false }); N.emit('media'); }, off: () => a.muted && 'Sessiz', events: ['media'] }), mute(a.name, () => a.muted, () => { a.muted = !a.muted; N.emit('media'); }))))),
    h('section', { class: 'stack' }, h('h2', { style: 'margin:0' }, 'Spotify'), h('div', { class: 'line wide' }, h('span', {}, 'Client ID'), id, join), state, lists, note('Çalma kontrolü Premium ister. Anahtarlar bu Windows hesabına şifreli saklanır.'))));
}

/* ---- Sistem: the way of a sentence through Nyx, and what stands around it */
const WAY = ['mic', 'hear', 'speech', 'ai', 'reply'];
function systemPage() {
  const line = h('h1', { role: 'status' }), rows = new Map(); let busy = false;
  const make = c => { const way = WAY.includes(c.id), el = h('div', { class: way ? 'node' : 'part', role: 'listitem' }, h('span', { class: 'sign' }), way && h('i'), h('b', {}, c.name), h('p')); rows.set(c.id, el); return el; };
  const fillRow = (c, fresh) => {
    const el = rows.get(c.id), sign = $('.sign', el), was = el.dataset.s; el.classList.remove('wait'); el.dataset.s = sign.dataset.s = c.state; el.setAttribute('aria-label', `${c.name}, ${N.WORDS[c.state]}. ${c.line}`);
    if (fresh || was !== String(c.state)) { sign.replaceChildren(glyph(c.state)); N.draw(sign); }
    $('p', el).textContent = c.line; let b = $('.btn', el); if (!c.action) b?.remove(); else { if (!b) { b = btn('', () => solve(c.id)); el.append(b); } b.textContent = c.action; b.ariaLabel = `${c.name}: ${c.action}`; b.disabled = !!c.busy; }
  };
  const way = h('div', { class: 'path', role: 'list', 'aria-label': 'Bir cümlenin yolu' }, WAY.map(id => make(N.CHECKS.find(c => c.id === id)))), around = h('div', { class: 'around', role: 'list', 'aria-label': 'Kontrol sonuçları' });
  const rest = () => N.CHECKS.filter(c => !WAY.includes(c.id)); rest().forEach(c => around.append(make(c)));
  const sort = () => flip(() => around.children, () => around.append(...rest().sort((a, b) => [2, 1, 0, 3][a.state] - [2, 1, 0, 3][b.state]).map(c => rows.get(c.id))));
  N.CHECKS.forEach(c => fillRow(c, true)); sort(); line.textContent = N.verdict();
  const again = btn('Yeniden bak', async () => {
    if (busy) return; busy = true; again.textContent = 'Bakılıyor…'; line.textContent = 'Bakılıyor…';
    for (const el of rows.values()) { el.classList.add('wait'); el.dataset.s = 3; const s = $('.sign', el); s.dataset.s = 3; s.replaceChildren(glyph('idle')); $('.btn', el)?.remove(); }
    // The check runs along the way and stops nowhere; a gap in the line stays a gap.
    for (const id of [...WAY, ...rest().map(c => c.id)]) { const c = N.CHECKS.find(x => x.id === id); await new Promise(r => setTimeout(r, calm() ? 0 : WAY.includes(id) ? 260 : 90)); fillRow(c, true); const i = $('i', rows.get(id)); if (i && !c.state && !calm()) i.animate([{ transform: 'none', clipPath: 'inset(0 100% 0 0)' }, { transform: 'none', clipPath: 'inset(0)' }, { transform: 'none', opacity: 0 }], { duration: 700, easing: 'cubic-bezier(0.16,1,0.3,1)' }); }
    busy = false; again.textContent = 'Yeniden bak'; line.textContent = N.verdict(); sort();
  });
  on('check', () => { if (busy) return; N.CHECKS.forEach(c => fillRow(c)); sort(); line.textContent = N.verdict(); });
  const copy = btn('Raporu kopyala', async () => { try { await navigator.clipboard.writeText(`Nyx 0.2.0 kontrolü\n${N.CHECKS.map(c => `${c.name}: ${N.WORDS[c.state]}. ${c.line}`).join('\n')}`); copy.textContent = 'Kopyalandı'; } catch { copy.textContent = 'Kopyalanamadı'; } setTimeout(() => { copy.textContent = 'Raporu kopyala'; }, 2000); });
  let has = false, armed = false; const state = h('p', { role: 'status' }, 'Güvenlik kodu yok. Kübra kapalı.'), code = h('input', { class: 'field', type: 'password', autocomplete: 'off', placeholder: 'Yeni kod', 'aria-label': 'Güvenlik kodu' });
  const kubra = toggle({ text: 'Kübra', change: v => { armed = v; paint(); } });
  const paint = () => { kubra.disabled = !has; state.textContent = `${has ? 'Güvenlik kodu kayıtlı.' : 'Güvenlik kodu yok.'} Kübra ${armed ? 'açık' : 'kapalı'}.`; };
  const save = () => { if (!/^[\p{L}\d]{4,}$/u.test(code.value)) { state.textContent = 'En az 4 harf ya da rakam yaz.'; code.focus(); return; } code.value = ''; has = true; paint(); };
  code.addEventListener('keydown', e => { if (e.key === 'Enter') save(); }); paint();
  const audit = live(h('div', { class: 'list wide' }), el => { const l = N.DIARY.filter(e => e.about === 'ask' && e.said !== 'Onay istendi.'); el.replaceChildren(...(l.length ? l.slice(-4).reverse().map(e => h('div', { class: 'item' }, h('span', { class: 'mono quiet', style: 'width:48px' }, N.hm(e.at)), h('span', { class: 'grow' }, e.heard), h('span', { class: 'quiet' }, e.said))) : [h('p', { class: 'quiet' }, 'Kayıt yok.')])); }, 'diary');
  return h('div', {}, h('div', { class: 'verdict' }, line, h('div', { class: 'line', style: 'flex-wrap:nowrap' }, again, copy)), way, around,
    h('div', { class: 'two rule', style: 'padding-top:28px' }, h('div', { class: 'stack' }, h('h2', {}, 'Kübra'), note('"Kübra" deyince bilgisayar yönetimi modu dinler. Her işlem adada basılı tutarak onaylanır; kod hiçbir yere gitmez.'), h('div', { class: 'line' }, kubra, state), h('div', { class: 'line' }, code, btn('Kodu kaydet', save)), btn('Geçici dosyaları temizle', () => N.ask('clean'), '', 'Kübra: geçici dosyaları temizle, adada onay ister')),
      h('div', { class: 'stack' }, h('h2', {}, 'Kök klasör'), field('Kök klasör', { class: 'field mono wide', placeholder: 'C:\\Kullanıcılar\\sen\\Lutheus Manage' }), note('Dosya açma, listeleme, çalıştırma ve silme yalnız bu klasörün içinde çalışır.'), h('h2', { style: 'margin-top:8px' }, 'Denetim günlüğü'), audit)));
}

/* ---- Pano */
const settingRow = (key, name, line, inner) => { const extra = inner && h('div', { class: 'inner' }, inner); return h('div', { class: 'setting' }, live(toggle({ text: name, change: v => setA({ [key]: v }) }), el => { el.set(A[key]); if (extra) extra.hidden = !A[key]; }, 'assistant'), note(line), extra); };
function clipPage() {
  const find = field('Pano geçmişinde ara', { placeholder: 'Ara', style: 'width:100%;height:40px' }), list = h('div', { class: 'clip-list', role: 'listbox', 'aria-label': 'Pano geçmişi' }), out = h('p', { class: 'shown' }), from = h('p', { class: 'quiet' });
  let at = 0, seen = []; const code = t => /^(https?:|[a-z]:\\|#[0-9a-f]{6}$)/i.test(t), color = h('i', { style: 'display:block;width:100%;height:64px;border-radius:8px' });
  const pick = i => { at = clamp(i, 0, Math.max(0, seen.length - 1)); const c = seen[at]; [...list.children].forEach((b, j) => { b.setAttribute?.('aria-selected', String(j === at)); b.tabIndex = j === at ? 0 : -1; }); out.textContent = c?.text ?? ''; out.classList.toggle('mono', !!c && code(c.text)); from.textContent = c ? `${c.app}, ${c.ago < 60 ? `${c.ago} dakika` : `${Math.round(c.ago / 60)} saat`} önce` : ''; color.hidden = !c || !/^#[0-9a-f]{6}$/i.test(c.text); if (!color.hidden) color.style.background = c.text; };
  const use = () => { const c = seen[at]; if (!c) return; navigator.clipboard?.writeText(c.text).then(() => { copy.textContent = 'Kopyalandı'; }, () => { copy.textContent = 'Kopyalanamadı'; }); setTimeout(() => { copy.textContent = 'Kopyala'; }, 1600); };
  const paint = () => { const q = N.fold(find.value); seen = N.CLIPS.filter(c => !q || N.fold(c.text).includes(q)); list.replaceChildren(...(seen.length ? seen.map((c, i) => h('button', { class: 'clip', type: 'button', role: 'option', onclick: () => pick(i), ondblclick: use }, h('span', { class: `elide ${code(c.text) ? 'mono' : ''}` }, c.text.replace(/\n/g, ', ')), h('time', {}, N.hm(new Date(+N.now() - c.ago * 6e4))), h('small', {}, c.app))) : [h('p', { class: 'quiet', style: 'padding:8px 12px' }, q ? `"${find.value}" geçmişte yok.` : 'Henüz kopyalanan bir şey yok.')])); pick(0); };
  const copy = btn('Kopyala', use, 'primary');
  find.addEventListener('input', paint); for (const el of [find, list]) el.addEventListener('keydown', e => { const d = { ArrowDown: 1, ArrowUp: -1 }[e.key]; if (d) { e.preventDefault(); pick(at + d); if (el === list) list.children[at].focus(); } else if (e.key === 'Enter' && el === find) use(); });
  paint();
  return h('div', {}, h('h1', {}, 'Pano'), h('div', {}, find, list, h('div', { style: 'padding-top:12px' }, wipe('Temizle', 'Pano geçmişini silmeyi onayla', () => { N.CLIPS.length = 0; paint(); }))),
    h('div', { class: 'stack' }, out, color, h('div', { class: 'line wide' }, copy, from), h('div', { class: 'wide', style: 'margin-top:16px' }, settingRow('clip', 'Pano geçmişi ve ekrandan metin', 'Kopyaladığın son 50 metni tutar. Yalnız bellekte durur; diske yazılmaz, kapatınca silinir.', h('div', { class: 'line' }, h('kbd', {}, 'Win+Alt+V'), 'geçmişi açar', h('kbd', {}, 'Win+Alt+O'), 'ekrandaki yazıyı okur')), settingRow('clipPause', 'Duraklat', 'Duraklatınca yeni kopyalar eklenmez. Nyx yeniden açılınca devam eder.'), settingRow('clipPaste', 'Seçince yapıştır', 'Geçmişten seçilen metin, önceki pencereye Ctrl+V ile yapıştırılır.'),
      h('div', { class: 'setting' }, h('label', { for: 'exclude', style: 'padding-bottom:6px' }, 'Hariç programlar'), field('Hariç programlar', { id: 'exclude', class: 'field mono', placeholder: 'KeePass.exe, Bitwarden.exe', style: 'width:100%' }), h('p', { class: 'quiet', style: 'font-size:13px' }, 'Bu programlardan kopyalananlar alınmaz; virgülle ayır.')))));
}

/* ---- Ayarlar */
function nightBar() {
  const axis = h('div', { class: 'axis' }), box = h('div', { class: 'night' }, axis, h('div', { class: 'hours', 'aria-hidden': true }, [0, 6, 12, 18, 24].map(x => h('span', { style: `left:${x / 0.24}%` }, `${String(x).padStart(2, '0')}:00`))));
  const hour = v => `${String(v).padStart(2, '0')}:00`, words = h('p', { class: 'value huge' });
  const ends = [['quietFrom', 'Sessizlik başı'], ['quietTo', 'Sessizlik sonu']].map(([key, label]) => {
    const b = h('button', { type: 'button', role: 'slider', 'aria-label': label, 'aria-valuemin': 0, 'aria-valuemax': 23 }), set = v => setA({ [key]: (v + 24) % 24 });
    b.addEventListener('pointerdown', e => { b.setPointerCapture(e.pointerId); b.focus(); }); b.addEventListener('pointermove', e => { if (!b.hasPointerCapture(e.pointerId)) return; const r = axis.getBoundingClientRect(), v = clamp(Math.round((e.clientX - r.left) / r.width * 24), 0, 23); if (v !== A[key]) set(v); });
    b.addEventListener('keydown', e => { const d = { ArrowLeft: -1, ArrowDown: -1, ArrowRight: 1, ArrowUp: 1 }[e.key]; if (d) { e.preventDefault(); set(A[key] + d); } });
    live(b, () => { b.style.left = `${A[key] / 0.24}%`; b.setAttribute('aria-valuenow', A[key]); b.setAttribute('aria-valuetext', hour(A[key])); }, 'assistant'); box.append(b); return b;
  });
  live(axis, () => { const a = A.quietFrom / 0.24, z = A.quietTo / 0.24, part = (l, r) => h('i', { style: `left:${l}%;width:${r - l}%` }); axis.replaceChildren(...(a === z ? [] : a < z ? [part(a, z)] : [part(0, z), part(a, 100)])); words.textContent = a === z ? '' : `${hour(A.quietFrom)} ${hour(A.quietTo)}`; }, 'assistant');
  return [box, live(h('p', { class: 'note' }), el => { el.textContent = A.quietFrom === A.quietTo ? 'Başlangıç ve bitiş aynı: sessiz saat yok.' : `${hour(A.quietFrom)} ile ${hour(A.quietTo)} arasında uyarı gelmez.`; }, 'assistant')];
}
function settingsPage() {
  const mascots = h('div', { class: 'mascots', role: 'radiogroup', 'aria-label': 'Maskot' }), cards = N.MASCOTS.map((n, i) => { const f = faceOf(76, () => i === A.mascot ? nyx.mood : 'idle'); f.girl = !!i; f.style.pointerEvents = 'none'; return h('button', { type: 'button', role: 'radio' }, h('div', { class: 'stage' }, f), n); });
  mascots.append(...cards); N.rove(cards, i => setA({ mascot: i }), 0); live(mascots, () => cards.forEach((b, i) => { b.setAttribute('aria-checked', String(i === A.mascot)); b.tabIndex = i === A.mascot ? 0 : -1; }), 'assistant');
  return h('div', {}, h('h1', {}, 'Ayarlar'),
    h('div', {}, settingRow('island', 'Dinamik ada', 'Ekranın üstünde medya, sistem ve ışık özeti. Tam ekran uygulamalarda gizlenir.'), h('div', { class: 'setting' }, h('p', { style: 'padding-bottom:8px' }, 'Maskot'), mascots, h('p', { class: 'note', style: 'margin:8px 0 0' }, 'Nyx kız seçiliyken sesli komutta ekrana iner, söylediğini ve cevabını gösterir.')), settingRow('boot', 'Windows ile başlat', 'Pencere açılmadan bildirim alanında başlar.')),
    h('div', {}, settingRow('quiet', 'Sessiz saatler', 'Bu saatlerde uyarı gelmez.', nightBar()), settingRow('warn', 'Uyarılar', 'Disk dolunca, bellek azalınca ya da ekran kartı ısınınca Nyx söyler. Dinlerken, oyunda ve tam ekranda bekler.', slider({ label: 'Günde en çok', min: 1, max: 10, value: A.perDay, change: v => setA({ perDay: v }) })), settingRow('saves', 'Oyun kapanınca yedekle', 'Oyun kayıtlarını, oyun kapandıktan 10 saniye sonra senin kurduğun Ludusavi yedekler.')));
}

/* ---- The window */
const PAGES = [['Hub', hubPage, 'hub'], ['Işık', lightPage, 'light'], ['Asistan', assistantPage, 'assist'], ['Medya', mediaPage, 'media'], ['Sistem', systemPage, 'system'], ['Pano', clipPage, 'clips'], ['Ayarlar', settingsPage, 'prefs']];
const tabs = PAGES.map(([n]) => h('button', { type: 'button' }, n)), pages = $('.pages');
pages.append(...tabs); const place = N.mark(pages, tabs, 8);
const wrong = live(h('span', { class: 'count' }), el => { const n = N.troubles().length; el.textContent = n || ''; tabs[4].setAttribute('aria-label', n ? `Sistem, ${n} sorun` : 'Sistem'); }, 'check'); pages.append(wrong);
new ResizeObserver(() => { wrong.style.top = `${tabs[4].offsetTop}px`; }).observe(pages);
$('.sample').append(N.themeBtn());
const views = PAGES.map(([, make, cls]) => { const el = make(); el.classList.add('page', cls); el.hidden = true; main.append(el); return el; });
let here = -1;
function go(i) {
  if (i === here) return;
  const from = here >= 0 && $('[data-fly]', views[here]), was = from && from.getBoundingClientRect(); here = i;
  tabs.forEach((b, j) => { if (i === j) b.setAttribute('aria-current', 'page'); else b.removeAttribute('aria-current'); views[j].hidden = i !== j; });
  place(i); wrong.classList.toggle('on', i === 4); tabs[i].scrollIntoView({ block: 'nearest', inline: 'nearest' });
  main.scrollTop = 0; open.to(i === 1 ? 1 : 0); run(drawStrip); N.emit('shown');
  // The cover is one thing on Hub and on Medya: it travels between them.
  const to = $('[data-fly]', views[i]);
  if (was && to && !calm()) { const r = to.getBoundingClientRect(), x = new Spring(was.left - r.left, 260, 30), y = new Spring(was.top - r.top, 260, 30), s = new Spring(was.width / r.width, 260, 30, 0.001); x.to(0); y.to(0); s.to(1); to.style.transformOrigin = '0 0'; const step = dt => { const m = [x.step(dt), y.step(dt), s.step(dt)].some(Boolean); to.style.transform = m ? `translate(${x.value}px, ${y.value}px) scale(${s.value})` : ''; return m; }; step(0); run(step); }
  history.replaceState(null, '', `${location.search}#${i}`);
}
Ada.go = go;
tabs.forEach((b, i) => b.addEventListener('click', () => go(i)));
pages.addEventListener('keydown', e => { const i = tabs.indexOf(document.activeElement), d = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key]; if (d && i >= 0) { e.preventDefault(); const n = (i + d + tabs.length) % tabs.length; tabs[n].focus(); go(n); } });
main.addEventListener('scroll', () => run(drawStrip)); // the light shortens as its page goes up under it
measure(); const [, start, sub] = /^#(\d)(?:\.(\d))?/.exec(location.hash) ?? [, 0]; go(PAGES[+start] ? +start : 0); if (sub) showTab(+sub);
open.jump(open.target); Ada.start(); if (lamp.linked) slack.jump(0); N.emit('lamp'); N.emit('assistant');
