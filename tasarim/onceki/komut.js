'use strict';
const { h, btn, iconBtn, glyph, setGlyph, on, lamp, setLamp, setLook, media, setMedia, calm, clamp, run, flip } = N;
const $ = (s, el = document) => el.querySelector(s);
const main = $('main'), form = $('form'), field = $('#field'), results = $('#results'), history_ = $('#history'), will = $('.will');
const say = text => { $('#live').textContent = text; };

/* Tolerant Turkish: ı and i, ğ and g, ş and s are the same letter here */
const fold = s => s.toLocaleLowerCase('tr').normalize('NFKD').replace(/[\u0300-\u036f]/g, '').replace(/ı/g, 'i').replace(/['’]\S*/g, '').replace(/[^a-z0-9%\s-]/g, ' ').replace(/\s+/g, ' ').trim();
function near(a, b) { // one wrong, missing or extra letter
  if (Math.abs(a.length - b.length) > 1) return false;
  let i = 0; while (i < a.length && a[i] === b[i]) i++;
  const [x, y] = a.length >= b.length ? [a, b] : [b, a];
  return x.slice(i + 1) === y.slice(x.length === y.length ? i + 1 : i);
}
const SKIP = new Set(['ac', 'acik', 'kapat', 'kapali', 'yap', 've', 'bir', 'nyx', 'yuzde', 'olsun', 'kac', 'ne', 'var', 'bu', 'su', 'simdi']);
const fits = (word, key) => word === key ? 3 : key.startsWith(word) ? 2 + word.length / key.length / 2 : key.length > 2 && word.startsWith(key) ? 1.6 : word.length > 3 && near(word, key.slice(0, Math.max(word.length, 4))) ? 1 : 0;
const has = (q, ...keys) => q.split(' ').some(w => keys.some(k => w === k || (k.length > 2 && w.startsWith(k)) || (k.length > 4 && near(w, k))));

/* State beyond the lamp and the music */
const S = { 'Sesli komut': true, 'Sesli yanıt': true, 'Sohbet': true, 'Şarkı tanıma': true, 'Hafıza': true, 'Komut kaydı': false, 'Pano geçmişi': true, 'Panoyu duraklat': false, 'Seçince yapıştır': true, 'Windows ile başlat': true, 'Dinamik ada': true, 'Uyarılar': true, 'Sessiz saatler': true, cloud: 0, mascot: 0, perDay: 4 };
const put = change => { Object.assign(S, change); N.emit('set'); };
const live = (el, fn, ...names) => { const f = () => fn(el); names.forEach(n => on(n, f)); f(); return el; };
const COLORS = [['Kırmızı', '#FF0000'], ['Turuncu', '#FF7814'], ['Sarı', '#FFD500'], ['Yeşil', '#14BE32'], ['Turkuaz', '#16D2C8'], ['Mavi', '#0A3CFF'], ['Lacivert', '#1428DC'], ['Mor', '#8228BE'], ['Pembe', '#FF1493'], ['Beyaz', '#FFFFFF']].map(([name, hex]) => ({ name, hex, key: fold(name) }));
const EFFECTS = N.EFFECTS.slice(0, 12).map(([name], i) => ({ name, i, key: fold(name) }));
const ROUTINES = [['çıkıyorum', 'ışığı kapat, müziği durdur'], ['film izleyeceğim', 'ışığı mor yap, ışığı yüzde 20 yap']];

/* Everything Nyx has, each as a row that is the control itself */
const items = [];
let shown = [], active = -1, query = '', browse = false;
function add(group, name, words, control, more = {}) {
  const ctl = h('div', { class: 'ctl' }, control);
  const el = h('div', { class: `row ${more.wide ? 'wide' : ''}`, role: 'group', 'aria-label': name }, h('div', { class: 'name' }, more.sign, h('span', { class: 'elide', title: name }, name)), ctl);
  const item = { group, name, el, keys: fold(`${name} ${words}`).split(' '), order: items.length, focus: () => $('input:not(:disabled), [tabindex="0"], button:not(:disabled)', ctl), ...more };
  el.addEventListener('focusin', () => activate(shown.indexOf(item), true));
  items.push(item); return item;
}
const out = (fn, ...names) => live(h('output', { 'aria-hidden': true }), el => { el.textContent = fn(); }, ...names);

const bar = N.ledBar({ height: 24 }), power = live(N.toggle({ label: 'Işık', change: v => setLamp({ power: v }) }), el => el.set(lamp.power), 'lamp');
bar.classList.add('fill');
add('Işık', 'Işık', 'isig isikl lamba led serit parlaklik', [bar, out(() => `%${lamp.bright}`, 'lamp'), power], { wide: true, adjust: d => setLamp({ bright: clamp(lamp.bright + d * 5, 1, 100) }), enter: () => setLamp({ power: !lamp.power }), value: () => `${lamp.power ? 'açık' : 'kapalı'}, yüzde ${lamp.bright}` });
const swatches = COLORS.map(c => h('button', { type: 'button', style: `background:${c.hex}`, 'aria-label': c.name, title: c.name, onclick: () => commit(`ışığı ${fold(c.name) === 'beyaz' ? 'beyaz' : c.name.toLocaleLowerCase('tr')} yap`) }));
let wanted = null;
const colorItem = add('Işık', 'Renk', `isig renk ${COLORS.map(c => c.name).join(' ')}`, [h('div', { class: 'colors' }, swatches), live(h('span', { class: 'mono' }), el => { el.textContent = wanted ? wanted.hex : lamp.look.style < 0 ? N.hex(lamp.look.color) : ''; }, 'lamp', 'typed')], {
  wide: true, adjust: d => { const i = COLORS.findIndex(c => lamp.look.style < 0 && c.hex === N.hex(lamp.look.color)); setLook({ style: -1, color: N.rgb(COLORS[(Math.max(i, d < 0 ? 0 : -1) + d + COLORS.length) % COLORS.length].hex) }); },
  enter: () => wanted && commit(`ışığı ${wanted.name.toLocaleLowerCase('tr')} yap`), value: () => wanted?.name ?? N.doing() });
const setRow = (names, pick, here, match, ...events) => { const b = names.map((n, i) => h('button', { type: 'button', onclick: () => pick(i) }, n)); live(b[0], () => b.forEach((x, i) => { const on_ = here(i); x.className = `${on_ ? 'here' : ''} ${match(i) ? 'match' : ''}`; x.setAttribute('aria-pressed', String(on_)); }), 'typed', ...events); return h('div', { class: 'set' }, b); };
add('Işık', 'Animasyonlar', `isig animasyon efekt ${EFFECTS.map(e => e.name).join(' ')}`, setRow(EFFECTS.map(e => e.name), i => setLook({ style: i }), i => lamp.look.style === i, i => !!query && fits(query, EFFECTS[i].key) > 1.5, 'lamp'), { wide: true, adjust: d => setLook({ style: (Math.max(lamp.look.style, d < 0 ? 0 : -1) + d + 12) % 12 }), value: () => N.doing() });
add('Işık', 'Sahneler', `isig sahne ${N.SCENES.map(s => s.name).join(' ')}`, setRow(N.SCENES.map(s => s.name), i => N.applyScene(N.SCENES[i]), () => false, i => !!query && fold(N.SCENES[i].name).startsWith(query)), { wide: true, value: () => '' });

const player = h('div', { class: 'play' }, N.cover(44), h('div', { style: 'min-width:0' }, live(h('p', { class: 'elide', style: 'font-weight:500' }), el => { el.textContent = el.title = media.song.title; }, 'media'), live(h('p', { class: 'elide quiet' }), el => { el.textContent = media.song.artist; }, 'media')), N.transport(), N.seek());
add('Medya', 'Şimdi çalıyor', 'calan sarki muzik medya spotify sonraki onceki durdur oynat', player, { wide: true, adjust: d => { media.pos = clamp(media.pos + d * 5, 0, media.song.total); N.emit('second'); }, enter: () => setMedia({ playing: !media.playing }), value: () => `${media.song.title}, ${media.playing ? 'çalıyor' : 'duraklatıldı'}` });
const volume = live(N.slider({ label: 'Ses düzeyi', value: media.volume, bare: true, shown: v => `Yüzde ${v}`, change: v => setMedia({ volume: v, muted: false }) }), el => { el.set(media.volume); }, 'media');
volume.classList.add('fill');
const mute = (label, get, flipIt) => { const b = iconBtn('speaker', label, () => { flipIt(); paint(); }), paint = () => { setGlyph(b, get() ? 'muted' : 'speaker'); b.ariaLabel = b.title = `${label} ${get() ? 'aç' : 'kapat'}`; }; on('media', paint); paint(); return b; };
add('Medya', 'Ses düzeyi', 'ses sesi hoparlor medya', [mute('Sesi', () => media.muted, () => setMedia({ muted: !media.muted })), volume, out(() => media.muted ? '—' : `%${media.volume}`, 'media')], { adjust: d => setMedia({ volume: clamp(media.volume + d * 2, 0, 100), muted: false }), enter: () => setMedia({ muted: !media.muted }), value: () => media.muted ? 'sessiz' : `yüzde ${media.volume}` });
for (const a of media.apps) {
  const s = live(N.slider({ label: `${a.name} ses düzeyi`, value: a.percent, step: 2, bare: true, shown: v => `Yüzde ${v}`, change: v => { a.percent = v; N.emit('media'); } }), el => { el.set(a.percent); el.input.disabled = a.muted; }, 'media'); s.classList.add('fill');
  add('Medya', a.name, 'ses sesi uygulama medya', [mute(`${a.name} sesini`, () => a.muted, () => { a.muted = !a.muted; N.emit('media'); }), s, out(() => a.muted ? '—' : `%${a.percent}`, 'media')], { adjust: d => { a.percent = clamp(a.percent + d * 2, 0, 100); a.muted = false; N.emit('media'); }, enter: () => { a.muted = !a.muted; N.emit('media'); }, value: () => a.muted ? 'sessiz' : `yüzde ${a.percent}` });
}
const flag = (group, name, words, line) => add(group, name, words, [line && h('span', { class: 'note fill elide', title: line }, line), live(N.toggle({ label: name, change: v => put({ [name]: v }) }), el => el.set(S[name]), 'set')], { flag: name, enter: () => put({ [name]: !S[name] }), value: () => S[name] ? 'açık' : 'kapalı' });
const pickRow = (group, name, words, options, key) => add(group, name, words, live(N.choice({ label: name, options, index: S[key], change: i => put({ [key]: i }) }), el => el.set(S[key]), 'set'), { adjust: d => put({ [key]: clamp(S[key] + d, 0, options.length - 1) }), value: () => options[S[key]] });
flag('Asistan', 'Sesli komut', 'asistan mikrofon dinle', 'Ses bu bilgisayarda tanınır, kaydedilmez.');
flag('Asistan', 'Sesli yanıt', 'asistan konus', 'Ses bu bilgisayarda üretilir.');
flag('Asistan', 'Sohbet', 'asistan yapay zeka', 'Komut olmayan sözlere de karşılık verir.');
flag('Asistan', 'Şarkı tanıma', 'asistan sarki shazam', "Kısa bir iz Shazam'ın sunucularına gider.");
pickRow('Asistan', 'Bulut yardımı', 'asistan agy claude hesap', ['Kapalı', 'agy', 'Claude'], 'cloud');
flag('Asistan', 'Hafıza', 'asistan hatirla unut', 'Yalnızca bu bilgisayarda saklanır.');
flag('Asistan', 'Komut kaydı', 'asistan gunluk', 'Duyulan cümle bir dosyaya yazılır, ses yazılmaz.');
for (const [phrase, commands] of ROUTINES) add('Rutinler', phrase, 'rutin rutinler', [h('span', { class: 'quiet fill elide', title: commands }, commands), btn('Çalıştır', () => commit(phrase), '', `${phrase} rutinini çalıştır`)], { enter: () => commit(phrase), value: () => commands });
flag('Pano', 'Pano geçmişi', 'kopya metin', 'Son 50 metin, yalnız bellekte durur.');
flag('Pano', 'Panoyu duraklat', 'pano kopya', 'Yeni kopyalar eklenmez.');
flag('Pano', 'Seçince yapıştır', 'pano kopya', 'Önceki pencereye Ctrl+V ile yapıştırılır.');
const again = btn('Yeniden bak', () => recheck()), verdict = h('span', { class: 'fill' });
add('Sistem', 'Kendini kontrol', 'sistem calismiyor sorun', [verdict, again], { wide: true, enter: () => recheck(), value: () => N.verdict() });
const checks = N.CHECKS.map(c => {
  const sign = h('span', { class: 'sign' }), line = h('span', { class: 'fill' }), act = btn('', () => N.act(c.id)); act.style.height = '28px';
  const it = add('Sistem', c.name, 'sistem kontrol', [line, act], { sign, check: c, enter: () => c.action && N.act(c.id), value: () => `${N.WORDS[c.state]}. ${c.line}` });
  it.paint = drawn => { sign.dataset.s = c.state; sign.replaceChildren(glyph(c.state)); line.textContent = c.line; act.hidden = !c.action; act.textContent = c.action ?? ''; act.disabled = !!c.busy; if (drawn) N.draw(sign); };
  it.wait = () => { sign.dataset.s = 3; sign.replaceChildren(glyph('idle')); line.textContent = ''; act.hidden = true; };
  it.paint(); return it;
});
let checking = false;
async function recheck() {
  if (checking) return; checking = true; again.textContent = 'Bakılıyor…'; verdict.textContent = ''; checks.forEach(c => c.wait());
  for (const c of checks) { await new Promise(r => setTimeout(r, calm() ? 0 : 140)); c.paint(true); }
  checking = false; again.textContent = 'Yeniden bak'; verdict.textContent = N.verdict(); say(N.verdict());
}
verdict.textContent = N.verdict();
on('check', () => { if (checking) return; checks.forEach(c => { const was = $('.sign', c.el).dataset.s; c.paint(was !== String(c.check.state)); }); verdict.textContent = N.verdict(); refresh(); });
flag('Ayarlar', 'Windows ile başlat', 'ayar acilis', 'Pencere açılmadan bildirim alanında başlar.');
flag('Ayarlar', 'Dinamik ada', 'ayar', 'Tam ekran uygulamalarda gizlenir.');
pickRow('Ayarlar', 'Maskot', 'ayar nyx kiz hilal', ['Hilal', 'Nyx kız'], 'mascot');
flag('Ayarlar', 'Uyarılar', 'ayar bildirim', 'Disk dolunca ya da ekran kartı ısınınca söyler.');
flag('Ayarlar', 'Sessiz saatler', 'ayar uyari', '23:00 ile 08:00 arasında uyarı gelmez.');
const perDay = live(N.slider({ label: 'Günde en çok uyarı', min: 1, max: 10, value: S.perDay, bare: true, change: v => put({ perDay: v }) }), el => el.set(S.perDay), 'set'); perDay.classList.add('fill');
add('Ayarlar', 'Günde en çok', 'ayar uyari', [perDay, out(() => S.perDay, 'set')], { adjust: d => put({ perDay: clamp(S.perDay + d, 1, 10) }), value: () => `${S.perDay} uyarı` });

/* What a sentence does: what Enter will do, and the doing, which answers with a sentence */
const number = q => { const m = /(?:^|\s|%)(\d{1,3})(?:\s|$|%)/.exec(q); if (m) return clamp(+m[1], 0, 100); const w = { yirmi: 20, otuz: 30, kirk: 40, elli: 50, altmis: 60, yetmis: 70, seksen: 80, doksan: 90, yarim: 50 }; return w[q.split(' ').find(x => w[x])] ?? null; };
const lower = s => s.toLocaleLowerCase('tr');
function parseOne(text) {
  const q = fold(text), n = number(q), off = has(q, 'kapat', 'sondur'), open = has(q, 'ac', 'yak', 'acar'), less = has(q, 'kis', 'azalt', 'dusur'), more = has(q, 'artir', 'yukselt');
  if (!q) return null;
  const light = has(q, 'isik', 'isig', 'lamba', 'led', 'serit', 'parlaklig', 'parlaklik'), sound = /\bses(i|in)?\b/.test(q);
  const color = COLORS.find(c => q.split(' ').some(w => w === c.key || w.length > 3 && w.startsWith(c.key)));
  if (color) return { does: `ışığı ${lower(color.name)} yapar`, run: () => { setLamp({ power: true, look: { ...lamp.look, style: -1, kelvin: 0, color: N.rgb(color.hex) } }); return `Işığı ${lower(color.name)} yaptım.`; } };
  const f = S_FLAGS().find(i => fold(i.name).split(' ').every(k => has(q, k)));
  if (f && (off || open)) return { does: `${f.name} ayarını ${off ? 'kapatır' : 'açar'}`, run: () => { put({ [f.flag]: !off }); return `${f.name} ${off ? 'kapandı' : 'açıldı'}.`; } };
  const scene = has(q, 'sahne') && N.SCENES.find(s => q.includes(fold(s.name)));
  if (scene) return { does: `${scene.name} sahnesini uygular`, run: () => { N.applyScene(scene); return `${scene.name} sahnesi uygulandı.`; } };
  const effect = EFFECTS.find(e => q === e.key || q.includes(e.key) && (light || has(q, 'animasyon', 'baslat', 'yap')));
  if (effect) return { does: `${effect.name} animasyonunu başlatır`, run: () => { setLamp({ power: true, look: { ...lamp.look, kelvin: 0, style: effect.i } }); return `${effect.name} animasyonu başladı.`; } };
  if (light && n !== null) return { does: `parlaklığı yüzde ${Math.max(1, n)} yapar`, run: () => { setLamp({ power: true, bright: Math.max(1, n) }); return `Parlaklık yüzde ${lamp.bright}.`; } };
  if (light && (less || more)) return { does: less ? 'ışığı kısar' : 'ışığı artırır', run: () => { setLamp({ bright: clamp(lamp.bright + (less ? -15 : 15), 1, 100) }); return `Işık ${less ? 'kısıldı' : 'açıldı'}, yüzde ${lamp.bright}.`; } };
  if (light && (off || open)) return { does: off ? 'ışığı kapatır' : 'ışığı açar', run: () => { setLamp({ power: !off }); return off ? 'Işığı kapattım.' : 'Işığı açtım.'; } };
  if (sound && n !== null) return { does: `sesi yüzde ${n} yapar`, run: () => { setMedia({ volume: n, muted: false }); return `Ses yüzde ${n}.`; } };
  if (sound && off) return { does: 'sesi kapatır', run: () => { setMedia({ muted: true }); return 'Ses kapandı.'; } };
  if (sound && (less || more || open)) return { does: less ? 'sesi kısar' : 'sesi açar', run: () => { setMedia({ muted: false, volume: clamp(media.volume + (less ? -10 : 10), 0, 100) }); return `Ses ${less ? 'azaltıldı' : 'artırıldı'}, yüzde ${media.volume}.`; } };
  if (/^bu sarki ne/.test(q)) return { does: 'çalanı söyler', run: () => `${media.song.title}, ${media.song.artist}.` };
  if (has(q, 'sonraki')) return { does: 'sonraki parçaya geçer', run: () => { N.skip(1); return 'Sonraki parçaya geçildi.'; } };
  if (has(q, 'onceki')) return { does: 'önceki parçaya geçer', run: () => { N.skip(-1); return 'Önceki parçaya geçildi.'; } };
  if (has(q, 'muzig', 'muzik', 'sarki', 'medya')) {
    if (has(q, 'dur', 'durdur', 'duraklat', 'kapat')) return { does: 'müziği duraklatır', run: () => { setMedia({ playing: false }); return 'Duraklatıldı.'; } };
    if (has(q, 'cal', 'oynat', 'devam', 'ac')) return { does: 'müziği çalar', run: () => { setMedia({ playing: true }); return 'Oynatılıyor.'; } };
  }
  if (/kendini.*kontrol|ne(ler)? calismiyor/.test(q)) return { does: 'kendini kontrol eder', run: () => { recheck(); return N.verdict(); } };
  if (/saat kac/.test(q)) return { does: 'saati söyler', run: () => `Saat ${new Date().toLocaleTimeString('tr', { hour: '2-digit', minute: '2-digit' })}.` };
  // These need the real Nyx; the sample answers with sample text.
  if (/hava/.test(q)) return { does: 'hava durumunu söyler', run: () => 'Örnek yanıt: Ankara yarın parçalı bulutlu, en çok 8 derece.' };
  if (/ekranim|ekranda/.test(q)) return { does: 'ekrana bakar', run: () => 'Örnek yanıt: Ekranda bu tasarım örneği açık.' };
  if (/^spotify ac/.test(q)) return { does: "Spotify'ı açar", run: () => 'Spotify açılıyor.' };
  return null;
}
function S_FLAGS() { return items.filter(i => i.flag); }
function parse(text) {
  const routine = ROUTINES.find(([p]) => fold(p) === fold(text));
  const parts = (routine ? routine[1] : text).split(/,|\sve\s/).filter(p => p.trim()).map(parseOne);
  if (!parts.length || parts.some(p => !p)) return null;
  return parts.length === 1 && !routine ? parts[0] : { does: parts.map(p => p.does).join(', '), run: () => { parts.forEach(p => p.run()); return `Tamam, ${parts.length} komutu yaptım.`; } };
}
const snap = () => ({ lamp: { bright: lamp.bright, power: lamp.power, look: lamp.look }, media: { volume: media.volume, muted: media.muted, playing: media.playing, at: media.at }, set: { ...S } });
const changed = (a, b) => Object.fromEntries(Object.keys(a).filter(k => a[k] !== b[k]).map(k => [k, a[k]]));

const said = [];
let recall = 0;
function commit(text) {
  text = text.trim(); if (!text) return;
  const what = parse(text);
  if (!what) { feel('error'); say('Anlamadım.'); paintNone(text); field.select(); return; }
  const before = snap(), answer = what.run(), after = snap();
  const back = { lamp: changed(before.lamp, after.lamp), media: changed(before.media, after.media), set: changed(before.set, after.set) };
  const line = h('p', { class: 'elide', title: answer }, answer), undo = Object.values(back).some(o => Object.keys(o).length) && btn('Geri al', () => {
    if (Object.keys(back.lamp).length) setLamp(back.lamp); if (Object.keys(back.media).length) setMedia(back.media); put(back.set);
    line.classList.add('undone'); undo.remove(); say('Geri alındı'); field.focus();
  }, 'plain', `Geri al: ${answer}`);
  const li = h('li', {}, h('p', { class: 'said elide' }, text), line, undo);
  said.push(text); recall = said.length; field.value = ''; browse = false; feel('happy'); say(answer);
  update(() => { history_.append(li); while (history_.children.length > 5) history_.firstChild.remove(); });
  // The sentence goes up out of the field.
  if (!calm()) { li.getAnimations().forEach(a => a.cancel()); li.animate([{ transform: 'translateY(56px)', opacity: 0 }, { transform: 'none', opacity: 1 }], { duration: 420, easing: 'cubic-bezier(0.16,1,0.3,1)' }); }
  field.focus();
}

/* What stands under the field */
const EXAMPLES = ["Spotify'ı aç", 'Ekranımda ne var?', 'Yarın hava nasıl?', 'Bu şarkı ne?'];
const examples = h('div', { class: 'examples' }, EXAMPLES.map(e => btn(e, () => commit(e), '', `Örnek: ${e}`)));
examples.querySelectorAll('button').forEach(b => { b.className = ''; });
const none = h('p', { class: 'none' }), heads = Object.fromEntries([...new Set(items.map(i => i.group))].map(g => [g, h('h2', {}, g)]));

function find(text) {
  const words = fold(text).split(' ').filter(w => w && !SKIP.has(w) && !/^%?\d+$/.test(w));
  if (!words.length) return [];
  const score = (i, w) => Math.max(0, ...i.keys.map((k, n) => fits(w, k) * (n < i.name.split(' ').length ? 1.2 : 1)));
  // A part that works shows up only when asked for: by sistem or kontrol, or by its own name.
  const all = words.some(w => fits(w, 'sistem') || fits(w, 'kontrol')), asked = i => !i.check || all || [1, 2].includes(i.check.state) || fold(i.name).split(' ').every(k => words.includes(k));
  // A sentence brings what any of its words names; a guess at a misspelling must fit alone.
  const hits = items.map(i => { const s = words.map(w => score(i, w)); return { i, top: Math.max(...s), s: s.reduce((a, b) => a + b) }; })
    .filter(x => x.top >= (words.length > 1 ? 1.5 : 0.9)).sort((a, b) => b.s - a.s || rank(a.i) - rank(b.i) || a.i.order - b.i.order).map(x => x.i), kept = hits.filter(asked);
  return kept.length ? kept : hits; // half a name (inter) still finds its part
}
const rank = i => i.check ? [2, 1, 0, 3][i.check.state] : 0;
function refresh() {
  const text = field.value;
  query = fold(text).split(' ').filter(w => !SKIP.has(w)).join(' ');
  const best = find(text), top = best.length > 14 ? best.slice(0, 14) : best;
  shown = browse && !text ? items : top;
  wanted = query ? COLORS.find(c => query.split(' ').some(w => w.length > 1 && (w === c.key || c.key.startsWith(w) && w.length > 2 || w.startsWith(c.key)))) ?? null : null;
  swatches.forEach((b, i) => b.classList.toggle('match', COLORS[i] === wanted)); N.emit('typed');
  const does = parse(text); will.hidden = !does; if (does) will.firstChild.textContent = does.does;
  let list;
  if (browse && !text) { list = []; for (const [g, head] of Object.entries(heads)) list.push(head, ...items.filter(i => i.group === g).map(i => i.el)); }
  else if (!text) list = [examples]; else if (shown.length || does) list = shown.map(i => i.el); else { none.textContent = `"${text.trim()}" ile eşleşen bir şey yok. Enter ile yine de sor.`; list = [none]; }
  // Only what differs is touched, so a control in use keeps its focus.
  const keep = new Set(list); for (const c of [...results.children]) if (!keep.has(c)) c.remove();
  list.forEach((el, i) => { if (results.children[i] !== el) results.insertBefore(el, results.children[i] ?? null); });
  main.classList.toggle('full', !!text && !(list[0] === none)); main.classList.toggle('all', browse && !text);
  const all = $('#all'); all.textContent = browse ? 'Kapat' : 'Her şeyi göster'; all.setAttribute('aria-expanded', String(browse));
  // A colour on its way is shown on the strip under the field; Enter applies it.
  leds.sync(wanted && lamp.power ? (preview.hex === wanted.hex ? preview.look : (preview = { hex: wanted.hex, look: { ...lamp.look, style: -1, color: N.rgb(wanted.hex) } }).look) : lamp.look); run(strip);
}
let preview = {};
const parts = () => [...history_.children, form, ...results.children];
function update(change) { flip(parts, () => { change?.(); refresh(); }); }
function paintNone(text) { flip(parts, () => { shown = []; results.replaceChildren(none); none.textContent = `Anlamadım: "${text}". Düzeltip Enter'a bas.`; }); }
function activate(i, quiet) {
  if (shown[active]) shown[active].el.classList.remove('on');
  active = i; const it = shown[i];
  if (!it) return;
  it.el.classList.add('on'); if (!quiet) { it.el.scrollIntoView({ block: 'nearest' }); say(`${it.name}, ${it.value()}`); }
}
field.addEventListener('input', () => { recall = said.length; if (field.value) browse = false; activate(-1); update(); results.scrollTop = 0; });
$('#all').addEventListener('click', () => { browse = !browse; field.value = ''; activate(-1); update(); results.scrollTop = 0; });

/* Keys */
form.addEventListener('submit', e => e.preventDefault());
field.addEventListener('keydown', e => {
  const it = shown[active], d = { ArrowDown: 1, ArrowUp: -1 }[e.key], side = { ArrowRight: 1, ArrowLeft: -1 }[e.key];
  if (e.isComposing) return;
  if (d) {
    e.preventDefault();
    if (d < 0 && active <= 0 && (!field.value || recall < said.length) && !browse) { if (said.length) { recall = Math.max(0, recall - 1); field.value = said[recall]; activate(-1); update(); field.setSelectionRange(999, 999); } return; }
    activate(clamp(active + d, -1, shown.length - 1));
  } else if (side && it?.adjust) { e.preventDefault(); it.adjust(side); say(`${it.name}, ${it.value()}`); }
  else if (e.key === 'Enter') { e.preventDefault(); if (it) { it.enter?.(); if (shown[active] === it) say(`${it.name}, ${it.value()}`); } else if (!parse(field.value) && shown.length) activate(0); else commit(field.value); }
  else if (e.key === 'Tab' && !e.shiftKey && it) { const c = it.focus(); if (c) { e.preventDefault(); c.focus(); } }
  else if (e.key === 'Escape') { e.preventDefault(); if (it) activate(-1); else if (field.value) { field.value = ''; update(); } else if (browse) { browse = false; update(); } }
});
results.addEventListener('keydown', e => {
  if (e.key === 'Escape') { field.focus(); return; }
  const d = { ArrowDown: 1, ArrowUp: -1 }[e.key]; if (!d || active < 0) return;
  e.preventDefault(); const i = active + d; if (i < 0) { activate(-1); field.focus(); return; }
  if (shown[i]) { activate(i); (shown[i].focus() ?? field).focus({ preventScroll: true }); }
}, true);
addEventListener('keydown', e => { if (e.key === 'Escape' && document.activeElement === document.body) field.focus(); });

/* The lamp under the field, and Nyx beside it */
const leds = new N.Leds(), canvas = $('form canvas');
const strip = dt => {
  const more = leds.step(dt), w = form.clientWidth, n = Math.floor((w + 4) / 12), pitch = (w + 4) / n, g = N.fit(canvas, w, 5), line = N.token('--edge');
  for (let i = 0; i < n; i++) {
    const x = (i + 0.5) / n, [c, l] = leds.at(x, i, Math.abs(x * 2 - 1)), lit = clamp(l * 8, 0, 1) * leds.lit.value;
    g.fillStyle = line; g.globalAlpha = 1 - lit; g.fillRect(i * pitch, 3, pitch - 4, 1); g.globalAlpha = 1;
    if (lit > 0.01) { g.fillStyle = N.css(c, lit * (0.35 + 0.65 * l * (0.4 + 0.6 * leds.bright.value))); g.beginPath(); g.roundRect(i * pitch, 1, pitch - 4, 4, 1); g.fill(); }
  }
  return more;
};
on('lamp', () => { if (preview.look && leds.look === preview.look && lamp.look.style < 0 && N.hex(lamp.look.color) === preview.hex) leds.look = lamp.look; refresh(); canvas.setAttribute('aria-label', `Işık şeridi: ${N.doing()}`); });
on('theme', () => run(strip)); addEventListener('resize', () => run(strip));
const face = N.crescent(32); $('#nyx').append(face);
let mood = 'idle', time = 0, calmDown = 0;
function feel(m) { mood = m; clearTimeout(calmDown); calmDown = setTimeout(() => { mood = 'idle'; run(nod); }, 1800); run(nod); }
const nod = dt => { time += dt; face.frame(time, mood); return !calm(); };
$('footer div').append(N.themeBtn());
lamp.look = { ...lamp.look, style: N.styleOf('Okyanus') };
N.emit('lamp'); run(nod); field.focus();
