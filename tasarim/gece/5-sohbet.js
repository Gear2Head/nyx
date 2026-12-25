'use strict';
const { h, on, lamp, setLamp, setLook, media, setMedia, A, setA, calm, clamp, Spring, run, fold } = N;
const $ = (s, el = document) => el.querySelector(s), $$ = (s, el = document) => [...el.querySelectorAll(s)];
const thread = $('#thread'), stay = $('#stay'), field = $('#field'), mirror = $('#mirror');
const say = text => { $('#live').textContent = text; };
const lower = s => s.toLocaleLowerCase('tr');
const same = (a, b) => fold(a) === fold(b);

/* ---------- Words that travel. One place keeps every word's spring; whatever moves a word goes through reflow. ---------- */
const flights = new Map(); // word -> { x, y, s, land }
function motion(dt) {
  for (const [t, f] of flights) {
    const more = [f.x.step(dt), f.y.step(dt), f.s.step(dt)].some(Boolean);
    if (f.land && Math.abs(f.x.value) + Math.abs(f.y.value) < 10) { const land = f.land; f.land = null; land(); }
    if (!more || !t.isConnected) { flights.delete(t); t.style.transform = ''; t.classList.remove('fly'); f.land?.(); continue; }
    t.style.transform = `translate(${f.x.value.toFixed(2)}px, ${f.y.value.toFixed(2)}px) scale(${f.s.value.toFixed(4)})`;
  }
  return flights.size > 0;
}
const words = () => [...$$('.t', thread), ...$$('.t', stay)];
const spot = t => { const r = t.getBoundingClientRect(); return { x: r.left, y: r.top, h: r.height }; };
// Changes the text, then lets every word travel from where it was seen to where it now belongs. `from` gives words another origin.
function reflow(change, from) {
  const seen = new Map();
  if (!calm()) for (const t of words()) { const p = spot(t); if (p.h && p.y > -200 && p.y < innerHeight + 200) seen.set(t, p); }
  change();
  dirty();
  if (calm()) { from?.forEach(o => o.land?.()); return; }
  const place = words().map(t => [t, spot(t)]);
  for (const [t, p] of place) {
    if (!p.h) continue;
    const f = flights.get(t), start = from?.get(t) ?? seen.get(t);
    if (!start) { if (!t.dataset.met && !t.classList.contains('wait')) t.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180, easing: 'ease-out' }); t.dataset.met = 1; continue; }
    t.dataset.met = 1;
    const x = p.x - (f?.x.value ?? 0), y = p.y - (f?.y.value ?? 0), hgt = p.h / (f?.s.value ?? 1), dx = start.x - x, dy = start.y - y, s = start.h / hgt;
    if (!f && Math.abs(dx) < 0.5 && Math.abs(dy) < 0.5 && Math.abs(s - 1) < 0.01) continue;
    const own = from?.has(t), k = own ? 150 : 340, c = own ? 23 : 35;
    const g = f ?? { x: new Spring(0, k, c, 0.1), y: new Spring(0, k, c, 0.1), s: new Spring(1, k, c, 0.001) };
    g.x.value = dx; g.y.value = dy; g.s.value = s; g.x.to(0, k, c); g.y.to(0, k, c); g.s.to(1, k, c);
    if (own) { g.land = start.land; t.classList.add('fly'); }
    t.style.transform = `translate(${dx}px, ${dy}px) scale(${s})`; flights.set(t, g);
  }
  if (flights.size) run(motion);
}

/* ---------- The lamp: a strip under the field and dashes under the words. While a word is in the air both keep the old light. ---------- */
const leds = new N.Leds(); let held = null;
const strip = $('#strip');
let rules = [], stale = true;
const dirty = () => { stale = true; run(light); };
function light(dt) {
  const more = leds.step(dt);
  if (stale) { stale = false; rules = $$('.t > canvas').map(c => ({ c, t: c.parentElement, w: c.offsetWidth, tone: c.tone, first: true })); light.ink = [N.token('--text'), N.token('--edge')]; }
  const w = strip.offsetWidth, n = Math.max(8, Math.floor((w + 4) / 12)), g = N.fit(strip, w, 6), [ink, edge] = light.ink, white = document.documentElement.dataset.theme === 'light';
  for (let i = 0; i < n; i++) {
    const x = (i + 0.5) / n, [c, l] = leds.at(x, i, Math.abs(x * 2 - 1)), px = i * (w + 4) / n, on_ = clamp(l * 8, 0, 1), b = 0.35 + 0.65 * leds.bright.value;
    g.fillStyle = edge; g.globalAlpha = 1 - on_; g.fillRect(px, 2, (w + 4) / n - 4, 2); g.globalAlpha = 1;
    if (on_) { g.fillStyle = N.css(c, (0.3 + 0.7 * l) * b * on_); g.beginPath(); g.roundRect(px, 0, (w + 4) / n - 4, 6, 1.5); g.fill(); }
  }
  let alive = false;
  for (const r of rules) {
    const lit = r.tone?.lit; if (lit) alive = true; else if (!r.first) continue;
    r.first = false; if (!r.w) continue;
    const g = N.fit(r.c, r.w, 4), n = Math.max(1, Math.round((r.w + 3) / 10)), step = (r.w + 3) / n, [a, b] = r.tone?.part ?? [0, 1], full = r.tone?.full ?? 1;
    for (let i = 0; i < n; i++) {
      const x = a + (b - a) * (i + 0.5) / n, on_ = x <= full + 0.001; let fill = on_ ? ink : edge;
      if (lit && on_) {
        const c = lit === true ? leds.at(x, i, Math.abs(x * 2 - 1)) : null, col = c ? c[0] : N.colorAt(lit, x, i * 3, leds.time), m = c ? c[1] : Math.max(...col, 0.001);
        if (!c || m > 0.02) { fill = N.css(c ? col : N.dim(col, 1 / m), 0.4 + 0.6 * m); if (white) { g.fillStyle = edge; g.fillRect(i * step, 3, step - 3, 1); } } else fill = edge;
      }
      g.fillStyle = fill; g.beginPath(); g.roundRect(i * step, 0, step - 3, 3, 1); g.fill();
    }
  }
  return more || (alive && !calm()) || stale;
}
new ResizeObserver(dirty).observe(document.body); on('theme', dirty); document.fonts?.ready.then(dirty);
on('lamp', () => { leds.sync(held ?? lamp.look); dirty(); });
function holdLight(old) { held = old; }
function letLight() { if (!held) return; held = null; leds.sync(); dirty(); }

/* ---------- What a sentence is made of ---------- */
const num = (label, value, change, o = {}) => ({ k: 'num', label, value, change, min: 0, max: 100, step: 1, before: 'yüzde ', ...o });
const flip = (label, value, texts, change, o = {}) => ({ k: 'flip', label, value, text: texts[value ? 0 : 1], change, ...o });
const pick = (label, index, options, change, o = {}) => ({ k: 'pick', label, index, options, change, ...o, text: options[index]?.text ?? o.text ?? '' });
const act = (text, click, o = {}) => ({ k: 'act', label: o.label ?? text, text, click, ...o });
const word = (text, cls) => ({ k: 'word', label: text, text, cls });
const input = (label, value, change, o = {}) => ({ k: 'input', label, value, change, ...o });
const onOff = (key, name) => flip(name, A[key], ['açık', 'kapalı'], v => setA({ [key]: v }));
const time = d => d.toLocaleTimeString('tr', { hour: '2-digit', minute: '2-digit' });
const hours = v => `${String(Math.floor(v / 60)).padStart(2, '0')}:${String(v % 60).padStart(2, '0')}`;

