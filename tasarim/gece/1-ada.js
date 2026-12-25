'use strict';
// The island that the strip is plugged into. It draws N.isle; the page tells it where its middle is.
const Ada = (() => {
  const { h, btn, iconBtn, glyph, setGlyph, on, media, setMedia, lamp, calm, clamp, smooth, Spring, run, nyx, isle, A } = N;
  const $ = (s, el = document) => el.querySelector(s);
  const island = $('#island'), notch = $('#notch'), body = $('#body'), outline = $('#shape path');
  const CX = 460;
  let room = 1000, slim = false, view = 'music', open = false, band = '', time = 0;

  /* width, height, shoulder, radius; the shapes of spring.rs, a little taller at rest because the strip ends here */
  const shapes = {
    notch: () => [128, 10, 4, 5], music: () => [148, 28, 8, 12], track: () => [340, 40, 9, 18], hud: () => [240, 40, 9, 18],
    voice: () => [slim ? 320 : 360, 40 + rows() * 18, 9, 18], ask: () => [slim ? 356 : 440, 124, 12, 24],
    panel: () => slim ? [356, band ? 552 : 456, 12, 24] : [856, band ? 262 : 196, 12, 24],
  };
  const LEAN = { notch: [144, 14, 5, 6], music: [160, 32, 8, 13] };
  const coverAt = { music: () => [-54, 14, 16, 4], track: () => [-148, 20, 24, 5], panel: () => slim ? [-178 + 68, 72, 88, 8] : [-360, 72, 88, 8] };
  const nyxAt = { voice: () => [slim ? -138 : -156, 20, 26], panel: () => slim ? [0, 186, 76] : [0, 58, 76] };

  const spring = (v, eps = 0.1) => new Spring(v, 480, 34, eps);
  const shape = shapes.music().map(v => spring(v));
  const cover = { p: coverAt.music().map(v => spring(v, 0.05)), a: spring(1, 0.01) }, girl = { p: [0, 3, 8].map(v => spring(v, 0.05)), a: spring(0, 0.01) };
  const level = spring(media.volume, 0.1);
  let from = shapes.music();

  const levels = n => h('div', { class: 'levels', 'aria-hidden': true }, Array.from({ length: n }, () => h('i')));
  const name = (tag = 'span') => N.live(h(tag, { class: 'name elide' }), el => { el.textContent = el.title = media.song.title; }, 'media');
  const by = () => N.live(h('span', { class: 'soft elide' }), el => { el.textContent = media.song.artist; }, 'media');
  const views = {
    notch: h('div'), music: h('div', { id: 'i-music' }, levels(5)),
    track: h('div', { id: 'i-track' }, name(), by(), levels(4)),
    hud: h('div', { id: 'i-hud' }, glyph('speaker'), h('div', { class: 'rail' }, h('i')), h('span', { class: 'm' })),
    voice: h('div', { id: 'i-voice' }, h('p'), levels(5), h('div', { class: 'dots', 'aria-hidden': true }, h('i'), h('i'), h('i'))),
    ask: sheet(), panel: panel(),
  };
  const shown = {};
  for (const [n, el] of Object.entries(views)) { el.classList.add('view'); el.inert = true; shown[n] = 0; body.append(el); }
  shown.music = 1; views.music.inert = false;
  const coverEl = h('div', { id: 'i-cover', 'aria-hidden': true }, h('img', { alt: '' })), face = N.crescent(76), sprite = h('div', { class: 'girl', hidden: true, role: 'img', 'aria-label': 'Nyx' });
  const nyxEl = h('div', { id: 'i-nyx' }, face, sprite);
  body.append(coverEl, nyxEl);
  N.live(coverEl, () => { $('img', coverEl).src = media.song.art; island.style.setProperty('--accent', media.song.accent); }, 'media');

  function sheet() {
    const fill = h('span', { class: 'fill' }), word = h('b', {}, 'Onayla'), hold = h('button', { type: 'button' }, fill, word), no = h('button', { type: 'button', onclick: () => N.deny() }, 'İptal');
    N.holder(hold, (v, down) => { fill.style.transform = `scaleX(${v})`; word.textContent = down ? 'Tut…' : 'Onayla'; });
    const el = h('div', { id: 'i-ask', role: 'alertdialog', 'aria-labelledby': 'asker', 'aria-describedby': 'asked' }, h('h2', { id: 'asker' }, 'Kübra onayı'), h('span', { class: 'm' }), h('p', { id: 'asked' }), h('div', { class: 'two' }, no, hold));
    el.first = no; return el;
  }
  function panel() {
    const speaker = iconBtn('speaker', 'Sesi kapat', () => setMedia({ muted: !media.muted }));
    const vol = N.slider({ label: 'Ses düzeyi', value: media.volume, bare: true, shown: v => `Yüzde ${v}`, change: v => setMedia({ volume: v, muted: false }) });
    N.live(vol, () => { vol.set(media.volume); setGlyph(speaker, media.muted || !media.volume ? 'muted' : 'speaker'); speaker.ariaLabel = speaker.title = media.muted ? 'Sesi aç' : 'Sesi kapat'; vol.input.style.opacity = media.muted ? 0.45 : 1; }, 'media');
    const wake = h('button', { type: 'button', 'aria-label': 'Dinle', onclick: () => { N.talkOrStop(); } });
    const d0 = N.now(), first = new Date(d0); first.setDate(d0.getDate() - (d0.getDay() + 6) % 7);
    const week = h('div', { class: 'week' }, ['P', 'S', 'Ç', 'P', 'C', 'C', 'P'].map(d => h('span', { class: 'soft', 'aria-hidden': true }, d)),
      Array.from({ length: 7 }, (_, i) => { const d = new Date(first); d.setDate(first.getDate() + i); const now = d.toDateString() === d0.toDateString(); return h('b', { class: now ? 'today' : '', 'aria-label': `${now ? 'Bugün ' : ''}${d.getDate()}` }, String(d.getDate())); }));
    const ring = n => { const t = document.createElement('template'); t.innerHTML = `<span><svg viewBox="0 0 32 32" aria-hidden="true"><circle class="t" cx="16" cy="16" r="14.5"/><circle class="v" cx="16" cy="16" r="14.5" pathLength="100" stroke-dasharray="0 100"/><text x="16" y="19.8"></text></svg><small>${n}</small></span>`; return t.content.firstChild; };
    const rings = h('button', { class: 'rings', type: 'button', 'aria-label': 'Sistem ayrıntıları', 'aria-expanded': false, onclick: () => showBand('facts') }, ['CPU', 'GPU', 'RAM'].map(ring));
    const mixer = iconBtn('mixer', 'Uygulama sesleri', () => showBand('mixer')); mixer.setAttribute('aria-pressed', 'false');
    const gear = iconBtn('gear', 'Ayarlar', () => { close(); Ada.go?.(6); });
    const facts = h('div', { id: 'facts', hidden: true }, N.LOADS.map(([, n]) => h('div', { class: 'fact' }, h('div', {}, h('span', { class: 'soft' }, n), h('span', { class: 'm elide' })), h('div', { class: 'rail' }, h('i')))));
    const paint = () => {
      rings.querySelectorAll('span').forEach((s, i) => { const v = N.loads[['cpu', 'gpu', 'ram'][i]]; $('.v', s).setAttribute('stroke-dasharray', `${v} 100`); $('text', s).textContent = v; });
      facts.querySelectorAll('.fact').forEach((f, i) => { const [key, , text, more] = N.LOADS[i]; $('.m', f).textContent = `${text(N.loads[key])}, ${more}`; $('i', f).style.transform = `scaleX(${N.loads[key] / 100})`; });
    };
    on('loads', () => view === 'panel' && paint()); paint();
    const apps = h('div', { id: 'mixer', hidden: true }, media.apps.map(a => {
      const mute = iconBtn('speaker', '', () => { a.muted = !a.muted; N.emit('media'); }), out = h('span', { class: 'm soft' });
      const s = N.slider({ label: `${a.name} ses düzeyi`, value: a.percent, bare: true, shown: v => `Yüzde ${v}`, change: v => { a.percent = v; N.emit('media'); } });
      return N.live(h('div', { class: 'app' }, mute, h('div', {}, h('span', { class: 'elide' }, a.name), out), s), () => { setGlyph(mute, a.muted ? 'muted' : 'speaker'); mute.ariaLabel = mute.title = `${a.name} ${a.muted ? 'sesini aç' : 'sesini kapat'}`; out.textContent = a.muted ? 'Sessiz' : `%${a.percent}`; s.set(a.percent); s.input.disabled = a.muted; }, 'media');
    }));
    const led = N.ledBar({ height: 12 }), power = N.live(N.toggle({ label: 'Işık', change: v => setLampPower(v) }), el => { el.set(lamp.linked && lamp.power); el.disabled = !lamp.linked; }, 'lamp');
    const plug = N.live(btn('', N.link, 'plain'), el => { el.hidden = lamp.linked; led.hidden = !lamp.linked; el.textContent = el.ariaLabel = lamp.linking ? 'Bağlanıyor…' : 'Işığı bağla'; }, 'lamp');
    return h('div', { id: 'i-panel' },
      h('div', { class: 'zone z-music' }, h('div', { class: 'abs now' }, name('h2'), by()), N.transport(), h('div', { class: 'abs vol' }, speaker, vol), N.seek()),
      h('div', { class: 'zone z-nyx' }, wake, h('p', { class: 'elide' })),
      h('div', { class: 'zone z-day' }, N.live(h('span', { class: 'clock' }), el => { el.textContent = N.hm(); }, 'minute'), h('span', { class: 'abs date soft' }, `${d0.toLocaleDateString('tr', { weekday: 'short' })}, ${d0.toLocaleDateString('tr', { day: 'numeric', month: 'long' })}`), rings, week, h('div', { class: 'abs tools' }, mixer, gear)),
      h('div', { class: 'zone z-lamp' }, glyph('sun'), plug, led, N.live(h('span', { class: 'm' }), el => { el.textContent = lamp.linked ? `%${lamp.bright}` : ''; }, 'lamp'), power),
      h('div', { class: 'band' }, facts, apps));
  }
  const setLampPower = v => N.setLamp({ power: v });
  function showBand(which) {
    band = band === which ? '' : which;
    if (band) { $('#facts').hidden = band !== 'facts'; $('#mixer').hidden = band !== 'mixer'; }
    $('.rings').setAttribute('aria-expanded', String(band === 'facts')); $('.tools .icon').setAttribute('aria-pressed', String(band === 'mixer'));
    aim();
  }

  let shrink = 0;
  function aim(target = shapes[view](), k, c) {
    clearTimeout(shrink);
    const now = shape.map(s => s.value), grows = target[0] * target[1] >= now[0] * now[1];
    const move = () => {
      from = shape.map(s => s.value);
      const [sk, sc] = k ? [k, c] : grows ? [420, 32] : [640, 50];
      shape.forEach((s, i) => s.to(target[i], sk, i < 2 ? sc : 2 * Math.sqrt(sk)));
      const put = (who, place, home) => {
        const at = place[view]?.();
        if (at && who.a.value < 0.02) who.p.forEach((s, i) => s.jump(home[i]));
        (at ?? home).forEach((v, i) => who.p[i]?.to(v, sk, i > 1 ? 2 * Math.sqrt(sk) : sc));
        who.a.to(at ? 1 : 0, at ? 300 : 900, at ? 34 : 60);
      };
      put(cover, coverAt, [-Math.min(now[0], target[0]) / 2 + 14, 8, 6, 2]); put(girl, nyxAt, [0, 2, 8]);
      run(frame);
    };
    if (grows || calm()) move(); else shrink = setTimeout(move, 60); // the content leaves before the box shrinks
    run(frame);
  }
  function show(next) {
    if (view !== next) {
      const had = views[view].contains(document.activeElement);
      view = next;
      for (const [n, el] of Object.entries(views)) { el.classList.toggle('here', n === next); el.inert = n !== next; }
      views[next].style.visibility = 'visible';
      if (had && next !== 'ask') notch.focus({ preventScroll: true });
      if (next !== 'panel') { band = ''; $('.rings').setAttribute('aria-expanded', 'false'); $('.tools .icon').setAttribute('aria-pressed', 'false'); }
      notch.setAttribute('aria-expanded', String(next === 'panel')); notch.ariaLabel = next === 'panel' ? 'Adayı kapat' : 'Adayı aç';
      body.classList.toggle('solid', !['notch', 'music'].includes(next));
    }
    aim();
  }
  // What the shared state asks for, unless the panel stands open.
  let back = null;
  function sync() {
    island.hidden = !A.island && isle.view !== 'ask';
    const want = isle.view === 'ask' ? 'ask' : open ? 'panel' : isle.view;
    if (want === 'ask' && view !== 'ask') {
      back = document.activeElement; $('#asked').textContent = N.approval.text; $('.m', views.ask).textContent = `${N.approval.left} sn`; open = false;
      show('ask'); views.ask.first.focus({ preventScroll: true });
    } else if (view === 'ask' && want !== 'ask') { show(want); if (back?.isConnected) back.focus({ preventScroll: true }); }
    else if (want !== view) show(want); else if (view === 'voice') aim();
    run(frame);
  }
  on('left', () => { $('.m', views.ask).textContent = `${N.approval.left} sn`; });
  const say = () => {
    const p = $('p', views.voice), text = nyx.said || nyx.heard || (nyx.mood === 'listening' ? 'Dinliyorum…' : nyx.mood === 'thinking' ? 'Düşünüyorum…' : '');
    if (text) p.textContent = text;
    views.voice.classList.toggle('short', nyx.mood === 'listening' || nyx.mood === 'thinking');
    p.classList.toggle('soft', !nyx.said && !!nyx.heard);
    $('.levels', views.voice).hidden = nyx.mood !== 'listening'; $('.dots', views.voice).hidden = nyx.mood !== 'thinking';
    const line = $('.z-nyx p', views.panel);
    line.textContent = text || 'Dokun, dinleyeyim'; line.classList.toggle('soft', !text); line.title = text;
  };
  const rows = () => { const p = $('p', views.voice); return p ? clamp(Math.round(p.scrollHeight / 18) - 1, 0, 4) : 0; };
  let kind = 'volume';
  const hudPaint = () => {
    kind = isle.hud ?? kind; const light = kind === 'bright', v = light ? lamp.bright : media.muted ? 0 : media.volume;
    level.to(v, 420, 38); $('.m', views.hud).textContent = `%${v}`;
    $('path', views.hud).setAttribute('d', glyph(light ? 'sun' : v ? 'speaker' : 'muted').firstChild.getAttribute('d')); run(frame);
  };
  on('nyx', () => { say(); sync(); }); on('isle', sync); on('hud', hudPaint); on('assistant', () => { face.style.display = A.mascot ? 'none' : ''; sprite.hidden = !A.mascot; sync(); });
  on('media', () => run(frame)); say();

  function path([w, hgt, s, r]) {
    w = Math.max(0, w); hgt = Math.max(0, hgt); s = clamp(s, 0, hgt / 2); r = clamp(r, 0, Math.min(hgt - s, w / 2));
    const l = CX - w / 2 + 0.5, e = l + w - 1, b = hgt - 0.5, n = v => v.toFixed(2);
    return `M${n(l - s - 0.5)} 0H${n(e + s + 0.5)}Q${n(e)} 0 ${n(e)} ${n(s)}V${n(b - r)}A${n(r)} ${n(r)} 0 0 1 ${n(e - r)} ${n(b)}H${n(l + r)}A${n(r)} ${n(r)} 0 0 1 ${n(l)} ${n(b - r)}V${n(s)}Q${n(l)} 0 ${n(l - s - 0.5)} 0Z`;
  }
  const GIRL = { idle: [0, [1800, 70, 70, 70]], listening: [2, [220, 220, 220]], thinking: [3, [300, 300, 300]], speaking: [4, [140, 140, 180]], happy: [6, [130, 200, 160]], error: [0, [1800, 70, 70, 70]] };
  let told = 0;
  function frame(dt) {
    time += dt;
    let moving = false;
    for (const s of [...shape, ...cover.p, cover.a, ...girl.p, girl.a, level]) moving = s.step(dt) || moving;
    const now = shape.map(s => s.value), d = path(now);
    outline.setAttribute('d', d); body.style.clipPath = `path("${d}")`;
    notch.style.transform = `scale(${now[0] / 128}, ${now[1] / 10})`;
    if (Math.abs(told - now[0]) > 0.05) { told = now[0]; Ada.moved?.(); }
    const goal = shape.map(s => s.target), i = Math.abs(goal[0] - from[0]) > Math.abs(goal[1] - from[1]) ? 0 : 1;
    const way = Math.abs(goal[i] - from[i]) < 1 ? 1 : clamp(1 - Math.abs(goal[i] - now[i]) / Math.abs(goal[i] - from[i]), 0, 1);
    for (const [n, el] of Object.entries(views)) {
      const was = shown[n], next = n === view ? Math.max(was, smooth(0.5, 0.95, way)) : Math.max(0, was - dt / 0.1);
      if (n !== view && next > 0) moving = true;
      shown[n] = calm() ? +(n === view) : next;
      el.style.visibility = n === view || shown[n] > 0 ? 'visible' : 'hidden'; el.style.opacity = shown[n];
    }
    const more = band ? smooth(slim ? 470 : 204, slim ? 540 : 254, now[1]) : 0;
    $('.band').style.opacity = more; $('.band').style.visibility = more ? 'visible' : 'hidden';

    const [x, y, size, r] = cover.p.map(s => s.value), scale = Math.max(0.01, size / 88);
    coverEl.style.transform = `translate(${CX + x - size / 2}px, ${y - size / 2}px) scale(${scale})`;
    coverEl.style.borderRadius = `${Math.max(0, r) / scale}px`; coverEl.style.opacity = clamp(cover.a.value, 0, 1);
    const [nx, ny, ns] = girl.p.map(s => s.value), there = clamp(girl.a.value, 0, 1);
    nyxEl.style.opacity = there; nyxEl.style.visibility = there > 0.01 ? 'visible' : 'hidden';
    const t = performance.now() / 1000;
    if (there > 0.01) {
      nyxEl.style.transform = `translate(${CX + nx - ns / 2}px, ${ny - ns / 2}px) scale(${Math.max(0.01, ns / 76)})`;
      if (A.mascot) girlFrame(sprite, nyx.mood, t - nyx.since, ns > 48, 76 / 24);
      else { face.weight(Math.max(16, ns)); face.frame(t, nyx.mood, { voice: nyx.mood === 'speaking' ? N.noise(t * 9, 1) : 0, jump: t - nyx.jump }); }
    }
    const m = N.music.levels(t), loud = [m.bass, m.mid, m.high, m.bass * 0.8, m.mid * 0.7];
    const bars = (el, value) => [...el.children].forEach((b, j) => { b.style.transform = `scaleY(${clamp(value(j), 0.2, 1)})`; });
    if (view === 'music' || view === 'track') bars($('.levels', views[view]), j => calm() ? 0.5 : loud[j]);
    if (view === 'voice') {
      bars($('.levels', views.voice), j => calm() ? 0.6 : (nyx.heard ? 1 : 0.25) * (0.35 + 0.65 * N.noise(t * 9, j * 3)));
      [...$('.dots', views.voice).children].forEach((o, j) => { const hop = calm() ? 0 : Math.max(0, Math.sin(t * 8.4 - j)); o.style.transform = `translateY(${-3 * hop}px)`; o.style.opacity = 0.5 + 0.5 * hop; });
    }
    $('.rail i', views.hud).style.transform = `scaleX(${clamp(level.value / 100, 0, 1)})`;
    return moving || (!calm() && (there > 0.01 || ((view === 'music' || view === 'track') && media.playing)));
  }
  // One frame of the pixel girl, whole pixels: 128 px large, 32 px small.
  function girlFrame(el, mood, age, big, back = 1) {
    const [row, ms] = GIRL[mood] ?? GIRL.idle, total = ms.reduce((a, b) => a + b); let p = calm() ? 0 : age * 1000 % total, f = 0;
    while (f < ms.length - 1 && p >= ms[f]) p -= ms[f++];
    const cell = big ? 128 : 32;
    el.style.backgroundImage = `url(assets/nyx_mate_${cell}.png)`;
    Object.assign(el.style, { width: `${cell}px`, height: `${big ? 107 : 32}px`, margin: `${big ? -58 : -16}px ${-cell / 2}px`, backgroundPosition: `${-f * cell}px ${-row * cell}px`, transform: big ? '' : `scale(${back})` });
  }

  /* The pointer as hover.rs: 160 ms before it opens, 350 ms before it closes */
  let over = false, dwell = 0, linger = 0;
  const free = () => ['notch', 'music', 'track'].includes(view);
  function openPanel() { if (!free()) return; open = true; sync(); }
  function close() { open = false; sync(); }
  function enter() { over = true; clearTimeout(linger); if (!free()) return; if (LEAN[view]) aim(LEAN[view], 600, 44); clearTimeout(dwell); dwell = setTimeout(openPanel, 160); }
  function leave() { over = false; clearTimeout(dwell); if (LEAN[view]) aim(); clearTimeout(linger); linger = setTimeout(() => { if (open && !over && !views.panel.contains(document.activeElement)) close(); }, 350); }
  for (const el of [notch, body]) { el.addEventListener('pointerenter', e => { if (e.pointerType === 'mouse') enter(); }); el.addEventListener('pointerleave', e => { if (e.pointerType === 'mouse') leave(); }); }
  notch.addEventListener('click', e => {
    clearTimeout(dwell);
    if (open) { if (e.detail === 0 || !over) close(); return; }
    openPanel(); if (e.detail === 0) $('button', views.panel).focus({ preventScroll: true });
  });
  addEventListener('pointerdown', e => { if (open && !island.contains(e.target)) { if (views.panel.contains(document.activeElement)) document.activeElement.blur(); close(); } });
  island.addEventListener('keydown', e => { if (e.key === 'Escape' && open) { close(); notch.focus({ preventScroll: true }); } });

  return {
    // Half of what the shape takes of the top edge; the strip ends there.
    get half() { return island.hidden ? 0 : shape[0].value / 2 + Math.max(0, shape[2].value); },
    get open() { return open; }, girlFrame, moved: null, go: null,
    place(mid, width) { island.style.left = `${mid}px`; const s = width < 900; if (s !== slim) { slim = s; island.classList.toggle('slim', s); aim(); } room = width; },
    start() { views.music.classList.add('here'); $('.band').style.visibility = 'hidden'; sync(); run(frame); },
  };
})();