const solid = i => ({ ...lamp.look, style: -1, color: N.rgb(N.COLORS[i].hex) });
let kept = -1; // the effect to go back to from a single colour
let scene = -1, folderAsk = null, oops = '', asker = null, acting = null, kubra = '';
const effects = N.EFFECTS.map(([name], i) => ({ text: name, look: () => ({ ...lamp.look, style: i }) }));
const hueOf = () => N.toHsv(lamp.look.color);
const colorAt = () => N.COLORS.findIndex(c => c.hex === N.hex(lamp.look.color));

const S = {
  light() {
    if (lamp.linking) return ['Işığa bağlanıyorum…'];
    if (!lamp.linked) return ['Işık bağlı değil,', act('ışığı bağla', N.link), '.'];
    const power = flip('Işık', lamp.power, ['yanıyor', 'kapalı'], v => setLamp({ power: v }), { lit: true });
    if (!lamp.power) return ['Işık', power, '.'];
    const l = lamp.look, bright = num('Parlaklık', lamp.bright, v => setLamp({ bright: v }), { min: 1, lit: true });
    const turns = ['Döngü', 'Nefes', 'Gökkuşağı'].map(N.styleOf).includes(l.style);
    return l.style >= 0
      ? ['Işık', pick('Animasyon', l.style, effects, i => setLook({ style: i }), { lit: true }), 'ile', power, ', parlaklık', bright, ...(turns ? [', bir tur', num('Tur süresi', l.period, v => setLook({ period: v }), { min: 2, max: 120, before: '' }), 'saniye'] : []), '. İstersen', act('tek renk', () => { kept = l.style; setLook({ style: -1 }); }), 'yap.']
      : ['Işık', pick('Renk', colorAt(), N.COLORS.map((c, i) => ({ text: lower(c.name), look: () => solid(i) })), i => setLook({ style: -1, color: N.rgb(N.COLORS[i].hex) }), { lit: true, text: l.kelvin ? 'beyaz' : 'seçtiğin renkte' }), power, ', parlaklık', bright, '. İstersen', act('animasyon', () => setLook({ style: kept < 0 ? N.styleOf('Kutup ışığı') : kept })), 'başlat.'];
  },
  tone() {
    if (!lamp.linked) return [];
    const [a, s] = hueOf(), paint = (x, y) => setLook({ style: -1, color: N.hsv(clamp(x, 0, 0.9999), clamp(y, 0, 1), 1) });
    return ['Renk tonu', num('Renk tonu', Math.round(a * 360), v => paint(v / 360, Math.max(s, 0.02)), { max: 359, before: '' }), 'derece, doygunluk', num('Doygunluk', Math.round(s * 100), v => paint(a, v / 100)), ', beyaz tonu', num('Beyaz tonu', lamp.look.kelvin || 4000, v => setLook({ style: -1, color: N.kelvin(v), kelvin: v }), { min: 1800, max: 6500, step: 100, before: '', after: ' K' }), '.'];
  },
  scene: () => !lamp.linked ? ['Sahneler ışık bağlanınca uygulanır.'] : [pick('Sahne', scene, N.SCENES.map(s => ({ text: s.name, look: () => ({ ...lamp.look, style: 0, period: s.period, palette: s.colors.map(N.rgb) }) })), i => { scene = i; N.applyScene(N.SCENES[i]); }, { text: 'Bir sahne', cap: true }), scene < 0 ? 'seç.' : 'sahnesi uygulandı.'],
  music: () => [word(media.song.title), flip('Müzik', media.playing, ['çalıyor', 'duraklatıldı'], v => setMedia({ playing: v })), ', ses', media.muted ? flip('Ses', false, ['açık', 'kapalı'], () => setMedia({ muted: false })) : num('Ses düzeyi', media.volume, v => setMedia({ volume: v, muted: false })), '.', act('Önceki', () => { N.skip(-1); N.emit('track'); }, { label: 'Önceki parça' }), 'ya da', act('sonraki', () => { N.skip(1); N.emit('track'); }, { label: 'Sonraki parça' }), 'parçaya geçebilirsin.'],
  place: () => ['Şarkının', num('Şarkının yeri', Math.floor(media.pos), v => { media.pos = v; N.emit('second'); }, { max: media.song.total, before: '', shown: N.clock, step: 5 }), 'anındasın, tamamı', word(N.clock(media.song.total), 'm'), '. Söyleyen', word(media.song.artist), '.'],
  sound: () => media.apps.flatMap((a, i) => [a.name, flip(`${a.name} sesi`, !a.muted, ['açık', 'sessiz'], v => { a.muted = !v; N.emit('media'); }), ...(a.muted ? [] : [',', num(`${a.name} ses düzeyi`, a.percent, v => { a.percent = v; N.emit('media'); })]), i < 2 ? ';' : '.']),
  check() {
    const bad = N.troubles();
    if (!bad.length) return [N.verdict()];
    return bad.flatMap(c => [c.name, word(c.state === 2 ? 'çalışmıyor' : 'dikkat istiyor', c.state === 2 ? 'bad' : 'care'), ':', `${lower(c.line[0])}${c.line.slice(1)}`,
      ...(c.id === 'folders' && folderAsk && folderAsk === asker ? [input('Klasör yolu', '', addFolder, { place: 'C:\\Projects', wide: true, focus: true, mono: true }), act('ekle', () => addFolder($('input', folderAsk.el)?.value ?? '')), '.', oops && word(oops, 'oops')] : c.busy ? [] : [act(c.action, () => c.id === 'folders' ? (folderAsk = acting, refresh()) : N.act(c.id)), '.'])]).filter(Boolean);
  },
  day() {
    const next = [...N.EVENTS.map(e => ({ at: e.from, text: e.text })), ...N.REMIND.map(r => ({ ...r, drop: r }))].filter(e => e.at > N.now() && e.at < N.today(24)).sort((a, b) => a.at - b.at);
    return next.length ? ['Bugün', ...next.flatMap((e, i) => [word(time(e.at), 'm'), e.text + (e.drop ? '' : i < next.length - 1 ? ',' : ''), ...(e.drop ? ['(hatırlatma,', act('sil', () => { N.REMIND.splice(N.REMIND.indexOf(e.drop), 1); N.emit('timer'); }, { label: `${e.text} hatırlatmasını sil` }), i < next.length - 1 ? '),' : ')'] : [])]), 'var.'] : ['Bugün başka bir şey yok.'];
  },
  timers: () => N.TIMERS.length ? N.TIMERS.flatMap(t => [word(N.clock(Math.max(0, Math.ceil((t.at - N.now()) / 1000))), 'm'), `sonra ${t.does},`.replace(/ır,$|ar,$|er,$|ir,$/, m => m), act('iptal et', () => { N.TIMERS.splice(N.TIMERS.indexOf(t), 1); N.emit('timer'); }), '.']) : ['Bekleyen zamanlayıcı yok.'],
  addplan: () => [act('Yeni bir zaman', () => { N.addPlan({ time: '22:30' }); }, { label: 'Zaman ekle' }), 'da ekleyebilirsin.'],
  clip: () => ['Pano geçmişi', onOff('clip', 'Pano geçmişi'), ', yeni kopyalar', flip('Yeni kopyalar', !A.clipPause, ['ekleniyor', 'eklenmiyor'], v => setA({ clipPause: !v })), '.'],
  clipPaste: () => ['Seçince yapıştır', onOff('clipPaste', 'Seçince yapıştır'), '.'],
  clips: () => ['Son kopyan', act(N.CLIPS[0].text.length > 34 ? `${N.CLIPS[0].text.slice(0, 32)}…` : N.CLIPS[0].text, () => { N.CLIPS.push(N.CLIPS.shift()); refresh(); }, { label: 'Sonraki kopyayı göster' }), ', son 50 metin bellekte durur.'],
  exclude: () => ['Hariç programlar', input('Hariç programlar', A.exclude, v => setA({ exclude: v }), { place: 'KeePass.exe', wide: true, mono: true }), '.'],
  boot: () => ['Windows ile başlat', onOff('boot', 'Windows ile başlat'), '.'],
  island: () => ['Dinamik ada', onOff('island', 'Dinamik ada'), ', maskot', pick('Maskot', A.mascot, N.MASCOTS.map(text => ({ text })), i => setA({ mascot: i })), '.'],
  warn: () => ['Uyarılar', onOff('warn', 'Uyarılar'), ...(A.warn ? [', günde en çok', num('Günde en çok', A.perDay, v => setA({ perDay: v }), { min: 1, max: 10, before: '' })] : []), '.'],
  quiet: () => ['Sessiz saatler', onOff('quiet', 'Sessiz saatler'), ...(A.quiet ? [',', num('Sessizlik başı', A.quietFrom, v => setA({ quietFrom: v }), { max: 23, before: '', shown: v => hours(v * 60) }), 'ile', num('Sessizlik sonu', A.quietTo, v => setA({ quietTo: v }), { max: 23, before: '', shown: v => hours(v * 60) }), 'arası'] : []), '.'],
  game: () => ['Oyun tepkileri', onOff('game', 'Oyun tepkileri'), '.'],
  kubra: () => [N.approval ? 'Kübra onayını bekliyor, yanıtın yukarıda.' : kubra || 'Kübra onayı istendi.'],
};
for (const p of N.PLANS) S[`plan:${p.id}`] = () => planLine(p);
function planLine(p) {
  if (!N.PLANS.includes(p)) return [];
  const [a, b] = p.time.split(':').map(Number);
  return [num('Saat', a * 60 + b, v => N.setPlan(p, { time: hours(v) }), { max: 1435, step: 5, before: '', shown: hours }), `${N.planText(p)}, ${lower(N.daysText(p.days))},`, flip(`${p.time} kaydı`, p.on, ['açık', 'kapalı'], v => N.setPlan(p, { on: v })), '.'];
}
for (const t of N.TOPICS) S[`t:${t.id}`] = () => {
  if (t.id === 'speak') return ['Sesli yanıt', onOff('speak', t.name), ...(A.speak ? [', ses', pick('Ses', A.voiceName, N.VOICES.map(text => ({ text })), i => setA({ voiceName: i })), ', hız', num('Hız', A.rate, v => setA({ rate: v }), { min: 70, max: 150, step: 5 }), ', ton', num('Ton', A.pitch, v => setA({ pitch: v }), { min: 80, max: 125, step: 5 })] : []), '.'];
  if (t.flag) return [t.name, onOff(t.flag, t.name), '.'];
  if (t.pick) return [t.name, pick(t.name, A[t.pick], t.options.map(o => ({ text: lower(o) === 'kapalı' ? 'kapalı' : o })), i => setA({ [t.pick]: i })), '.'];
  if (t.accounts) return ['agy', 'claude'].flatMap((k, i) => [`${['agy', 'Claude'][i]} hesabı:`, act(A[k] ? 'çıkış yap' : 'giriş yap', () => setA({ [k]: !A[k] }), { label: `${['agy', 'Claude'][i]} hesabı, ${A[k] ? 'çıkış yap' : 'giriş yap'}` }), i ? '.' : ',']);
  if (t.text) return [t.name, 'için', lower(t.label), input(t.label, A[t.text], v => setA({ [t.text]: v }), { place: t.place, mono: t.mono, wide: t.mono }), '.'];
  if (t.list) return [`${t.name}:`, ...(A[t.list].length ? A[t.list].flatMap((r, i, all) => { const n = [].concat(r)[0]; return [`${n},`, act('kaldır', () => N.dropLine(t.list, r), { label: `${n}, kaldır` }), i < all.length - 1 ? ';' : '.']; }) : [t.empty]), act('Ekle', () => { adding = adding && adding === acting ? null : acting; oops = ''; refresh(); }, { label: `${t.name}, ekle` }), '.',
    ...(adding && adding === asker ? [...t.labels.map((l, i) => input(l, '', () => addTo(t), { place: t.places[i], wide: i > 0 || t.labels.length < 2, focus: !i, keep: true })), act('kaydet', () => addTo(t)), '.', oops && word(oops, 'oops')].filter(Boolean) : [])];
  return [`${t.name}: henüz araç yok.`];
};
let adding = null; // the sentence whose list is being added to
function addTo(t) { const v = t.labels.map(l => $(`input[aria-label="${l}"]`, adding.el)?.value.trim() ?? ''); oops = N.addLine(t.list, v); if (!oops) adding = null; else say(oops); refresh(); }
function addFolder(v) { oops = N.addLine('folders', [v.trim()]); if (!oops) { folderAsk = null; say('1 klasör seçili.'); } else say(oops); refresh(); }

// What the row under the field, or a name typed into it, brings.
const TOPICS = [['Işık', ['light', 'tone', 'scene']], ['Müzik', ['music', 'place']], ['Sesler', ['sound']], ['Kontrol', ['check'], 'long'], ['Zamanlama', () => [...N.PLANS.map(p => { S[`plan:${p.id}`] ??= () => planLine(p); return `plan:${p.id}`; }), 'addplan', 'day', 'timers'], 'long'], ['Asistan', ['t:voice', 't:speak', 't:talk', 't:song', '', 't:cloud', 't:accounts', 't:mcp', '', 't:sites', 't:folders', 't:routines', '', 't:weather', 't:calendar', 't:memory', 't:log'], 'long'], ['Pano', ['clip', 'clipPaste', '', 'clips', 'exclude'], 'long'], ['Ayarlar', ['boot', 'island', '', 'warn', 'quiet', '', 'game'], 'long'],
  ...N.TOPICS.map(t => [t.name, [`t:${t.id}`], '', t.note]), ['Sahneler', ['scene']], ['Oyun', ['game']], ['Sistem', ['check'], 'long'], ['Medya', ['music', 'place', 'sound'], 'long']];
const topicOf = text => { const q = fold(text).replace(/^nyx /, ''); return TOPICS.find(t => fold(t[0]) === q); };

/* ---------- A sentence on the page. The same one may stand in the talk and among the pinned; both follow the state. ---------- */
const all = new Set();
let openWord = null; // { sentence, label }
const t_ = (text, cls = '') => h('span', { class: `t ${cls}` }, text);
function rule(t, tone) { const c = h('canvas', { 'aria-hidden': true }); c.tone = tone; t.append(c); return t; }
const numText = p => (p.shown ? p.shown(p.value) : `${p.before}${p.value}${p.after ?? ''}`);
function digits(text) {
  return [...text].map(ch => { if (!/\d/.test(ch)) return ch; const col = h('i', { 'aria-hidden': true }, Array.from({ length: 10 }, (_, i) => h('u', {}, String(i)))); col.style.transform = `translateY(${-ch * 10}%)`; return h('span', { class: 'd' }, h('b', {}, '0'), col); });
}
class Sentence {
  constructor(id, note) { this.id = id; this.note = note; this.el = h('span', { class: 'sentence' }); this.make = S[id]; all.add(this); this.render(); }
  parts() { asker = this; return this.make().filter(p => p !== '' && p != null && p !== false); }
  // Words as a line, digits blurred: when this is unchanged no word has to move.
  shape(parts) { return parts.map(p => typeof p === 'string' ? p : `${p.k}:${p.label}:${p.k === 'num' ? numText(p).replace(/\d/g, '0') : p.k === 'input' ? '' : p.text}`).join('|') + (openWord?.sentence === this ? `>${openWord.label}` : ''); }
  get changed() { const parts = this.parts(); return this.shape(parts) !== this.was; }
  render() {
    const had = this.el.contains(document.activeElement) ? document.activeElement : null, label = had?.dataset.label, at = $$('[data-label]', this.el).indexOf(had);
    const values = new Map($$('input', this.el).map(i => [i.dataset.label, i.value]));
    const parts = this.now = this.parts(); this.was = this.shape(parts); this.text = parts.map(p => typeof p === 'string' ? p : p.k === 'num' ? numText(p) : p.text ?? '').join(' ').replace(/ ([.,;:)])/g, '$1');
    const old = new Map(); for (const e of this.lives ?? []) old.set(e.dataset.label, e);
    this.lives = []; this.fixed = []; const out = [];
    for (let i = 0; i < parts.length; i++) {
      const p = parts[i]; let tail = '';
      if (typeof p !== 'string') { const next = parts[i + 1], m = typeof next === 'string' && /^[.,;:)]+/.exec(next); if (m) { tail = m[0]; parts[i + 1] = next.slice(tail.length).trim(); } }
      if (typeof p === 'string') { if (p) out.push(...this.plain(p)); }
      else out.push(this.live(p, tail, old.get(p.label)));
    }
    this.el.replaceChildren(...out.flatMap(e => [e, ' ']));
    if (parts.length) this.hold();
    for (const i of $$('input', this.el)) if (values.get(i.dataset.label) && !i.value) i.value = values.get(i.dataset.label);
    const next = this.lives.find(e => e.dataset.label === label) ?? (had ? this.lives[Math.min(at, this.lives.length - 1)] : null);
    if (openWord?.sentence !== this) { const fresh = $$('input', this.el).find(i => 'focus' in i.dataset && !i.dataset.met); if (fresh) { fresh.dataset.met = 1; fresh.focus(); } else if (next) next.focus({ preventScroll: true }); else if (had) this.owed = true; }
    // The word that was pressed is gone for a moment: the keyboard waits for the sentence to come back.
    if (this.owed && this.lives[0]) { this.owed = false; if (document.activeElement === document.body) this.lives[0].focus({ preventScroll: true }); }
  }
  // The pin never stands alone on a line: it is tied to the last word.
  hold() {
    this.pinBtn ??= pinButton(this); const group = $$('.g', this.el).at(-1), last = $$('.t', this.el).at(-1);
    if (group?.contains(last)) { group.append(this.pinBtn); return; }
    const g = h('span', { class: 'g' }); last.replaceWith(g); g.append(last, this.pinBtn);
  }
  // Plain words keep their boxes from one version of the sentence to the next, so only what is new appears.
  plain(text) { return text.split(' ').filter(Boolean).map(w => { const e = $$('.t.p', this.el).find(x => x.textContent === w && !x.used); if (e) { e.used = true; queueMicrotask(() => { e.used = false; }); return e; } return t_(w, 'p'); }); }
  live(p, tail, was) {
    const texts = (p.k === 'num' ? numText(p) : p.text ?? '').split(' ').filter(Boolean), el = h('span', { class: `live ${p.k === 'act' ? 'do' : ''}`, 'data-label': p.label });
    if (p.k === 'word') { el.className = p.cls ?? ''; const boxes = texts.map(t => t_(t)); this.fixed.push(boxes[0]); el.append(...glue(boxes, tail)); return el; }
    if (p.k === 'input') {
      const f = h('input', { type: 'text', 'aria-label': p.label, 'data-label': p.label, 'data-focus': p.focus, placeholder: p.place, value: p.value, spellcheck: false, autocomplete: 'off', class: `${p.wide ? 'wide' : ''} ${p.mono ? 'm' : ''}` });
      f.addEventListener('keydown', e => { if (e.key === 'Enter') { e.preventDefault(); p.change(f.value.trim()); } else if (e.key === 'Escape') { folderAsk = null; adding = null; oops = ''; refresh(); field.focus(); } });
      if (!p.focus && !p.keep) f.addEventListener('change', () => p.change(f.value.trim()));
      this.lives.push(f); return h('span', { class: 'g' }, h('span', { class: 't' }, f), t_(tail));
    }
    this.lives.push(el);
    if (openWord?.sentence === this && openWord.label === p.label) return this.list(p, el, tail);
    el.tabIndex = 0;
    const boxes = texts.map(t => p.k === 'num' && /\d/.test(t) ? h('span', { class: `t ${p.shown ? 'm' : ''}` }, digits(t)) : t_(t));
    if (p.k !== 'act') { let sum = 0; const total = texts.join('').length; boxes.forEach((b, i) => { const a = sum / total; sum += texts[i].length; rule(b, { lit: p.lit, part: [a, sum / total], full: p.k === 'num' ? (p.value - p.min) / (p.max - p.min) : p.k === 'flip' && !p.value ? 0 : 1 }); }); }
    el.append(...glue(boxes, tail)); el.made = p; this.wire(el, p); return el;
  }
  wire(el, p) {
    const cur = () => this.now.find(x => x.label === p.label && x.k === p.k) ?? p;
    if (p.k === 'num') {
      el.classList.add('g'); el.setAttribute('role', 'slider'); el.title = 'Yana sürükle ya da ok tuşlarını kullan'; this.value(el, p);
      const move = v => { const c = cur(), next = clamp(Math.round(v / c.step) * c.step, c.min, c.max); if (next !== c.value) c.change(next); };
      let x0 = 0, v0 = 0, down = false;
      el.addEventListener('pointerdown', e => { if (e.button) return; down = true; x0 = e.clientX; v0 = cur().value; el.setPointerCapture(e.pointerId); el.focus({ preventScroll: true }); });
      el.addEventListener('pointermove', e => { if (down) move(v0 + (e.clientX - x0) * (cur().max - cur().min) / 280); });
      for (const n of ['pointerup', 'pointercancel']) el.addEventListener(n, () => { down = false; });
      // A sideways drag belongs to the number: left to the browser it counts as a fling, and the next tap is spent on stopping it.
      let tx = 0, ty = 0;
      el.addEventListener('touchstart', e => { tx = e.touches[0].clientX; ty = e.touches[0].clientY; }, { passive: true });
      el.addEventListener('touchmove', e => { const t = e.touches[0]; if (e.cancelable && Math.abs(t.clientX - tx) >= Math.abs(t.clientY - ty)) e.preventDefault(); }, { passive: false });
      el.addEventListener('keydown', e => { const c = cur(), d = { ArrowRight: 1, ArrowUp: 1, ArrowLeft: -1, ArrowDown: -1, PageUp: 10, PageDown: -10 }[e.key]; if (d) move(c.value + d * c.step); else if (e.key === 'Home') move(c.min); else if (e.key === 'End') move(c.max); else return; e.preventDefault(); });
      el.addEventListener('wheel', e => { if (document.activeElement !== el) return; e.preventDefault(); move(cur().value - Math.sign(e.deltaY) * cur().step * 2); }, { passive: false });
      return;
    }
    const go = () => { const c = cur(); if (p.k === 'flip') c.change(!c.value); else if (p.k === 'act') { acting = this; c.click(); } else openList(this, p.label); };
    if (p.k === 'flip') { el.setAttribute('role', 'switch'); el.setAttribute('aria-checked', String(p.value)); } else { el.setAttribute('role', 'button'); if (p.k === 'pick') { el.setAttribute('aria-haspopup', 'listbox'); el.setAttribute('aria-expanded', 'false'); } }
    el.setAttribute('aria-label', p.k === 'pick' ? `${p.label}: ${p.text}` : p.label);
    el.addEventListener('click', go); el.addEventListener('keydown', e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); if (!e.repeat) go(); } });
  }
  value(el, p) { for (const [k, v] of [['valuemin', p.min], ['valuemax', p.max], ['valuenow', p.value], ['valuetext', numText(p)], ['label', p.label]]) el.setAttribute(`aria-${k}`, v); }
  list(p, el, tail) {
    el.className = 'list'; el.removeAttribute('data-label'); el.setAttribute('role', 'listbox'); el.setAttribute('aria-label', p.label);
    const items = p.options.map((o, i) => {
      const texts = o.text.split(' '), b = h('span', { role: 'option', tabindex: i === Math.max(0, p.index) ? 0 : -1, 'aria-selected': i === p.index }), look = o.look?.();
      b.append(...glue(texts.map((t, j) => rule(t_(t), { lit: look, part: [j / texts.length, (j + 1) / texts.length], full: look || i === p.index ? 1 : 0 })), '')); b.addEventListener('click', () => closeList(i)); return b;
    });
    el.addEventListener('keydown', e => {
      const i = items.indexOf(document.activeElement), d = { ArrowRight: 1, ArrowDown: 1, ArrowLeft: -1, ArrowUp: -1 }[e.key];
      if (d) items[(i + d + items.length) % items.length].focus(); else if (e.key === 'Enter' || e.key === ' ') closeList(i); else if (e.key === 'Escape') closeList(); else if (e.key === 'Tab') { closeList(); return; } else return;
      e.preventDefault(); e.stopPropagation();
    });
    el.items = items; el.choose = i => p.change(i); el.append(...items.flatMap(b => [b, ' '])); if (tail) el.append(t_(tail)); this.listEl = el; return el;
  }
  // Only digits or dashes differ: nothing else on the line moves.
  sync() {
    const parts = this.now = this.parts(); let i = 0, f = 0;
    for (const p of parts) if (typeof p !== 'string' && p.k !== 'word' && p.k !== 'input') {
      const el = this.lives.find(e => e.dataset.label === p.label); if (!el || p.k !== 'num') continue;
      const cells = $$('.d i', el), text = numText(p).replace(/\D/g, ''); if (cells.length !== text.length) continue;
      cells.forEach((c, j) => { c.style.transform = `translateY(${-text[j] * 10}%)`; });
      $$('canvas', el).forEach(c => { c.tone.full = (p.value - p.min) / (p.max - p.min); }); this.value(el, p); i++;
    } else if (p.k === 'word') { const t = this.fixed[f++]; if (p.cls === 'm' && t && t.textContent !== p.text) t.textContent = p.text; }
    if (i) dirty();
  }
  drop() { all.delete(this); this.el.remove(); }
}
function glue(boxes, tail) { const last = boxes.pop(); const out = boxes.flatMap(b => [b, ' ']); if (last) out.push(h('span', { class: 'g' }, last, tail && t_(tail, 'end'))); return out; }
function openList(sentence, label) { reflow(() => { const was = openWord; openWord = { sentence, label }; was?.sentence.render(); sentence.render(); }); sentence.listEl.items[Math.max(0, sentence.listEl.items.findIndex(i => i.tabIndex === 0))].focus({ preventScroll: true }); sentence.pinBtn.scrollIntoView({ block: 'nearest' }); face(); }
function closeList(i) {
  if (!openWord) return; const { sentence, label } = openWord, from = new Map();
  const chosen = i >= 0 ? $$('.t', sentence.listEl.items[i]).map(spot) : null;
  reflow(() => { openWord = null; if (i >= 0) sentence.listEl.choose(i); for (const s of all) if (s.changed || s === sentence) s.render(); const el = sentence.lives.find(e => e.dataset.label === label); if (chosen && el) $$('.t:not(.end)', el).forEach((t, j) => chosen[j] && from.set(t, chosen[j])); }, from);
  sentence.lives.find(e => e.dataset.label === label)?.focus({ preventScroll: true });
}
addEventListener('pointerdown', e => { if (openWord && !openWord.sentence.listEl.contains(e.target)) closeList(); });

let waiting = false;
function refresh() { const moved = [...all].filter(s => s.changed); if (moved.length) reflow(() => moved.forEach(s => s.render())); for (const s of all) if (!moved.includes(s)) s.sync(); }
const later = () => { if (waiting) return; waiting = true; queueMicrotask(() => { waiting = false; refresh(); }); };
for (const n of ['lamp', 'media', 'assistant', 'check', 'plan', 'timer', 'ask', 'second', 'minute']) on(n, later);
setInterval(() => { if (N.TIMERS.length) later(); }, 1000);

/* ---------- What stays ---------- */
const PIN = 'M7.2 3.5h5.6l-.9 4.8 2.6 2.7h-9l2.6-2.7zM10 11v5.5';
const pinned = [];
function pinButton(s) {
  const t = document.createElement('template'); t.innerHTML = `<svg class="g" viewBox="0 0 20 20" aria-hidden="true"><path d="${PIN}"/></svg>`;
  const b = h('button', { class: 'pin', type: 'button' }, t.content.firstChild);
  b.addEventListener('click', () => { if (b.dragged) { b.dragged = false; return; } pinned.some(p => p.id === s.id) ? unpin(s.id) : pin(s); });
  labelPin(b, s); return b;
}
function labelPin(b, s) { const on_ = pinned.some(p => p.id === s.id); b.setAttribute('aria-pressed', String(on_)); b.ariaLabel = `${on_ ? 'Bırak' : 'İğnele'}: ${s.text}`; b.title = on_ ? s.stays ? 'Bırak. Sırasını ok tuşlarıyla ya da sürükleyerek değiştir.' : 'Bırak' : 'İğnele'; }
const labelPins = () => all.forEach(s => s.pinBtn && labelPin(s.pinBtn, s));
const none = h('p', { class: 'none' }, 'Bir cümleyi iğnelersen burada durur ve çalışmayı sürdürür.');
function pin(s) {
  const from = new Map(), old = $$('.t', s.el).map(spot); let copy;
  reflow(() => {
    none.remove(); copy = new Sentence(s.id); copy.stays = true; pinned.push(copy); copy.box = h('p', { class: 'stay' }, copy.el); stay.append(copy.box); stay.scrollTop = 1e6;
    $$('.t', copy.el).forEach((t, i) => old[i] && from.set(t, old[i])); reorder(copy); labelPins();
  }, from);
  say(`İğnelendi: ${s.text}`);
}
function unpin(id) {
  const i = pinned.findIndex(p => p.id === id), p = pinned[i], here = p.el.contains(document.activeElement);
  reflow(() => { if (openWord?.sentence === p) openWord = null; pinned.splice(i, 1); p.drop(); p.box.remove(); if (!pinned.length) stay.append(none); labelPins(); });
  if (here) (pinned[Math.min(i, pinned.length - 1)]?.pinBtn ?? field).focus(); say('Bırakıldı');
}
// The neighbour steps over, never the held sentence: a node that is moved loses the pointer and the focus.
function shift(p, d) { const i = pinned.indexOf(p), j = i + d, q = pinned[j]; if (!q) return false; reflow(() => { pinned[j] = p; pinned[i] = q; if (d > 0) p.box.before(q.box); else p.box.after(q.box); }); return true; }
function reorder(p) {
  const b = p.pinBtn; let y = null;
  b.addEventListener('keydown', e => { const d = { ArrowUp: -1, ArrowDown: 1 }[e.key]; if (d) { e.preventDefault(); if (shift(p, d)) { b.focus(); say(`${pinned.indexOf(p) + 1}. sırada`); } } });
  b.addEventListener('pointerdown', e => { y = e.clientY; b.dragged = false; b.setPointerCapture(e.pointerId); });
  b.addEventListener('pointermove', e => {
    if (y === null || Math.abs(e.clientY - y) < 6 && !b.dragged) return; b.dragged = true;
    const i = pinned.indexOf(p), up = pinned[i - 1]?.box.getBoundingClientRect(), down = pinned[i + 1]?.box.getBoundingClientRect();
    if (up && e.clientY < up.top + up.height / 2) shift(p, -1); else if (down && e.clientY > down.top + down.height / 2) shift(p, 1);
  });
  for (const n of ['pointerup', 'pointercancel']) b.addEventListener(n, () => { y = null; });
}

/* ---------- The talk ---------- */
const turns = [];
let speaking = 0, reveal = [], cut = 0;
const snap = () => ({ lamp: { bright: lamp.bright, power: lamp.power, look: lamp.look }, media: { volume: media.volume, muted: media.muted, playing: media.playing, at: media.at }, apps: media.apps.map(a => ({ ...a })), A: { ...A } });
const differs = (a, b) => ['lamp', 'media', 'A'].some(k => Object.keys(a[k]).some(x => a[k][x] !== b[k][x])) || JSON.stringify(a.apps) !== JSON.stringify(b.apps);
function finishWords() { clearTimeout(cut); speaking = 0; reveal.forEach(t => t.classList.remove('wait')); reveal = []; $$('.saying', thread).forEach(t => t.classList.remove('saying')); }
// Lifts what was said out of where it stood; `at` gives the places of its words.
function lift(text, at) {
  finishWords(); letLight();
  const turn = { text, el: h('section', { class: 'turn now' }), mine: h('p', { class: 'mine' }), answer: h('div', { class: 'answer' }), foot: h('div', { class: 'foot' }), lines: [] };
  if (openWord) closeList();
  const from = new Map();
  reflow(() => {
    turns.at(-1)?.el.classList.remove('now');
    const ws = text.split(' ').filter(Boolean).map(w => t_(w)); turn.mine.append(...ws.flatMap(w => [w, ' ']));
    ws.forEach((w, i) => at?.[i] && from.set(w, at[i]));
    turn.el.append(turn.mine, turn.answer, turn.foot); thread.append(turn.el); turns.push(turn); toEnd();
    if (turns.length > 24) { const old = turns.splice(1, 1)[0]; old.lines.forEach(l => l.drop?.()); old.el.remove(); }
  }, from);
  return turn;
}
const toEnd = () => { const last = turns.at(-1).el, top = last.offsetTop - thread.offsetTop - 12; thread.scrollTop = Math.min(thread.scrollHeight, Math.max(thread.scrollHeight - thread.clientHeight, 0), turns.length > 1 ? Math.max(top, 0) : 0); if (last.offsetHeight < thread.clientHeight) thread.scrollTop = 1e6; };
// Gives a turn its answer. `ids` are living sentences; `said` is what she said, kept once a later turn takes the sentence over.
function answer(turn, ids, { said = '', word: key, note, long, undo, land } = {}) {
  const from = new Map(); let fresh = [];
  reflow(() => {
    if (ids.length) for (const old of turns) if (old !== turn && old !== turns[0]) {
      const gone = old.lines.filter(l => ids.includes(l.id)); if (!gone.length) continue;
      if (openWord && gone.includes(openWord.sentence)) openWord = null;
      gone.forEach(l => l.drop()); old.lines = old.lines.filter(l => !gone.includes(l));
      if (!old.lines.length) old.answer.replaceChildren(...(old.said || '').split(' ').flatMap(w => [t_(w), ' ']));
    }
    turn.said = said; turn.el.classList.toggle('long', !!long); turn.el.classList.add('now');
    const breaks = ids.includes(''); turn.lines = ids.filter(Boolean).map(id => new Sentence(id)); turn.el.classList.toggle('flow', breaks); let at_ = 0; const laid = ids.map(id => id ? turn.lines[at_++].el : h('span', { class: 'gap' }));
    turn.answer.replaceChildren(...(ids.length ? laid.flatMap(l => [l, ' ']) : said.split(' ').flatMap(w => [t_(w), ' '])));
    if (note) turn.foot.append(h('p', {}, note));
    if (undo) turn.foot.append(undoButton(turn, undo));
    for (const s of all) if (!turn.lines.includes(s) && s.changed) s.render();
    fresh = $$('.t', turn.answer);
    if (key) {
      // The word that mattered: from your line into its place in hers.
      const want = fold(key).split(' '), mine = $$('.t', turn.mine), live_ = turn.lines.flatMap(l => l.lives).find(e => fold(e.made ? (e.made.k === 'num' ? numText(e.made) : e.made.text ?? '') : '') === want.join(' '));
      const start = mine.findIndex((_, i) => want.every((w, j) => mine[i + j] && fold(mine[i + j].textContent).startsWith(w)));
      if (live_ && start >= 0) $$('.t:not(.end)', live_).forEach((t, j) => { mine[start + j].classList.add('key'); from.set(t, { ...spot(mine[start + j]), land: j ? null : land }); });
    }
    toEnd();
  }, from);
  if (!from.size) land?.();
  const rest = fresh.filter(t => !from.has(t)); if (calm()) { face(); return; }
  rest.forEach(t => { t.getAnimations().forEach(a => a.cancel()); t.classList.add('wait'); }); reveal = rest; speaking = 1; turn.el.classList.add('saying');
  const pace = clamp(1500 / rest.length, 24, 105), next = () => { const t = reveal.shift(); if (!t) { speaking = 0; turn.el.classList.remove('saying'); face(); return; } t.classList.add('said'); t.classList.remove('wait'); cut = setTimeout(next, pace); };
  cut = setTimeout(next, from.size ? 60 : 0); face();
}
function undoButton(turn, before) {
  const b = h('button', { type: 'button', 'aria-label': `Geri al: ${turn.said || turn.text}`, onclick: () => {
    before.apps.forEach((a, i) => Object.assign(media.apps[i], a)); setLamp(before.lamp); setMedia(before.media); setA(before.A);
    b.replaceWith(h('p', {}, 'Geri alındı.')); say('Geri alındı'); field.focus();
  } }, 'Geri al'); b.style.textDecoration = 'underline'; b.style.textUnderlineOffset = '4px'; return b;
}
const WHERE = { light: e => e.key === 'scene' ? ['scene'] : ['light'], volume: e => media.apps.some(a => a.name === e.key) ? ['sound'] : ['music'], media: () => ['music'], check: () => ['check'], timer: () => ['timers'], remind: () => ['day'], day: () => ['day'], ask: () => ['kubra'], setting: e => [N.TOPICS.some(t => t.id === e.key) ? `t:${e.key}` : e.key] };
let busy = null;
// `run` starts Nyx: typed or spoken. The answer comes back through `then`.
function answered(turn, before) {
  return e => {
    busy = null; if (!turns.includes(turn)) return;
    if (!e) { answer(turn, [], { said: `Anlamadım. "${turn.text}" ile ne yapacağımı bilmiyorum, başka türlü söyle.` }); say('Anlamadım.'); return; }
    if (e.key === 'scene') scene = N.SCENES.findIndex(s => s.name === e.word);
    if (e.about === 'ask') kubra = '';
    const refused = e.said === 'Işık bağlı değil.', ids = refused ? ['light'] : /^Birinci|^Adı|^Üçüncü/.test(e.said) ? ['music'] : (WHERE[e.about]?.(e) ?? []).filter(id => S[id]);
    if (held === null && before.lamp.look !== lamp.look) { holdLight(before.lamp.look); leds.sync(held); }
    answer(turn, ids, { said: e.said, word: refused ? '' : e.word, undo: differs(before, snap()) && before, land: letLight }); say(e.said);
  };
}
const mirrorSpots = text => { mirror.replaceChildren(...text.split(' ').filter(Boolean).flatMap(w => [h('span', {}, w), ' '])); return $$('span', mirror).map(spot); };
function commit(text, at) {
  text = text.trim(); if (!text) return; if (N.approval) N.deny();
  at ??= mirrorSpots(text); field.value = ''; const topic = !N.parse(text) && topicOf(text) || TOPICS.slice(0, 8).find(t => t[0] === text);
  const turn = lift(text, at), before = snap(); face();
  if (topic) { N.quiet(); busy = turn; setTimeout(() => { if (!turns.includes(turn) || turns.at(-1) !== turn) return; busy = null; adding = null; const ids = typeof topic[1] === 'function' ? topic[1]() : topic[1]; answer(turn, ids.filter(id => !id || S[id]), { said: `${topic[0]}.`, long: topic[2] === 'long', note: topic[3] }); }, calm() ? 0 : 260); return; }
  busy = turn; N.send(text, answered(turn, before));
}
let hearing = false;
function hear() {
  if (N.nyx.mood === 'listening') { stopHearing(); N.quiet(); return; }
  if (N.approval) return; finishWords(); if (openWord) closeList(); hearing = true; field.value = ''; field.readOnly = true; let turn = null; const before = snap();
  hear.up = () => { if (turn) return; const text = N.nyx.heard, at = mirrorSpots(text); stopHearing(); turn = lift(text, at); busy = turn; };
  N.talk(undefined, e => { hear.up?.(); answered(turn, before)(e); });
}
function stopHearing() { hearing = false; field.readOnly = false; field.value = ''; field.placeholder = "Nyx'e yaz"; }

on('nyx', () => {
  const { mood, heard, said, about } = N.nyx;
  if (hearing) {
    if (mood === 'listening') { field.value = heard; field.placeholder = 'Dinliyorum…'; }
    else if (mood === 'thinking') hear.up(); else stopHearing();
  }
  mic.lastChild.textContent = mic.ariaLabel = mood === 'listening' ? 'Dur' : 'Konuş';
  // She speaks of her own accord: a timer ended, a reminder came.
  if (mood === 'speaking' && said && !busy && about !== 'ask' && !turns.some(t => t.text === heard) && !N.DIARY.at(-1)?.told) { const e = N.DIARY.at(-1); if (e && e.said === said.replace(/^Hatırlatma: (.*)\.$/, '$1') && (heard === '' || e.heard === heard)) { e.told = true; queueMicrotask(() => { if (!busy && turns.at(-1).said !== said) answer(lift('', []), [], { said }); }); } }
  if (about === 'ask' && said) { kubra = said; later(); }
  face(); run(draw);
});

/* ---------- Nyx in the margin ---------- */
const home = $('#nyx'), moon = N.crescent(76), girl = h('span', { class: 'girl', hidden: true, 'aria-hidden': true }); home.append(moon, girl);
const y = new Spring(80, 170, 24); let clockNow = 0;
moon.setAttribute('width', '100%'); moon.setAttribute('height', '100%');
function face() {
  const top = $('main').getBoundingClientRect().top, size = home.offsetHeight, turn = turns.at(-1); let line;
  if (hearing) line = $('.ask').getBoundingClientRect(); else line = ($('.t', turn.answer) ?? $('.t', turn.mine))?.getBoundingClientRect();
  const lay = !hearing && turn ? ($('.t', turn.answer) ?? $('.t', turn.mine)) : null, f = lay && flights.get(lay);
  const mid = line ? line.top - (f?.y.value ?? 0) + (hearing ? line.height : line.height / (f?.s.value ?? 1)) / 2 : 100, t = thread.getBoundingClientRect();
  y.to(hearing ? mid - top - size / 2 : clamp(mid - top - size / 2, t.top - top + 4, t.bottom - top - size)); run(draw);
}
thread.addEventListener('scroll', () => { if (!flights.size) { const v = y.value; face(); if (Math.abs(y.target - v) < 200) y.jump(y.target); } });
new ResizeObserver(() => { moon.weight(home.offsetWidth); face(); }).observe(thread);
const GIRL = { idle: [0, 4, 480], listening: [2, 3, 220], thinking: [3, 3, 300], speaking: [4, 3, 150], happy: [6, 3, 160], error: [0, 4, 480] };
function draw(dt) {
  clockNow += dt; const moving = y.step(dt), mood = N.nyx.mood !== 'idle' ? N.nyx.mood : speaking ? 'speaking' : 'idle', shown = mood === 'speaking' && !speaking && N.nyx.mood === 'speaking' ? 'happy' : mood;
  home.style.transform = `translateY(${y.value.toFixed(2)}px)`; moon.hidden = !!A.mascot; moon.style.display = A.mascot ? 'none' : ''; girl.hidden = !A.mascot;
  if (A.mascot) { const [row, n, ms] = GIRL[shown] ?? GIRL.idle; girl.style.backgroundSize = 'auto'; girl.style.zoom = ''; girl.style.width = girl.style.height = '32px'; girl.style.backgroundPosition = `${-(calm() ? 0 : Math.floor(clockNow * 1000 / ms) % n) * 32}px ${-row * 32}px`; girl.style.transform = `scale(${home.offsetWidth > 40 ? 2 : 1})`; girl.style.transformOrigin = '0 0'; }
  else moon.frame(clockNow, shown, { voice: speaking ? N.noise(clockNow * 9, 1) : 0, jump: performance.now() / 1000 - N.nyx.jump });
  return moving || !calm();
}
home.addEventListener('click', hear);

/* ---------- The island: one sentence whose width hugs its words ---------- */
const island = $('#island'), ink = $('#ink'), LINES = {};
const lineEl = (name, ...kids) => { const el = h('div', { class: `line ${name === 'ask' ? 'sheet' : ''}` }, kids); el.inert = true; LINES[name] = el; island.append(el); return el; };
lineEl('notch');
const songLine = h('button', { type: 'button', class: 'one', onclick: () => commit('Müzik', []) }); songLine.style.maxWidth = '100%'; lineEl('music', songLine);
const other = [h('span', { class: 'one' }), h('span', { class: 'one' })]; lineEl('a', other[0]); lineEl('b', other[1]);
const no = h('button', { type: 'button', onclick: () => N.deny() }, 'İptal'), hold = h('button', { type: 'button' }, 'Onayla'), sentence = h('p', { id: 'asked' }), sweep = h('span', { class: 'sweep', 'aria-hidden': true }), left = h('span', { class: 'soft' });
const sheet = lineEl('ask', sentence, h('div', {}, left, no, hold)); sheet.setAttribute('role', 'alertdialog'); sheet.setAttribute('aria-label', 'Kübra onayı'); sheet.setAttribute('aria-describedby', 'asked');
N.holder(hold, (v, down) => { sweep.style.clipPath = `inset(0 ${(100 - v * 100).toFixed(2)}% 0 0)`; const t = down ? 'Tut…' : 'Onayla'; if (hold.textContent !== t) hold.textContent = t; });
hold.style.minWidth = '82px';
const wide = new Spring(120, 420, 34), high = new Spring(6, 420, 34); let showing = 'notch', spare = 0;
function hug(dt) { const more = [wide.step(dt), high.step(dt)].some(Boolean), w = Math.max(0, wide.value), hh = Math.max(0, high.value); island.style.clipPath = ink.style.clipPath = `inset(0 ${((720 - w) / 2).toFixed(2)}px ${(150 - hh).toFixed(2)}px round 0 0 ${Math.min(12, hh / 2)}px ${Math.min(12, hh / 2)}px)`; return more; }
function put(name) { if (name !== showing) { LINES[showing].classList.remove('on'); LINES[showing].inert = true; LINES[name].classList.add('on'); LINES[name].inert = false; showing = name; } const el = LINES[name]; wide.to(name === 'notch' ? 112 : Math.min(el.offsetWidth, innerWidth - 8)); high.to(name === 'notch' ? 6 : el.offsetHeight); run(hug); }
function other_(text) { if (['a', 'b'].includes(showing) && LINES[showing].firstChild.textContent === text) return; const same_ = ['a', 'b'].includes(showing) && text.startsWith(LINES[showing].firstChild.textContent.slice(0, 4)); if (same_) { LINES[showing].firstChild.textContent = text; put(showing); return; } spare ^= 1; const n = spare ? 'a' : 'b'; other[spare ? 0 : 1].textContent = text; put(n); }
let was = '';
function isle() {
  const { view, hud } = N.isle, n = N.nyx;
  songLine.textContent = `${media.song.title} çalıyor`; songLine.ariaLabel = `${media.song.title} çalıyor, müziği konuşmaya getir`;
  if (view === 'ask') { if (was !== 'ask') { sentence.replaceChildren(N.approval.text, sweep); sweep.textContent = N.approval.text; } left.textContent = `${N.approval.left} saniye içinde yanıtla`; put('ask'); if (was !== 'ask') { isle.back = document.activeElement; no.focus({ preventScroll: true }); say(`Kübra onayı. ${N.approval.text}`); } }
  else if (view === 'voice') other_(n.mood === 'listening' ? n.heard || 'Dinliyorum…' : n.mood === 'thinking' ? n.about === 'ask' ? n.heard : 'Düşünüyorum…' : n.said || 'Tamam.');
  else if (view === 'hud') other_(hud === 'bright' ? `Parlaklık yüzde ${lamp.bright}` : media.muted ? 'Ses kapalı' : `Ses yüzde ${media.volume}`);
  else if (view === 'track') other_(`Şimdi ${media.song.title}`);
  else put(view);
  if (was === 'ask' && view !== 'ask') field.focus({ preventScroll: true });
  was = view;
}
let vol = [media.volume, media.muted, lamp.bright].join();
const level = () => { const v = [media.volume, media.muted, lamp.bright].join(); if (v === vol) return; const kind = v.split(',')[2] !== vol.split(',')[2] ? 'bright' : 'volume'; vol = v; if (N.isle.view !== 'voice') N.hud(kind); };
on('media', level); on('lamp', level);
for (const n of ['isle', 'nyx', 'hud', 'left', 'media', 'lamp', 'ask']) on(n, isle);
addEventListener('resize', () => put(showing));

/* ---------- Setting out ---------- */
const mic = h('button', { type: 'button', class: 'btn', 'aria-label': 'Konuş', title: 'Win+Alt+N', onclick: hear }, N.glyph('mic'), h('span', {}, 'Konuş')); $('.ask').append(mic);
$('form').addEventListener('submit', e => { e.preventDefault(); if (!hearing) commit(field.value); });
const sent = []; let recall = 0;
field.addEventListener('keydown', e => { if (e.key === 'Enter' && field.value.trim()) { sent.push(field.value.trim()); recall = sent.length; } const d = { ArrowUp: -1, ArrowDown: 1 }[e.key]; if (d && sent.length) { e.preventDefault(); recall = clamp(recall + d, 0, sent.length); field.value = sent[recall] ?? ''; } });
addEventListener('keydown', e => { if (e.key === 'Escape' && hearing) { stopHearing(); N.quiet(); face(); } else if (e.key === 'Escape' && document.activeElement !== field) field.focus(); });
$('.topics').append(...TOPICS.slice(0, 8).map(([name]) => h('button', { type: 'button', onclick: e => { const r = spot(e.currentTarget); commit(name, [{ ...r, y: r.y + 6, h: 20 }]); } }, name)));
$$('.site').forEach(s => s.append(N.themeBtn())); $('.topics').append($('.site.low'));
stay.append(none);

lamp.look = { ...lamp.look, style: N.styleOf('Kutup ışığı') };
const first = { text: '', el: h('section', { class: 'turn now' }), mine: h('p', { hidden: true }), answer: h('div', { class: 'answer' }), foot: h('div', { class: 'foot' }) };
first.lines = ['light', 'music', 'check'].map(id => new Sentence(id)); first.answer.append(...first.lines.flatMap(l => [l.el, ' ']));
const EXAMPLES = ['ışığı mavi yap', 'ışığı yüzde 40 yap', '10 dakika sonra müziği durdur', 'Kübra, geçici dosyaları temizle'];
const tries = h('p', { class: 'try' }, 'Bunları da söyleyebilirsin: '); EXAMPLES.forEach((text, i) => { const el = h('span', { class: 'live do', role: 'button', tabindex: 0, 'aria-label': text }, ...glue(text.split(' ').map(w => t_(w)), i < 3 ? ',' : '.')); const go = () => commit(text, $$('.t:not(.end)', el).map(spot)); el.addEventListener('click', go); el.addEventListener('keydown', e => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); go(); } }); tries.append(el, ' '); });
first.el.append(first.mine, first.answer, tries, first.foot); thread.append(first.el); turns.push(first);
$$('.t').forEach(t => { t.dataset.met = 1; });
leds.sync(); face(); y.jump(y.target); isle(); wide.jump(wide.target); high.jump(high.target); hug(0); run(light); run(draw);
document.fonts?.ready.then(() => { face(); y.jump(y.target); isle(); });
if (matchMedia('(min-width: 761px)').matches) field.focus({ preventScroll: true });
