'use strict';
// What the samples share: springs, the frame loop, controls, the lamp and its strip, Nyx, sample data.
const N = (() => {
  const calmQuery = matchMedia('(prefers-reduced-motion: reduce)');
  const calm = () => calmQuery.matches;
  const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
  const mix = (a, b, t) => a + (b - a) * t;
  const smooth = (a, b, v) => { const t = clamp((v - a) / (b - a), 0, 1); return t * t * (3 - 2 * t); };

  // As island/spring.rs: fixed 240 Hz steps, retargeting keeps the velocity.
  class Spring {
    constructor(value, k = 480, c = 34, eps = 0.1) { Object.assign(this, { value, target: value, v: 0, k, c, eps, carry: 0 }); }
    to(target, k = this.k, c = this.c) {
      Object.assign(this, { target, k, c });
      if (calm()) this.jump(target);
      return this;
    }
    jump(value) { this.value = this.target = value; this.v = 0; return this; }
    step(dt) {
      this.carry += dt;
      while (this.carry >= 1 / 240) {
        this.carry -= 1 / 240;
        this.v += (-this.k * (this.value - this.target) - this.c * this.v) / 240;
        this.value += this.v / 240;
      }
      if (Math.abs(this.value - this.target) < this.eps && Math.abs(this.v) < this.eps * 24) { this.jump(this.target); return false; }
      return true;
    }
  }

  // One rAF for the page. A job returns false when nothing of its moves; a hidden page runs none.
  const jobs = new Set();
  let raf = 0, last = 0;
  function tick(now) {
    const dt = clamp((now - last) / 1000, 0, 0.1);
    last = now; raf = 0;
    for (const job of [...jobs]) if (job(dt, now / 1000) === false) jobs.delete(job);
    wake();
  }
  function wake() {
    if (!raf && jobs.size && !document.hidden) raf = requestAnimationFrame(tick);
  }
  function run(job) {
    if (!raf) last = performance.now();
    jobs.add(job); wake();
  }
  document.addEventListener('visibilitychange', () => { last = performance.now(); wake(); });

  // Moves what `change` displaced from where it was to where it is now.
  const shifts = new WeakMap();
  function flip(list, change) {
    const seen = new Map();
    for (const el of list()) if (el.offsetParent) seen.set(el, el.getBoundingClientRect().top);
    change();
    if (calm()) return;
    for (const el of list()) {
      if (!el.offsetParent) continue;
      let s = shifts.get(el);
      if (!s) shifts.set(el, s = new Spring(0, 380, 36, 0.2));
      const from = seen.get(el);
      if (from === undefined) {
        s.jump(0); el.style.transform = '';
        el.animate([{ opacity: 0 }, { opacity: 1 }], { duration: 180, easing: 'ease-out' });
        continue;
      }
      const now = el.getBoundingClientRect().top;
      if (Math.abs(from - now) < 0.5) continue;
      s.value += from - now; s.target = 0;
      el.style.transform = `translateY(${s.value}px)`;
      s.job ??= dt => {
        const on = s.step(dt);
        el.style.transform = on ? `translateY(${s.value}px)` : '';
        return on;
      };
      run(s.job);
    }
  }

  function h(tag, props = {}, ...kids) {
    const el = document.createElement(tag);
    for (const [k, v] of Object.entries(props)) {
      if (k.startsWith('on')) el.addEventListener(k.slice(2), v);
      else if (k.startsWith('aria-')) el.setAttribute(k, String(v));
      else if (v === true) el.setAttribute(k, '');
      else if (v !== false && v != null) el.setAttribute(k, v);
    }
    el.append(...kids.flat().filter(k => k != null && k !== false));
    return el;
  }

  const bus = new EventTarget();
  const on = (name, fn) => bus.addEventListener(name, fn);
  const emit = name => bus.dispatchEvent(new Event(name));

  // Icons on island.slint's and check.slint's 20 unit grid.
  const GLYPH = {
    prev: 'M5 5v10M15 5 8 10l7 5z', next: 'M15 5v10M5 5l7 5-7 5z', play: 'M7 4.8l9 5.2-9 5.2z',
    pause: 'M6.5 4.5H7.5A1 1 0 0 1 8.5 5.5V14.5A1 1 0 0 1 7.5 15.5H6.5A1 1 0 0 1 5.5 14.5V5.5A1 1 0 0 1 6.5 4.5ZM12.5 4.5H13.5A1 1 0 0 1 14.5 5.5V14.5A1 1 0 0 1 13.5 15.5H12.5A1 1 0 0 1 11.5 14.5V5.5A1 1 0 0 1 12.5 4.5Z',
    speaker: 'M3 8h3l4-3.5v11L6 12H3zM13.2 7.8a3.2 3.2 0 0 1 0 4.4M15.6 5.4a6.6 6.6 0 0 1 0 9.2',
    muted: 'M3 8h3l4-3.5v11L6 12H3zM13 8l4 4M17 8l-4 4',
    sun: 'M7 10A3 3 0 1 0 13 10A3 3 0 1 0 7 10ZM10 2.5v2M10 15.5v2M2.5 10h2M15.5 10h2M4.7 4.7l1.4 1.4M13.9 13.9l1.4 1.4M4.7 15.3l1.4-1.4M13.9 6.1l1.4-1.4',
    mixer: 'M4 5h12M4 10h12M4 15h12M7 3.5v3M13 8.5v3M9 13.5v3',
    gear: 'M7.6 10A2.4 2.4 0 1 0 12.4 10A2.4 2.4 0 1 0 7.6 10ZM8.6 2.8h2.8l.4 2 1.5.9 1.9-.7 1.4 2.4-1.5 1.3v1.7l1.5 1.3-1.4 2.4-1.9-.7-1.5.9-.4 2H8.6l-.4-2-1.5-.9-1.9.7-1.4-2.4 1.5-1.3V9.3L3.4 8l1.4-2.4 1.9.7 1.5-.9z',
    mic: 'M10 3 A2.5 2.5 0 0 1 12.5 5.5 L12.5 9.5 A2.5 2.5 0 0 1 7.5 9.5 L7.5 5.5 A2.5 2.5 0 0 1 10 3 Z M4.8 9.5 A5.2 5.2 0 0 0 15.2 9.5 M10 14.7 L10 17.2',
    0: 'M4 10.5 L8.2 14.7 L16 6', 1: 'M10 3 L18 16.8 L2 16.8 Z M10 8 L10 11.8 M10 14.3 L10 14.4',
    2: 'M5 5 L15 15 M15 5 L5 15', 3: 'M5 10 L15 10',
    idle: 'M4 10 A6 6 0 1 1 16 10 A6 6 0 1 1 4 10', back: 'M12 5 L7 10 L12 15',
  };
  function glyph(name, solid) {
    const t = document.createElement('template');
    t.innerHTML = `<svg class="g${solid ? ' solid' : ''}" viewBox="0 0 20 20" aria-hidden="true"><path d="${GLYPH[name]}"/></svg>`;
    return t.content.firstChild;
  }
  const setGlyph = (button, name) => button.querySelector('path').setAttribute('d', GLYPH[name]);
  const iconBtn = (name, label, click, solid) =>
    h('button', { class: 'icon', type: 'button', 'aria-label': label, title: label, onclick: click }, glyph(name, solid));
  const btn = (text, click, cls = '', label) =>
    h('button', { class: `btn ${cls}`, type: 'button', 'aria-label': label ?? text, onclick: click }, text);

  // Draws a mark's path from nothing.
  function draw(svg, ms = 320) {
    if (calm()) return;
    for (const p of svg.querySelectorAll('path')) {
      const len = p.getTotalLength();
      p.animate([{ strokeDasharray: `0 ${len}` }, { strokeDasharray: `${len} ${len}` }], { duration: ms, easing: 'cubic-bezier(0.16,1,0.3,1)' });
    }
  }

  function slider({ label, value, min = 0, max = 100, step = 1, prefix = '', suffix = '', change, shown, bare }) {
    const text = v => shown ? shown(v) : `${prefix}${v}${suffix}`;
    const input = h('input', { type: 'range', min, max, step, value, 'aria-label': label });
    const out = h('output', { 'aria-hidden': true });
    const paint = () => {
      input.style.setProperty('--v', `${(input.value - min) / (max - min) * 100}%`);
      input.setAttribute('aria-valuetext', text(+input.value));
      out.textContent = text(+input.value);
    };
    input.addEventListener('input', () => { paint(); change?.(+input.value); });
    const el = bare ? h('div', { class: 'bare' }, input) : h('div', { class: 'slider' }, h('span', { class: 'elide', title: label }, label), input, out);
    el.set = v => { if (+input.value !== v) input.value = v; paint(); };
    el.input = input;
    paint();
    return el;
  }

  function toggle({ text, label, value, change }) {
    const caption = h('span', {}, text ?? '');
    const el = h('button', { class: 'toggle', type: 'button', role: 'switch', 'aria-checked': !!value, 'aria-label': label ?? text }, h('i'), text != null && caption);
    el.set = v => el.setAttribute('aria-checked', String(!!v));
    el.addEventListener('click', () => { const v = el.getAttribute('aria-checked') !== 'true'; el.set(v); change?.(v); });
    return el;
  }

  // The selection mark: an inverted copy of all items, cut down to the chosen one, so the text turns as it passes.
  function mark(host, items, corner = 4) {
    const copy = h('div', { class: 'mark', 'aria-hidden': true }, items.map(b => h('span', { class: b.className }, b.textContent)));
    host.append(copy);
    let at = -1;
    const place = i => {
      at = i;
      const b = items[i];
      if (!b) { copy.style.clipPath = 'inset(50%)'; return; }
      const right = copy.offsetWidth - b.offsetLeft - b.offsetWidth, bottom = copy.offsetHeight - b.offsetTop - b.offsetHeight;
      copy.style.clipPath = `inset(${b.offsetTop}px ${right}px ${bottom}px ${b.offsetLeft}px round ${corner}px)`;
    };
    new ResizeObserver(() => { copy.style.transition = 'none'; place(at); copy.offsetWidth; copy.style.transition = ''; }).observe(host);
    return place;
  }
  // Arrow keys walk through a group and choose, as one Tab stop.
  function rove(items, choose, at) {
    items.forEach((b, i) => {
      b.tabIndex = i === at ? 0 : -1;
      b.addEventListener('click', () => choose(i));
      b.addEventListener('keydown', e => {
        const d = { ArrowLeft: -1, ArrowUp: -1, ArrowRight: 1, ArrowDown: 1 }[e.key];
        if (!d) return;
        e.preventDefault(); e.stopPropagation();
        const next = (i + d + items.length) % items.length;
        items[next].focus(); choose(next);
      });
    });
  }
  function choice({ label, options, index, change }) {
    const items = options.map(o => h('button', { type: 'button', role: 'radio' }, o));
    const el = h('div', { class: 'pick', role: 'radiogroup', 'aria-label': label }, items);
    const place = mark(el, items);
    el.set = i => {
      items.forEach((b, j) => { b.setAttribute('aria-checked', String(i === j)); b.tabIndex = i === j || (i < 0 && !j) ? 0 : -1; });
      place(i);
    };
    rove(items, i => { el.set(i); change?.(i); }, index);
    el.set(index);
    return el;
  }

  /* The lamp */
  const rgb = hex => [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255);
  const hex = c => '#' + c.map(v => Math.round(clamp(v, 0, 1) * 255).toString(16).padStart(2, '0')).join('').toUpperCase();
  const css = (c, a = 1) => `rgb(${c.map(v => Math.round(clamp(v, 0, 1) * 255)).join(' ')} / ${a})`;
  const blend = (a, b, t) => [mix(a[0], b[0], t), mix(a[1], b[1], t), mix(a[2], b[2], t)];
  const dim = (c, l) => [c[0] * l, c[1] * l, c[2] * l];
  function hsv(hue, s, v) {
    const f = n => { const k = (n + hue * 6) % 6; return v - v * s * Math.max(0, Math.min(k, 4 - k, 1)); };
    return [f(5), f(3), f(1)];
  }
  function toHsv([r, g, b]) {
    const v = Math.max(r, g, b), d = v - Math.min(r, g, b);
    const hue = !d ? 0 : v === r ? ((g - b) / d + 6) % 6 : v === g ? (b - r) / d + 2 : (r - g) / d + 4;
    return [hue / 6, v ? d / v : 0, v];
  }
  function kelvin(k) {
    const t = k / 100;
    return [1, clamp((99.47 * Math.log(t) - 161.12) / 255, 0, 1), clamp((138.52 * Math.log(Math.max(t - 10, 1)) - 305.04) / 255, 0, 1)];
  }
  const hash = (a, b = 0) => { const s = Math.sin(a * 127.1 + b * 311.7) * 43758.5453; return s - Math.floor(s); };
  function noise(x, y) {
    const i = Math.floor(x), j = Math.floor(y), u = x - i, w = y - j, a = u * u * (3 - 2 * u), b = w * w * (3 - 2 * w);
    return mix(mix(hash(i, j), hash(i + 1, j), a), mix(hash(i, j + 1), hash(i + 1, j + 1), a), b);
  }
  function along(palette, at) {
    const p = ((at % 1) + 1) % 1 * palette.length, i = Math.floor(p);
    return blend(palette[i % palette.length], palette[(i + 1) % palette.length], p - i);
  }
  const FIRE = [[0.25, 0.02, 0], [0.85, 0.12, 0.01], [1, 0.42, 0.04], [1, 0.8, 0.32]];
  const SEA = ['#043C7A', '#0A84C6', '#16D2C8'].map(rgb), SKY = ['#0FD99A', '#1B7BFF', '#9B3DFF'].map(rgb);
  const ramp = (list, v) => { const p = clamp(v, 0, 0.9999) * (list.length - 1), i = Math.floor(p); return blend(list[i], list[i + 1], p - i); };

  // Each effect: place on the strip 0..1, the LED's number, seconds, the look. Gives linear red, green, blue.
  const EFFECTS = [
    ['Döngü', (x, i, t, l) => along(l.palette, x * 0.6 + t / l.period)],
    ['Nefes', (x, i, t, l) => { const p = t / l.period * 2, n = Math.floor(p); return dim(l.palette[n % l.palette.length], 0.08 + 0.92 * (0.5 - 0.5 * Math.cos(p * 2 * Math.PI))); }],
    ['Mum', (x, i, t) => dim([1, 0.52, 0.16], 0.42 + 0.34 * noise(t * 2.2, 3) + 0.24 * noise(x * 7, t * 3.4))],
    ['Ateş', (x, i, t) => { const v = 0.62 * noise(x * 11, t * 1.5) + 0.38 * noise(i * 0.55, t * 4.2); return dim(ramp(FIRE, v * 1.35 - 0.12), 0.22 + 0.78 * smooth(0.2, 0.82, v)); }],
    ['Okyanus', (x, i, t) => { const w = 0.5 + 0.27 * Math.sin(x * 9 + t * 0.55) + 0.23 * Math.sin(x * 21 - t * 0.9 + Math.sin(t * 0.2) * 2); return dim(ramp(SEA, w), 0.34 + 0.66 * w * w); }],
    // One soft flash in 6 s at most.
    ['Fırtına', (x, i, t) => {
      const n = Math.floor(t / 6), age = t - n * 6 - 1 - hash(n) * 3, at = hash(n, 7);
      const flash = age > 0 ? Math.min(1, age / 0.12) * Math.exp(-age * 2.6) * Math.exp(-(((x - at) * 3.4) ** 2)) : 0;
      return blend(dim([0.2, 0.3, 0.62], 0.18 + 0.5 * noise(x * 6 + t * 0.35, t * 0.22)), [0.86, 0.91, 1], flash * 0.85);
    }],
    ['4-7-8 nefes', (x, i, t, l) => { const p = t % 19; return dim(l.palette[0], 0.06 + 0.94 * (p < 4 ? smooth(0, 4, p) : p < 11 ? 1 : 1 - smooth(11, 19, p))); }],
    ['Gökkuşağı', (x, i, t, l) => hsv((((x - t / l.period) % 1) + 1) % 1, 0.92, 1)],
    ['Nabız', (x, i, t, l) => {
      const p = t % 1.5 - Math.abs(x - 0.5) * 0.5, beat = d => { const q = p - d; return q > 0 ? Math.min(1, q / 0.09) * Math.exp(-q * 5.5) : 0; };
      return dim(l.palette[0], 0.1 + 0.9 * Math.min(1, beat(0) + 0.65 * beat(0.3)));
    }],
    ['Kutup ışığı', (x, i, t) => {
      const curtain = smooth(0.22, 0.85, noise(x * 5 + t * 0.16, t * 0.12)), fold = 0.45 + 0.55 * noise(x * 26 - t * 0.5, t * 0.4);
      return dim(ramp(SKY, smooth(0.15, 0.85, noise(x * 2.6 - t * 0.07, 9 + t * 0.05))), 0.1 + 0.9 * curtain * fold);
    }],
    ['Plazma', (x, i, t, l) => { const v = Math.sin(x * 9 + t * 0.8) + Math.sin(x * 15 - t * 0.6) + Math.sin((x + 0.3 * Math.sin(t * 0.31)) * 12); return dim(along(l.palette, v / 6 + 0.5), 0.55 + 0.15 * v); }],
    ['Pırıltı', (x, i, t, l) => { const p = 2.4 + 3 * hash(i, 1), at = t / p + hash(i, 2); return dim(l.palette[Math.floor(hash(i, Math.floor(at)) * l.palette.length)], 0.12 + 0.88 * Math.sin((at % 1) * Math.PI) ** 14); }],
    ['müzik ritmi', (x, i, t, l) => { const m = music.levels(t), d = Math.abs(x - 0.5) * 2; return dim(along(l.palette, x * 0.7 + t * 0.03), clamp(0.08 + m.bass * (1.15 - d) + 0.55 * m.high * noise(i * 0.8, t * 5), 0, 1)); }],
  ];
  const MOODS = [['Gün batımı', ['#FF6E0A', '#FF1450', '#FFAA28', '#AA146E']], ['Kor', ['#FF2800', '#FF8C14', '#DC0A14']],
    ['Deniz', ['#005AFF', '#00D2AA', '#1428DC', '#3CBEFF']], ['Orman', ['#14BE32', '#BEC814', '#00966E', '#F09614']], ['Gece', ['#192DE6', '#0096BE', '#8228BE']]];
  const music = {
    // Stands in for the sound of the PC, as a browser page hears none.
    levels(t) {
      if (!media.playing) return { bass: 0, mid: 0, high: 0 };
      const beat = t * 1.6 % 1;
      return { bass: Math.exp(-beat * 3.2) * (0.75 + 0.25 * noise(t, 2)), mid: 0.25 + 0.5 * noise(t * 2.4, 5), high: 0.15 + 0.6 * noise(t * 5, 8) * (t * 3.2 % 1 < 0.5 ? 1 : 0.5) };
    },
  };
  const styleOf = name => EFFECTS.findIndex(e => e[0] === name);
  const lamp = {
    linked: true, linking: false, power: true, bright: 72,
    look: { style: styleOf('Kutup ışığı'), color: rgb('#FF7814'), period: 16, palette: MOODS[0][1].map(rgb) },
  };
  const colorAt = (look, x, i, t) => look.style < 0 ? look.color : EFFECTS[look.style][1](x, i, t, look);
  const moves = look => look.style >= 0;
  // The words of text.rs.
  const doing = () => !lamp.linked ? (lamp.linking ? 'bağlanıyor' : 'bağlı değil') : !lamp.power ? 'kapalı'
    : lamp.look.style === styleOf('müzik ritmi') ? 'müzik ritmi' : lamp.look.style >= 0 ? `animasyon: ${EFFECTS[lamp.look.style][0]}`
    : lamp.look.kelvin ? `beyaz ${lamp.look.kelvin} K` : `renk ${hex(lamp.look.color)}`;
  function setLamp(change) { Object.assign(lamp, change); emit('lamp'); }
  const setLook = change => setLamp({ look: { ...lamp.look, kelvin: 0, ...change } });
  // The strongest colour on the strip right now.
  function lampColor(t = performance.now() / 1000) {
    let best = [0, 0, 0];
    for (let i = 0; i < 24; i++) { const c = colorAt(lamp.look, i / 23, i * 4, calm() ? 7.3 : t); if (Math.max(...c) > Math.max(...best)) best = c; }
    return dim(best, 1 / Math.max(0.001, ...best));
  }

  // What every drawing of the strip shares: which look, how a new one spreads from the middle, how much is lit.
  class Leds {
    constructor(state = lamp) {
      this.lamp = state; this.look = this.old = state.look;
      this.wave = new Spring(1, 26, 10.5, 0.002);
      this.lit = new Spring(state.linked && state.power ? 1 : 0, 30, 11, 0.002);
      this.bright = new Spring(state.bright / 100, 200, 28, 0.002);
      this.time = 7.3;
    }
    // Reads the lamp; `look` can show another one, such as a preview.
    sync(look = this.lamp.look) {
      if (look !== this.look) {
        const same = look.style === this.look.style && look.style >= 0;
        if (!same) { this.old = this.look; this.wave.jump(0).to(1); }
        this.look = look;
      }
      this.lit.to(this.lamp.linked && this.lamp.power ? 1 : 0);
      this.bright.to(this.lamp.bright / 100);
    }
    step(dt) {
      if (!calm()) this.time += dt;
      const a = this.wave.step(dt), b = this.lit.step(dt), c = this.bright.step(dt);
      return a || b || c || (!calm() && this.lit.value > 0 && moves(this.look));
    }
    // Colour at full strength and its level 0..1; `far` is 0 in the middle and 1 at the ends.
    at(x, i, far) {
      const w = clamp((this.wave.value * 1.35 - far) / 0.35, 0, 1);
      let c = colorAt(this.look, x, i, this.time);
      if (w < 1) c = blend(colorAt(this.old, x, i, this.time), c, w);
      const top = Math.max(c[0], c[1], c[2], 0.001);
      const on = clamp((this.lit.value * 1.25 - far) / 0.25, 0, 1);
      return [dim(c, 1 / top), top * on];
    }
  }

  function fit(canvas, w, hgt) {
    const d = Math.min(2, devicePixelRatio || 1);
    if (canvas.width !== Math.round(w * d) || canvas.height !== Math.round(hgt * d)) { canvas.width = Math.round(w * d); canvas.height = Math.round(hgt * d); }
    const g = canvas.getContext('2d');
    g.setTransform(d, 0, 0, d, 0, 0); g.clearRect(0, 0, w, hgt);
    return g;
  }
  const token = name => getComputedStyle(document.documentElement).getPropertyValue(name).trim();

  // The strip as a control: the LEDs up to the brightness are lit.
  function ledBar({ height = 24, label = 'Parlaklık', step = 1 } = {}) {
    const canvas = h('canvas', { 'aria-hidden': true });
    const input = h('input', { type: 'range', min: 1, max: 100, step, value: lamp.bright, 'aria-label': label });
    const el = h('div', { class: 'ledbar', style: `--h:${height}px` }, canvas, input);
    const leds = new Leds();
    el.leds = leds; el.input = input;
    const paint = dt => {
      if (!el.isConnected || !el.offsetWidth) return false;
      const more = leds.step(dt), w = el.offsetWidth, n = Math.max(8, Math.floor((w + 4) / 12)), pitch = (w + 4) / n;
      const g = fit(canvas, w, height), edge = token('--edge');
      const cut = leds.bright.value * n;
      for (let i = 0; i < n; i++) {
        const [c, l] = leds.at((i + 0.5) / n, i, Math.abs((i + 0.5) / n * 2 - 1)), part = clamp(cut - i, 0, 1), x = i * pitch;
        g.beginPath(); g.roundRect(x + 0.5, 0.5, pitch - 5, height - 1, 2);
        g.strokeStyle = edge; g.globalAlpha = 1 - 0.75 * part * clamp(l * 3, 0, 1); g.lineWidth = 1; g.stroke(); g.globalAlpha = 1;
        if (l * part > 0.004) { g.fillStyle = css(c, (0.25 + 0.75 * l) * part * clamp(l * 12, 0, 1)); g.beginPath(); g.roundRect(x, 0, pitch - 4, height, 2); g.fill(); }
      }
      return more;
    };
    el.sync = look => {
      leds.sync(look); input.value = lamp.bright; input.setAttribute('aria-valuetext', `Yüzde ${lamp.bright}`);
      input.disabled = !lamp.linked; run(paint);
    };
    input.addEventListener('input', () => setLamp({ bright: +input.value }));
    on('lamp', () => el.sync()); on('theme', () => run(paint));
    new ResizeObserver(() => run(paint)).observe(el);
    el.sync();
    return el;
  }

  /* What plays; neutral sample data */
  const SONGS = [
    { title: 'Birinci örnek şarkı', artist: 'Örnek sanatçı', art: 'assets/kapak-1.svg', accent: '#E4572E', total: 214 },
    { title: 'Adı bilerek uzun tutulmuş ikinci örnek şarkı', artist: 'Başka bir örnek sanatçı', art: 'assets/kapak-2.svg', accent: '#3FB68B', total: 187 },
    { title: 'Üçüncü örnek şarkı', artist: 'Örnek topluluk', art: 'assets/kapak-3.svg', accent: '#5B8DEF', total: 246 },
  ];
  const media = {
    at: 0, playing: true, pos: 72, volume: 42, muted: false,
    apps: [{ name: 'Spotify', percent: 80, muted: false }, { name: 'Tarayıcı', percent: 60, muted: false }, { name: 'Discord', percent: 36, muted: true }],
    get song() { return SONGS[this.at]; },
  };
  function setMedia(change) { Object.assign(media, change); emit('media'); }
  const skip = d => setMedia({ at: (media.at + d + SONGS.length) % SONGS.length, pos: 0 });
  setInterval(() => {
    if (!media.playing || document.hidden) return;
    media.pos += 1;
    if (media.pos >= media.song.total) { skip(1); emit('track'); } else emit('second');
  }, 1000);
  const clock = s => `${String(Math.floor(s / 60)).padStart(2, '0')}:${String(Math.floor(s % 60)).padStart(2, '0')}`;

  function seek() {
    const now = h('span', { class: 'mono' }), end = h('span', { class: 'mono' });
    const input = h('input', { type: 'range', min: 0, max: 1, step: 1, 'aria-label': 'Şarkının yeri' });
    const el = h('div', { class: 'seek' }, now, input, end);
    el.sync = () => {
      input.max = media.song.total; input.value = media.pos;
      input.style.setProperty('--v', `${media.pos / media.song.total * 100}%`);
      input.style.setProperty('--ink', media.song.accent);
      input.setAttribute('aria-valuetext', clock(media.pos));
      now.textContent = clock(media.pos); end.textContent = clock(media.song.total);
    };
    input.addEventListener('input', () => { media.pos = +input.value; emit('second'); });
    on('second', el.sync); on('media', el.sync); el.sync();
    return el;
  }
  function transport() {
    const play = iconBtn('pause', 'Duraklat', () => setMedia({ playing: !media.playing }), true);
    const el = h('div', { class: 'transport' }, iconBtn('prev', 'Önceki parça', () => { skip(-1); emit('track'); }, true), play, iconBtn('next', 'Sonraki parça', () => { skip(1); emit('track'); }, true));
    const sync = () => { setGlyph(play, media.playing ? 'pause' : 'play'); play.ariaLabel = play.title = media.playing ? 'Duraklat' : 'Oynat'; };
    on('media', sync); sync();
    return el;
  }
  function cover(size) {
    const img = h('img', { class: 'cover', width: size, height: size, alt: '' });
    const sync = () => { if (img.getAttribute('src') !== media.song.art) img.src = media.song.art; };
    on('media', sync); sync();
    return img;
  }

  /* Nyx: the crescent of island.slint, frame for frame at 16 a second */
  const ORBIT = 'M22.84 9.16 L22.97 9.57 L22.89 10.05 L22.62 10.59 L22.17 11.18 L21.53 11.80 L20.72 12.45 L19.75 13.11 L18.65 13.77 L17.43 14.43 L16.11 15.06 L14.73 15.65 L13.29 16.21 L11.84 16.70 L10.40 17.14 L8.98 17.50 L7.63 17.78 L6.36 17.98 L5.19 18.10 L4.16 18.12 L3.26 18.06 L2.54 17.90 L1.98 17.66 L1.62 17.34 L1.45 16.94';
  const BEHIND = 'M1.49 17.10 L1.44 16.67 L1.57 16.19 L1.88 15.65 L2.38 15.07 L3.03 14.46 L3.85 13.83 L4.81 13.19 L5.90 12.55 L7.09 11.91 L8.37 11.30 L9.72 10.73 L11.11 10.19 L12.51 9.71 L13.92 9.29 L15.29 8.93 L16.61 8.65 L17.85 8.44 L19.00 8.32 L20.03 8.28 L20.93 8.32 L21.68 8.45 L22.26 8.66 L22.68 8.94 L22.91 9.30';
  const MOON = 'M13.64 4.07 L12.20 3.66 L10.72 3.50 L9.23 3.61 L7.78 3.99 L6.43 4.62 L5.21 5.49 L4.17 6.55 L3.33 7.79 L2.73 9.16 L2.39 10.61 L2.31 12.10 L2.49 13.58 L2.94 15.01 L3.64 16.33 L4.57 17.50 L5.69 18.49 L6.96 19.26 L8.36 19.79 L9.83 20.06 L11.32 20.07 L12.79 19.81 L14.19 19.28 L15.47 18.52 L16.60 17.54 L15.50 17.74 L14.39 17.76 L13.28 17.61 L12.22 17.27 L11.22 16.78 L10.32 16.12 L9.53 15.33 L8.88 14.42 L8.39 13.42 L8.06 12.36 L7.91 11.25 L7.94 10.14 L8.15 9.04 L8.53 8.00 L9.08 7.02 L9.77 6.15 L10.60 5.40 L11.53 4.80 L12.56 4.35 L13.64 4.07 Z';
  const NYX_SAYS = { idle: 'Nyx', listening: 'Nyx dinliyor', thinking: 'Nyx düşünüyor', speaking: 'Nyx konuşuyor', happy: 'Nyx', sleeping: 'Nyx uyuyor', error: 'Nyx' };
  function crescent(size) {
    const line = Math.min(1.15, 1.4 * 24 / size);
    const t = document.createElement('template');
    t.innerHTML = `<svg class="nyx" role="img" aria-label="Nyx" viewBox="0 0 24 24" width="${size}" height="${size}" fill="none" stroke="currentColor" stroke-linecap="round" stroke-linejoin="round" overflow="visible"><g class="all">
      <g class="ears" stroke-width="1.1"><path d="M24.42 6.98 A13.4 13.4 0 0 1 24.42 17.02 M-0.42 17.02 A13.4 13.4 0 0 1 -0.42 6.98"/><path class="acc" d="M25.79 4.29 A15.8 15.8 0 0 1 25.79 19.71 M-1.79 19.71 A15.8 15.8 0 0 1 -1.79 4.29"/></g>
      <g class="talk" stroke-width=".9"><path d="M25.2 10V14 M26.9 8.75V15.25 M-1.2 10V14 M-2.9 8.75V15.25"/><path class="acc" d="M28.6 10.5V13.5 M30.3 11.25V12.75 M-4.6 10.5V13.5 M-6.3 11.25V12.75"/></g>
      <path class="behind" d="${BEHIND}" stroke-width="${line}"/><circle cx="10.6" cy="11.8" r="9.335" class="back" stroke="none"/><path d="${MOON}" fill="currentColor" stroke="none"/>
      <path d="${ORBIT}" class="cut" stroke-width="${2.8 * line}" stroke-linecap="butt"/><path class="front" d="${ORBIT}" stroke-width="${line}"/>
      <path class="glad" d="M12.3 11.2 Q13.3 9.3 14.3 11.2 M15.1 11.2 Q16.1 9.3 17.1 11.2" stroke-width=".9"/>
      <path class="bad" d="M12.5 9.5 L14.1 11.3 M14.1 9.5 L12.5 11.3 M15.3 9.5 L16.9 11.3 M16.9 9.5 L15.3 11.3" stroke-width=".9"/><g class="eyes" fill="currentColor" stroke="none"><rect rx=".95"/><rect rx=".95"/></g><rect class="mouth" fill="currentColor" stroke="none" rx=".5"/>
      <circle class="moon acc-fill" r=".9" stroke="none"/><g class="dots" fill="currentColor" stroke="none"><circle cx="20.6" cy="4.6" r=".45"/><circle cx="22.6" cy="3" r=".575"/><circle cx="24.6" cy="1.4" r=".7"/></g>
      <path class="z acc-quiet" d="M0 0h2.4L0 3h2.4" stroke-width=".8"/></g></svg>`;
    const svg = t.content.firstChild, $ = s => svg.querySelector(s);
    const all = $('.all'), ears = $('.ears').children, eyes = $('.eyes').children, dots = $('.dots').children;
    const show = (s, v) => { $(s).style.display = v ? '' : 'none'; };
    svg.frame = (s, state, { voice = 0, jump = 9 } = {}) => {
      const still = calm(), thinking = state === 'thinking', asleep = state === 'sleeping', u = 24 / size;
      if (svg.dataset.state !== state) {
        svg.dataset.state = state; svg.setAttribute('aria-label', NYX_SAYS[state]);
        show('.ears', state === 'listening'); show('.talk', state === 'speaking'); show('.mouth', state === 'speaking');
        show('.glad', state === 'happy'); show('.bad', state === 'error'); show('.eyes', state !== 'happy' && state !== 'error'); show('.dots', thinking); show('.z', asleep);
      }
      const leap = !still && jump < 0.42 ? -Math.sin(jump / 0.42 * Math.PI) * 10 * size / 64 : 0;
      const bob = still ? 0 : state === 'happy' && s % 1.8 < 0.6 ? -6 * size / 64 * Math.abs(Math.sin(s % 1.8 / 0.6 * 2 * Math.PI)) : Math.sin(s / 3.2 * 2 * Math.PI) * size / 64;
      all.setAttribute('transform', `translate(0 ${((leap + bob) * u).toFixed(3)})`);
      const pulse = still ? 1 : 0.675 + 0.325 * Math.sin(s / 0.9 * 2 * Math.PI);
      ears[0].style.opacity = pulse; ears[1].style.opacity = Math.min(1, 1.35 - pulse);
      const wide = leap ? 2.3 : asleep ? 1.8 : 1.9, shut = !still && s % 4.1 < 0.11, tall = asleep || shut ? 0.9 : leap ? 3.7 : 3.1;
      const y = (asleep ? 11 : 10.4) - (thinking ? 0.6 : 0);
      [12.35, 15.15].forEach((x, i) => {
        const e = eyes[i]; e.setAttribute('x', x + (thinking ? 0.5 : 0) + (1.9 - wide) / 2); e.setAttribute('y', y - tall / 2); e.setAttribute('width', wide); e.setAttribute('height', tall);
      });
      if (state === 'speaking') { const m = 0.5 + Math.floor(voice * 3.99) * 0.6, e = $('.mouth'); e.setAttribute('x', 13.9); e.setAttribute('y', 13.6 - m / 2); e.setAttribute('width', 1.6); e.setAttribute('height', m); }
      const a = s / 1.6 * 2 * Math.PI, mx = 12.2 + 10.72 * Math.cos(a) + 0.889 * Math.sin(a), my = 13.2 - 3.9 * Math.cos(a) + 2.444 * Math.sin(a);
      const front = Math.sin(a) > 0 || (mx - 10.6) ** 2 + (my - 11.8) ** 2 > 92;
      show('.moon', thinking && front); $('.moon').setAttribute('cx', mx); $('.moon').setAttribute('cy', my);
      if (thinking) for (let i = 0; i < 3; i++) { const p = s % 1.2 - i * 0.2; dots[i].style.opacity = still || (p >= 0 && p < 0.6) ? 1 : 0.3; }
      if (asleep) { const r = still ? 0.3 : s % 2 / 2; $('.z').setAttribute('transform', `translate(${19.5 + 2 * r} ${3 - 5 * r})`); $('.z').style.opacity = 1 - 0.8 * r; }
    };
    // The line gets relatively thicker as Nyx gets smaller, as in island.slint.
    svg.weight = px => { const l = Math.min(1.15, 1.4 * 24 / px); $('.behind').setAttribute('stroke-width', l); $('.front').setAttribute('stroke-width', l); $('.cut').setAttribute('stroke-width', 2.8 * l); };
    svg.frame(0, 'idle');
    return svg;
  }

  /* The self-check: name, state, word, line, action, all from hub/src/check.rs */
  const WORDS = ['iyi', 'dikkat', 'çalışmıyor', 'kapalı'];
  const CHECKS = [
    { id: 'mic', name: 'Mikrofon', state: 0, line: 'Açık, ses geliyor.' },
    { id: 'hear', name: 'Dinleme', state: 0, line: '"Nyx" demeni bekliyor.' },
    { id: 'speech', name: 'Konuşma tanıma', state: 0, line: 'Whisper, ekran kartında.' },
    { id: 'gpu', name: 'Ekran kartı', state: 0, line: 'Whisper yüklü.' },
    { id: 'reply', name: 'Sesli yanıt', state: 0, line: 'Seçili ses yerinde.' },
    { id: 'ai', name: 'Yapay zekâ', state: 1, line: 'Sohbet modeli yok.', action: 'Modelleri indir' },
    { id: 'screen', name: 'Ekran ajanı', state: 0, line: 'Program ve modeli yerinde.' },
    { id: 'keys', name: 'Kısayollar', state: 0, line: "Hepsi Nyx'te." },
    { id: 'island', name: 'Dinamik ada', state: 0, line: 'Açık; onaylar orada sorulur.' },
    { id: 'net', name: 'İnternet', state: 0, line: 'Bağlı.' },
    { id: 'spotify', name: 'Spotify', state: 3, line: 'Kurulmadı.' },
    { id: 'folders', name: 'Klasörler', state: 2, line: 'Klasör seçilmedi; dosya komutları çalışmaz.', action: 'Klasör seç' },
  ];
  const GOOD = { ai: 'Sohbet ve serbest cümle modelleri yerinde.', folders: '1 klasör seçili.' };
  const troubles = () => [2, 1].flatMap(s => CHECKS.filter(c => c.state === s));
  const verdict = () => {
    const bad = CHECKS.filter(c => c.state === 2), care = CHECKS.filter(c => c.state === 1);
    const list = bad.length ? bad : care, more = bad.length ? care.length : 0;
    return !list.length ? `Açık olan her şey çalışıyor. ${CHECKS.filter(c => c.state === 3).length} bölüm kapalı.`
      : `${bad.length ? 'Çalışmayan' : 'Dikkat isteyen'}: ${list.map(c => c.name).join(', ')}${more ? `; ${more} sorun daha var` : ''}.`;
  };
  function mend(id) { const c = CHECKS.find(x => x.id === id); Object.assign(c, { state: 0, line: GOOD[id], action: '', busy: false }); emit('check'); }
  // The button of a row. The download is only acted out here.
  function act(id) {
    const c = CHECKS.find(x => x.id === id);
    if (c.busy) return;
    if (id === 'folders') return mend(id);
    c.busy = true; c.line = 'Modeller iniyor.'; c.action = 'İndiriliyor…'; emit('check');
    setTimeout(() => mend(id), 2600);
  }

  const SCENES = [
    ['Parti', ['#FF0080', '#FFD500', '#00E1FF', '#7CFF00'], 5, 100], ['Gün batımı', ['#FF5E3A', '#FF9A3D', '#D6336C'], 45, 60],
    ['Okyanus', ['#043C7A', '#0A84C6', '#16D2C8'], 30, 55], ['Kuzey ışıkları', ['#0FD99A', '#1B7BFF', '#9B3DFF'], 35, 55], ['Cyberpunk', ['#FF0A78', '#6A00FF', '#00E5FF'], 14, 80],
  ].map(([name, colors, period, bright]) => ({ name, colors, period, bright }));
  const applyScene = s => setLamp({ bright: s.bright, power: true, look: { ...lamp.look, kelvin: 0, style: 0, period: s.period, palette: s.colors.map(rgb) } });

  /* ------------------------------------------------------------------ what the five samples share beyond the first three */

  /* The clock. `?saat=21:10` starts the page at that time, for pictures. */
  let ahead = 0;
  const asked = /[?&]saat=(\d\d):(\d\d)/.exec(location.search);
  if (asked) { const d = new Date(); ahead = -d; d.setHours(+asked[1], +asked[2], 0, 0); ahead += +d; }
  const now = () => new Date(Date.now() + ahead);
  const hm = (d = now()) => `${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  const today = (hour, minute = 0, day = 0) => { const d = now(); d.setDate(d.getDate() + day); d.setHours(hour, minute, 0, 0); return d; };
  let minuteWas = hm();
  setInterval(() => { const m = hm(); if (m !== minuteWas) { minuteWas = m; emit('minute'); } }, 1000);
  // Runs `fn` now and on every named event; gives the element back.
  const live = (el, fn, ...names) => { const f = () => fn(el); names.forEach(n => on(n, f)); f(); return el; };

  /* Lamp: connecting takes a moment */
  const LAMP_NAME = 'Masa ışığı';
  let linkTimer = 0;
  function link() {
    if (lamp.linked || lamp.linking) return;
    setLamp({ linking: true });
    linkTimer = setTimeout(() => { setLamp({ linking: false, linked: true, power: true }); emit('linked'); }, 1100);
  }
  function unlink() { clearTimeout(linkTimer); setLamp({ linking: false, linked: false }); }
  lamp.linked = false;
  // Holding a lamp page open in a picture: ?bagli=1 starts connected.
  if (/[?&]bagli=1/.test(location.search)) lamp.linked = true;
  const COLORS = [['Kırmızı', '#FF0000'], ['Turuncu', '#FF7814'], ['Sarı', '#FFD500'], ['Yeşil', '#14BE32'], ['Turkuaz', '#16D2C8'], ['Mavi', '#0A3CFF'], ['Lacivert', '#1428DC'], ['Mor', '#8228BE'], ['Pembe', '#FF1493'], ['Beyaz', '#FFFFFF']].map(([name, code]) => ({ name, hex: code }));

  /* Every setting of Asistan, Pano and Ayarlar in one place; setA tells who shows it */
  const A = {
    voice: true, speak: true, voiceName: 0, rate: 100, pitch: 100, talk: true, song: true, cloud: 0, agy: false, claude: false, memory: true, log: false,
    city: 'Ankara', calendar: 'C:\\Takvim\\takvim.ics', sites: [['sitem', 'https://ornek.com']], folders: [], routines: [['çıkıyorum', 'ışığı kapat, müziği durdur'], ['film izleyeceğim', 'ışığı mor yap, ışığı yüzde 20 yap']],
    clip: true, clipPause: false, clipPaste: true, exclude: '',
    boot: true, island: true, mascot: 0, warn: true, perDay: 4, quiet: true, quietFrom: 23, quietTo: 8, saves: true,
    game: true, lowHealth: 30,
  };
  const VOICES = ['Nyx Doğal', 'Nyx Doğal (hafif)'], CLOUDS = ['Kapalı', 'agy', 'Claude'], MASCOTS = ['Hilal', 'Nyx kız'];
  const yes = v => v ? 'Açık' : 'Kapalı', count = (n, word, none) => n ? `${n} ${word}` : none;
  function setA(change) {
    Object.assign(A, change);
    const c = CHECKS.find(x => x.id === 'folders'), n = A.folders.length;
    if ('folders' in change) { Object.assign(c, { state: n ? 0 : 2, line: n ? `${n} klasör seçili.` : 'Klasör seçilmedi; dosya komutları çalışmaz.', action: n ? '' : 'Klasör seç' }); emit('check'); }
    emit('assistant');
  }
  // The topics of the Asistan page. `flag` is a switch in A, `pick` a choice, `list` a list the user keeps, `text` a field.
  const TOPICS = [
    { id: 'voice', name: 'Sesli komut', flag: 'voice', value: () => A.voice ? 'Açık, Win+Alt+N' : 'Kapalı', note: '"Nyx" de, Win+Alt+N kısayolunu basılı tut ya da adadaki Nyx\'e dokun. Ses bu bilgisayarda tanınır, kaydedilmez.' },
    { id: 'speak', name: 'Sesli yanıt', flag: 'speak', value: () => A.speak ? `Açık, ${VOICES[A.voiceName]}` : 'Kapalı', note: 'Nyx komutların sonucunu sesle söyler. Ses bu bilgisayarda üretilir.' },
    { id: 'talk', name: 'Sohbet', flag: 'talk', value: () => yes(A.talk), note: 'Komut olmayan sözlere bu bilgisayardaki yapay zekâ karşılık verir. Dünyayla ilgili sorular, yalnızca Bulut yardımı açıksa, seçtiğin hesaba gider.' },
    { id: 'song', name: 'Şarkı tanıma', flag: 'song', value: () => yes(A.song), note: '"Bu şarkı ne?" dersen çalanı birkaç saniye dinler. Ses gitmez; ondan çıkarılan kısa bir iz Shazam\'ın sunucularına gider.' },
    { id: 'cloud', name: 'Bulut yardımı', pick: 'cloud', options: CLOUDS, value: () => CLOUDS[A.cloud], note: 'Birden çok komut ya da soru içeren cümleleri giriş yaptığın hesaba gönderir. Yalnızca söylediğin cümle gider.' },
    { id: 'accounts', name: 'Hesaplar', accounts: true, value: () => [A.agy && 'agy', A.claude && 'Claude'].filter(Boolean).join(', ') || 'Giriş yapılmadı', note: 'Giriş kendi penceresinde açılır. Nyx kodu ya da oturumu görmez, saklamaz.' },
    { id: 'sites', name: 'Siteler', list: 'sites', labels: ['Site adı', 'Bağlantı'], places: ['sitem', 'https://ornek.com'], value: () => count(A.sites.length, 'site', 'Yok'), empty: 'Henüz site yok.', note: '"sitemi aç" gibi sesli komutlarda kullanılan kendi site adların.' },
    { id: 'folders', name: 'Dosya klasörleri', list: 'folders', labels: ['Klasör yolu'], places: ['C:\\Projects'], value: () => count(A.folders.length, 'klasör', 'Seçilmedi'), empty: 'Klasör seçilmedi; dosya komutları çalışmaz.', note: 'Dosya komutları yalnızca bu klasörlerde çalışır ve dosya içeriği buluta gitmez.' },
    { id: 'routines', name: 'Rutinler', list: 'routines', labels: ['Rutinin sözü', 'Rutinin komutları'], places: ['çıkıyorum', 'ışığı kapat, müziği durdur'], value: () => count(A.routines.length, 'rutin', 'Yok'), empty: 'Henüz rutin yok.', note: 'Kendi sözün, yazdığın komutları sırayla yapar. Komutları virgülle ayır; en çok 6 komut.' },
    { id: 'mcp', name: 'Kendi araçların (MCP)', value: () => 'Yok', note: 'Her çağrı önce adada onayına sunulur; onayladığın aracın yanıtı buluta gider.' },
    { id: 'weather', name: 'Hava durumu', text: 'city', place: 'Ankara', label: 'Şehir', value: () => A.city || 'Şehir yazılmadı', note: "Yazdığın şehrin adı Open-Meteo'ya gönderilir; veriler de oradan gelir." },
    { id: 'calendar', name: 'Takvim', text: 'calendar', mono: true, place: 'C:\\Takvim\\takvim.ics', label: 'Dosya', value: () => A.calendar || 'Dosya seçilmedi', note: 'Etkinlikler "bugün ne var" deyince söylenir; dosya yalnızca bu bilgisayarda okunur.' },
    { id: 'memory', name: 'Hafıza', flag: 'memory', value: () => yes(A.memory), note: 'Söylediklerin ve yanıtlar yalnızca bu bilgisayarda saklanır.' },
    { id: 'log', name: 'Komut kaydı', flag: 'log', value: () => yes(A.log), note: 'Duyulan cümleyi ve yapılanı bu bilgisayarda bir dosyaya yazar; ses yazılmaz.' },
  ];
  // Says what is wrong with a new line of a list, or nothing.
  function wrongLine(key, v) {
    if (v.some(x => !x)) return 'Boş bırakma, sonra ekle.';
    if (key === 'sites' && !/^https?:\/\/\S+\.\S+/.test(v[1])) return 'Bağlantı https:// ile başlamalı.';
    if (key === 'folders' && !/^[a-z]:\\/i.test(v[0])) return 'Yol C:\\ gibi bir sürücüyle başlamalı.';
    if (key === 'routines' && A.routines.some(r => r[0] === v[0])) return `"${v[0]}" için bir rutin zaten var.`;
    if (key === 'routines' && v[1].split(',').length > 6) return 'En çok 6 komut yazılabilir.';
    return '';
  }
  const addLine = (key, v) => wrongLine(key, v) || (setA({ [key]: [...A[key], v.length > 1 ? v : v[0]] }), '');
  const dropLine = (key, line) => setA({ [key]: A[key].filter(x => x !== line) });

  const REACTIONS = [['Müzikle yaşa', 'Bölüm, melodi ve vuruş birlikte'], ['Bas parlaklığı', 'Bas güçlendikçe renk parlar'], ['Bas vuruşu', 'Her bas vuruşunda parlar, söner'], ['Tizle renk', 'Tiz sesler rengi değiştirir'], ['Vuruşta renk', 'Her vuruşta sıradaki renge geçer'], ['Enerjiyle tur', 'Ses yükseldikçe renk hızlı döner'], ['Spektrum', 'Bas kırmızı, orta yeşil, tiz mavi']];
  const GAME = [['Can düşük', 'Can azaldıkça renk derinleşir', true, '#B00010'], ['Hasar', 'Vurulunca kısa bir parlama', true, '#FF2020'], ['İyileşme', 'Can artınca yumuşak bir geçiş', true, '#14BE32'], ['Bomba', 'Kurulunca hızlanan nabız (CS2)', true, '#FF7814'], ['Raunt kazanıldı', 'Raunt sonunda kısa bir renk (CS2, Valorant)', false, '#FFD500'], ['Ölüm', 'Işık birkaç saniye kararır', true, '#160406'], ['Ekran rengi', 'Işık ekrana hâkim olan rengi izler', false, '#2F6BFF']]
    .map(([name, line, value, color]) => ({ name, line, on: value, color }));
  const CLIPS = [
    { text: 'Toplantı notu: çizimler cuma günü teslim, ölçüler santimetre olacak.', app: 'Not Defteri', ago: 4 },
    { text: 'https://ornek.com/belgeler/kurulum', app: 'Tarayıcı', ago: 11 },
    { text: 'C:\\Projects\\ornek\\src\\main.rs', app: 'Dosya Gezgini', ago: 26 },
    { text: 'Masa 140 x 70 cm\nRaf 41 x 120 cm\nŞerit 3,2 m', app: 'Not Defteri', ago: 48 },
    { text: '#FF7814', app: 'Tarayıcı', ago: 95 },
    { text: 'Süt, ekmek, iki paket makarna, bulaşık deterjanı', app: 'Discord', ago: 130 },
  ];

  /* The day: schedules of Zamanlama, reminders, todos, the calendar file, spoken timers */
  const DAYS = ['Pzt', 'Sal', 'Çar', 'Per', 'Cum', 'Cmt', 'Paz'];
  const PLANS = [
    { id: 1, time: '07:30', act: 0, days: [1, 1, 1, 1, 1, 0, 0], on: true },
    { id: 2, time: '19:00', act: 2, scene: 'Gün batımı', days: [1, 1, 1, 1, 1, 1, 1], on: true },
    { id: 3, time: '23:45', act: 1, days: [1, 1, 1, 1, 1, 1, 1], on: true },
  ];
  const ACTS = ['Işığı aç', 'Işığı kapat', 'Sahne uygula'];
  const planText = p => p.act === 2 ? `${p.scene} sahnesi` : ACTS[p.act];
  const daysText = d => { const s = d.join(''); return s === '1111111' ? 'Her gün' : s === '1111100' ? 'Hafta içi' : s === '0000011' ? 'Hafta sonu' : d.map((v, i) => v && DAYS[i]).filter(Boolean).join(', ') || 'Bir kez'; };
  const setPlan = (p, change) => { if (p) Object.assign(p, change); PLANS.sort((a, b) => a.time.localeCompare(b.time)); emit('plan'); };
  const addPlan = p => { PLANS.push({ id: Date.now(), days: [1, 1, 1, 1, 1, 1, 1], on: true, act: 1, ...p }); setPlan(); };
  const dropPlan = p => { PLANS.splice(PLANS.indexOf(p), 1); setPlan(); };
  const inMinutes = m => { const d = new Date(+now() + m * 6e4); d.setSeconds(0, 0); return d; };
  const REMIND = [{ at: inMinutes(38), text: 'Çamaşırı as' }, { at: today(10, 0, 1), text: 'Toplantı' }];
  const EVENTS = [{ from: inMinutes(-190), to: inMinutes(-130), text: 'Örnek ders' }, { from: inMinutes(95), to: inMinutes(155), text: 'Örnek buluşma' }];
  const TIMERS = []; // { at, total, does, run }
  function addTimer(seconds, does, act) { TIMERS.push({ id: Date.now(), at: new Date(+now() + seconds * 1000), total: seconds, does, run: act }); emit('timer'); }
  setInterval(() => {
    for (const t of [...TIMERS]) if (now() >= t.at) { TIMERS.splice(TIMERS.indexOf(t), 1); const said = t.run(); note_(`${t.does}`, said); emit('timer'); reply(said, t.does); }
    for (const r of [...REMIND]) if (now() >= r.at) { REMIND.splice(REMIND.indexOf(r), 1); note_('Hatırlatma', r.text); emit('timer'); reply(`Hatırlatma: ${r.text}.`, ''); }
  }, 250);

  /* What Nyx did today, oldest first: { at, heard, said, about } */
  const DIARY = [
    { at: inMinutes(-206), heard: 'ışığı aç', said: 'Işığı açtım.', about: 'light', color: '#FF9A3D' },
    { at: inMinutes(-118), heard: 'sesi yüzde 40 yap', said: 'Ses yüzde 40.', about: 'volume' },
    { at: inMinutes(-73), heard: 'ışığı turuncu yap', said: 'Işığı turuncu yaptım.', about: 'light', color: '#FF7814' },
    { at: inMinutes(-21), heard: 'bu şarkı ne', said: 'Birinci örnek şarkı, Örnek sanatçı.', about: 'media' },
  ];
  function note_(heard, said, about = '') { const e = { at: now(), heard, said, about }; DIARY.push(e); emit('diary'); return e; }
  // What played: which song and when it began.
  const PLAYED = [[0, -204], [2, -200], [1, -196], [0, -121], [1, -117], [2, -114], [2, -46], [1, -42], [0, -39], [2, -35]].map(([song, m]) => ({ song, from: inMinutes(m), to: new Date(+inMinutes(m) + SONGS[song].total * 1000) }));

  /* Tolerant Turkish, as intent does: ı and i, ğ and g, ş and s are one letter */
  const fold = s => s.toLocaleLowerCase('tr').normalize('NFKD').replace(/[\u0300-\u036f]/g, '').replace(/ı/g, 'i').replace(/['’](?=\S)\S*/g, '').replace(/[^a-z0-9%:\s-]/g, ' ').replace(/\s+/g, ' ').trim();
  const has = (q, ...keys) => q.split(' ').some(w => keys.some(k => w === k || (k.length > 2 && w.startsWith(k))));
  const lower = s => s.toLocaleLowerCase('tr');
  const WORDS_N = { bir: 1, iki: 2, uc: 3, dort: 4, bes: 5, on: 10, yirmi: 20, otuz: 30, kirk: 40, elli: 50, altmis: 60, yetmis: 70, seksen: 80, doksan: 90, yuz: 100, yarim: 50 };
  const numberIn = q => { const m = /(?:^|\s|%)(\d{1,3})(?=\s|$|%)/.exec(q); if (m) return clamp(+m[1], 0, 100); const w = q.split(' ').filter(x => WORDS_N[x] && x !== 'yuz' && x !== 'bir'); return w.length ? Math.min(100, w.reduce((a, x) => a + WORDS_N[x], 0)) : null; };
  const FLAGS = [['voice', 'Sesli komut'], ['speak', 'Sesli yanıt'], ['talk', 'Sohbet'], ['song', 'Şarkı tanıma'], ['memory', 'Hafıza'], ['log', 'Komut kaydı'], ['clip', 'Pano geçmişi'], ['clipPaste', 'Seçince yapıştır'], ['boot', 'Windows ile başlat'], ['warn', 'Uyarılar'], ['quiet', 'Sessiz saatler'], ['game', 'Oyun tepkileri']];
  const DARK_LAMP = 'Işık bağlı değil.';
  // One command: { does, about, key, run() } where run gives Nyx's answer; null when nothing maps.
  function parseOne(text) {
    const q = fold(text).replace(/^(hey )?nyx /, '');
    if (!q) return null;
    const n = numberIn(q), off = has(q, 'kapat', 'sondur'), opens = has(q, 'ac', 'yak'), less = has(q, 'kis', 'azalt', 'dusur'), more = has(q, 'artir', 'yukselt');
    if (/^kubra\b/.test(q)) {
      const what = has(q, 'gecici', 'temizle') ? 'clean' : has(q, 'kilitle') ? 'lock' : has(q, 'uyku', 'uyut') ? 'sleep' : '';
      return what ? { does: 'Kübra onay ister', about: 'ask', run: () => { ask(what); return ''; } } : null;
    }
    const wait = /(?:^|\s)(\d+|bir|iki|uc|dort|bes|on|yirmi|otuz|kirk) (saniye|sn|dakika|dk|saat) sonra/.exec(q);
    if (wait) {
      const inner = parseOne(q.replace(wait[0], ' ')); if (!inner || inner.about === 'ask') return null;
      const amount = +wait[1] || WORDS_N[wait[1]], unit = wait[2][0] === 's' && wait[2] !== 'saat' ? ['saniye', 1] : wait[2] === 'saat' ? ['saat', 3600] : ['dakika', 60];
      return { does: `${amount} ${unit[0]} sonra ${inner.does}`, about: 'timer', run: () => { addTimer(amount * unit[1], inner.does, inner.run); return `Tamam, ${amount} ${unit[0]} sonra yapacağım.`; } };
    }
    if (/zamanlayici.*iptal/.test(q)) return { does: 'zamanlayıcıyı iptal eder', about: 'timer', run: () => { const had = TIMERS.length; TIMERS.length = 0; emit('timer'); return had ? 'Zamanlayıcıyı iptal ettim.' : 'Bekleyen zamanlayıcı yok.'; } };
    const remind = /(?:^|\s)saat (\d{1,2})(?::(\d\d))?\s*(?:de|da|te|ta)?\s+(.+?) hatirlat/.exec(q);
    if (remind) { const what = text.replace(/^.*?saat\s*\d{1,2}(?::\d\d)?\s*(?:['’]?\s?[dt][ea])?\s+/i, '').replace(/\s*hatırlat.*$/i, ''); const at = today(+remind[1], +(remind[2] ?? 0)); if (at < now()) at.setDate(at.getDate() + 1); return { does: `${hm(at)} için hatırlatma kurar`, about: 'remind', run: () => { REMIND.push({ at, text: what[0].toLocaleUpperCase('tr') + what.slice(1) }); emit('timer'); return `Tamam, ${hm(at)} için hatırlatma kurdum.`; } }; }
    const light = has(q, 'isik', 'isig', 'lamba', 'led', 'serit', 'parlaklig', 'parlaklik'), sound = /\bses(i|in|ini)?\b/.test(q);
    if (light && has(q, 'bagla')) return { does: 'ışığı bağlar', about: 'light', run: () => { if (lamp.linked) return 'Işık zaten bağlı.'; link(); return 'Işığa bağlanıyorum.'; } };
    const flag = FLAGS.find(f => fold(f[1]).split(' ').every(k => has(q, k)));
    if (flag && (off || opens)) return { does: `${flag[1]} ayarını ${off ? 'kapatır' : 'açar'}`, about: 'setting', key: flag[0], run: () => { setA({ [flag[0]]: !off }); return `${flag[1]} ${off ? 'kapandı' : 'açıldı'}.`; } };
    const lit = fn => () => lamp.linked ? fn() : DARK_LAMP;
    const color = COLORS.find(c => q.split(' ').some(w => w === fold(c.name) || w.length > 3 && w.startsWith(fold(c.name))));
    if (color) return { does: `ışığı ${lower(color.name)} yapar`, about: 'light', key: 'color', word: lower(color.name), run: lit(() => { setLamp({ power: true, look: { ...lamp.look, style: -1, kelvin: 0, color: rgb(color.hex) } }); return `Işığı ${lower(color.name)} yaptım.`; }) };
    const scene = SCENES.find(s => q.includes(fold(s.name)) && (has(q, 'sahne') || !EFFECTS.some(e => e[0] === s.name)));
    if (scene) return { does: `${scene.name} sahnesini uygular`, about: 'light', key: 'scene', word: scene.name, run: lit(() => { applyScene(scene); return `${scene.name} sahnesi uygulandı.`; }) };
    const at = EFFECTS.slice(0, 12).findIndex(e => q === fold(e[0]) || q.includes(fold(e[0])) && (light || has(q, 'animasyon', 'baslat', 'yap', 'ac')));
    if (at >= 0) return { does: `${EFFECTS[at][0]} animasyonunu başlatır`, about: 'light', key: 'effect', word: EFFECTS[at][0], run: lit(() => { setLamp({ power: true, look: { ...lamp.look, kelvin: 0, style: at } }); return `${EFFECTS[at][0]} animasyonu başladı.`; }) };
    if (light && n !== null) return { does: `parlaklığı yüzde ${Math.max(1, n)} yapar`, about: 'light', key: 'bright', word: `yüzde ${Math.max(1, n)}`, run: lit(() => { setLamp({ power: true, bright: Math.max(1, n) }); return `Parlaklık yüzde ${lamp.bright}.`; }) };
    if (light && (less || more)) return { does: less ? 'ışığı kısar' : 'ışığı artırır', about: 'light', key: 'bright', run: lit(() => { setLamp({ power: true, bright: clamp(lamp.bright + (less ? -15 : 15), 1, 100) }); return `Işık ${less ? 'kısıldı' : 'açıldı'}, yüzde ${lamp.bright}.`; }) };
    if (light && (off || opens)) return { does: off ? 'ışığı kapatır' : 'ışığı açar', about: 'light', key: 'power', run: lit(() => { setLamp({ power: !off }); return off ? 'Işığı kapattım.' : 'Işığı açtım.'; }) };
    const app = media.apps.find(a => has(q, fold(a.name)));
    if (app && (sound || n !== null) && (n !== null || off || opens)) return { does: `${app.name} sesini değiştirir`, about: 'volume', key: app.name, run: () => { if (n !== null) Object.assign(app, { percent: n, muted: false }); else app.muted = off; emit('media'); return app.muted ? `${app.name} sessiz.` : `${app.name} yüzde ${app.percent}.`; } };
    if (sound && n !== null) return { does: `sesi yüzde ${n} yapar`, about: 'volume', word: `yüzde ${n}`, run: () => { setMedia({ volume: n, muted: false }); return `Ses yüzde ${n}.`; } };
    if (sound && off) return { does: 'sesi kapatır', about: 'volume', run: () => { setMedia({ muted: true }); return 'Ses kapandı.'; } };
    if (sound && (less || more || opens)) return { does: less ? 'sesi kısar' : 'sesi açar', about: 'volume', run: () => { setMedia({ muted: false, volume: clamp(media.volume + (less ? -10 : 10), 0, 100) }); return `Ses ${less ? 'azaltıldı' : 'artırıldı'}, yüzde ${media.volume}.`; } };
    if (/bu sarki ne/.test(q)) return { does: 'çalanı söyler', about: 'media', run: () => `${media.song.title}, ${media.song.artist}.` };
    if (has(q, 'sonraki')) return { does: 'sonraki parçaya geçer', about: 'media', run: () => { skip(1); emit('track'); return 'Sonraki parçaya geçildi.'; } };
    if (has(q, 'onceki')) return { does: 'önceki parçaya geçer', about: 'media', run: () => { skip(-1); emit('track'); return 'Önceki parçaya geçildi.'; } };
    if (has(q, 'muzig', 'muzik', 'sarki', 'sarkiy')) {
      if (has(q, 'dur', 'durdur', 'duraklat', 'kapat')) return { does: 'müziği duraklatır', about: 'media', run: () => { setMedia({ playing: false }); return 'Duraklatıldı.'; } };
      if (has(q, 'cal', 'oynat', 'devam', 'ac')) return { does: 'müziği çalar', about: 'media', run: () => { setMedia({ playing: true }); return 'Oynatılıyor.'; } };
    }
    if (/kendini.*kontrol|ne(ler)? calismiyor/.test(q)) return { does: 'kendini kontrol eder', about: 'check', run: () => verdict() };
    if (/saat kac/.test(q)) return { does: 'saati söyler', about: 'time', run: () => `Saat ${hm()}.` };
    if (/bugun ne var/.test(q)) return { does: 'günü söyler', about: 'day', run: () => { const next = [...EVENTS.map(e => ({ at: e.from, text: e.text })), ...REMIND].filter(e => e.at > now() && e.at < today(24)).sort((a, b) => a.at - b.at); return next.length ? `Bugün ${next.map(e => `${hm(e.at)} ${e.text}`).join(', ')} var.` : 'Bugün başka bir şey yok.'; } };
    // These need the real Nyx; the sample answers with sample text.
    if (/\bhava\b/.test(q)) return { does: 'hava durumunu söyler', about: 'weather', run: () => `Örnek yanıt: ${A.city} yarın parçalı bulutlu, en çok 8 derece.` };
    if (/ekranim|ekranda/.test(q)) return { does: 'ekrana bakar', about: 'screen', run: () => 'Örnek yanıt: Ekranda bu tasarım örneği açık.' };
    return null;
  }
  function parse(text) {
    const routine = A.routines.find(([p]) => fold(p) === fold(text));
    const parts = (routine ? routine[1] : /^kubra\b/.test(fold(text)) ? text.replace(',', '') : text).split(/,(?=\s*\D)|\sve\s/).map(p => p.trim()).filter(p => p && !/^(hey )?nyx$/i.test(p)).map(parseOne);
    if (!parts.length || parts.some(p => !p)) return null;
    return parts.length === 1 && !routine ? parts[0] : { does: parts.map(p => p.does).join(', '), about: parts[0].about, run: () => { const said = parts.map(p => p.run()); return said.includes(DARK_LAMP) ? DARK_LAMP : `Tamam, ${parts.length} komutu yaptım.`; } };
  }

  /* Nyx: one state for whoever draws her. mood: idle, listening, thinking, speaking, happy, error */
  const nyx = { mood: 'idle', heard: '', said: '', about: '', since: 0, jump: -9 };
  const setNyx = change => { if (change.mood && change.mood !== nyx.mood) nyx.since = performance.now() / 1000; Object.assign(nyx, change); emit('nyx'); };
  let turn = 0;
  const pause = ms => new Promise(r => setTimeout(r, ms));
  // Runs steps; a newer sequence ends this one at its next step.
  async function sequence(fn) { const me = ++turn; const step = async ms => { await pause(ms); return me === turn; }; await fn(step); }
  const quiet = () => { turn++; setNyx({ mood: 'idle', heard: '', said: '', about: '' }); };
  const reading = text => 1500 + text.length * 34;
  // She says something of her own accord or as an answer.
  const reply = (said, heard = '', about = '', good = true) => sequence(async step => {
    if (approval) return;
    setNyx({ mood: good ? 'speaking' : 'error', heard, said, about });
    if (!await step(reading(said))) return; setNyx({ mood: 'idle', heard: '', said: '', about: '' });
  });
  // Carries out a sentence. Gives the diary entry, or null when it was not understood.
  function doIt(text) {
    const what = parse(text);
    if (!what) { const said = 'Anlamadım.'; reply(said, text, '', false); emit('lost'); return null; }
    const said = what.run(); if (what.about === 'ask') return note_(text, 'Onay istendi.', 'ask');
    const e = note_(text, said, what.about); e.word = what.word; e.key = what.key; reply(said, text, what.about, said !== DARK_LAMP); return e;
  }
  // Typed: a short thought, then the answer.
  const send = (text, then) => sequence(async step => { setNyx({ mood: 'thinking', heard: text, said: '', about: parse(text)?.about ?? '' }); if (!await step(calm() ? 80 : 520)) return; const e = doIt(text); then?.(e); });
  // Spoken: she listens while `text` arrives word by word, thinks, answers.
  const talk = (text, then) => sequence(async step => {
    if (approval) return;
    text ??= !lamp.linked ? 'ışığı bağla' : N_NEXT[talks++ % N_NEXT.length];
    nyx.jump = performance.now() / 1000; setNyx({ mood: 'listening', heard: '', said: '', about: '' });
    if (!await step(900)) return;
    const words = text.split(' ');
    for (let i = 1; i <= words.length; i++) { setNyx({ heard: words.slice(0, i).join(' ') }); if (!await step(260)) return; }
    if (!await step(480)) return; setNyx({ mood: 'thinking' });
    if (!await step(900)) return; const e = doIt(text); then?.(e);
  });
  let talks = 0; const N_NEXT = ['ışığı mavi yap', 'sesi kıs', 'Kutup ışığı animasyonunu başlat'];
  // The button by which one talks: starts, or stops what runs.
  const talkOrStop = () => { if (nyx.mood === 'idle' || nyx.mood === 'happy' || nyx.mood === 'error') talk(); else quiet(); };

  /* Kübra asks. İptal is the default; Onayla counts only while held for 1.2 s; 60 s without an answer is a no. */
  const KUBRA = { clean: 'Bir günden eski geçici dosyalar silinecek.', lock: 'Ekran kilitlenecek.', sleep: 'Bilgisayar uyku moduna geçecek.' };
  let approval = null;
  function ask(id = 'clean') {
    if (approval) return; turn++;
    setNyx({ mood: 'idle', heard: '', said: '' });
    approval = { id, text: KUBRA[id], left: 60, until: +now() + 60000 }; api.approval = approval;
    approval.timer = setInterval(() => { approval.left -= 1; if (approval.left <= 0) deny('Onay gelmedi; Kübra bir şey yapmadı.'); else emit('left'); }, 1000);
    emit('ask');
  }
  function endAsk() { clearInterval(approval.timer); approval = api.approval = null; emit('ask'); }
  function deny(said = 'Tamam, bir şey yapmadım.') { if (!approval) return; endAsk(); note_('Kübra onayı', said, 'ask'); reply(said, '', 'ask'); }
  function approve() {
    if (!approval) return; const text = approval.text; endAsk();
    sequence(async step => { setNyx({ mood: 'thinking', heard: 'Kübra çalışıyor…', said: '', about: 'ask' }); if (!await step(1400)) return; note_(text, 'Tamam.', 'ask'); setNyx({ mood: 'happy', heard: '', said: 'Tamam.' }); if (await step(1500)) quiet(); });
  }
  // Makes `button` one to hold. paint(0..1) draws how far it is; pointer, Space and Enter all hold.
  function holder(button, paint, done = approve, seconds = 1.2) {
    let held = 0, down = false;
    const pour = dt => {
      held = clamp(held + (down ? dt / seconds : -dt / 0.35), 0, 1); paint(held, down);
      if (held >= 1 && down) { down = false; held = 0; paint(0, false); done(); return false; }
      return down || held > 0;
    };
    const press = v => { if (!v && !down) return; down = v; run(pour); };
    button.addEventListener('pointerdown', e => { if (e.button === 0) { button.setPointerCapture?.(e.pointerId); press(true); } });
    for (const n of ['pointerup', 'pointercancel', 'lostpointercapture', 'blur']) button.addEventListener(n, () => press(false));
    button.addEventListener('contextmenu', e => e.preventDefault());
    button.addEventListener('keydown', e => { if (e.key === ' ' || e.key === 'Enter') { e.preventDefault(); if (!e.repeat) press(true); } });
    button.addEventListener('keyup', e => { if (e.key === ' ' || e.key === 'Enter') press(false); });
    on('ask', () => { if (!approval) { down = false; held = 0; paint(0, false); } });
    button.style.touchAction = 'none'; button.setAttribute('aria-label', 'Onayla, 1,2 saniye basılı tut');
    return button;
  }
  addEventListener('keydown', e => { if (e.key === 'Escape' && approval) { e.preventDefault(); e.stopImmediatePropagation(); deny(); } }, true);

  /* The island's state, for each sample to draw in its own way: ask, voice, hud, track, music, notch */
  const isle = { view: 'music', hud: null };
  let hudTimer = 0, trackTimer = 0, tracking = false;
  function lookIsle() {
    const view = approval ? 'ask' : nyx.mood !== 'idle' ? 'voice' : isle.hud ? 'hud' : tracking ? 'track' : media.playing ? 'music' : 'notch';
    const was = isle.view; isle.view = view; if (was !== view) emit('isle');
  }
  // Shows a level in the island for a moment: hud('volume'), hud('bright').
  function hud(kind) { isle.hud = kind; clearTimeout(hudTimer); hudTimer = setTimeout(() => { isle.hud = null; lookIsle(); }, 1500); lookIsle(); emit('hud'); }
  on('ask', lookIsle); on('nyx', lookIsle); on('media', lookIsle);
  on('track', () => { tracking = true; clearTimeout(trackTimer); trackTimer = setTimeout(() => { tracking = false; lookIsle(); }, 2600); lookIsle(); });
  lookIsle();

  /* Sample loads; a page cannot read the computer */
  const loads = { t: 0, cpu: 23, gpu: 41, ram: 62, disk: 71 };
  const LOADS = [['cpu', 'İşlemci', v => `%${v}`, '4,2 GHz'], ['gpu', 'Ekran kartı', v => `%${v}`, '54 °C'], ['ram', 'Bellek', v => `%${v}`, '19,8 GB'], ['disk', 'Disk', v => `%${v}`, '268 GB boş']];
  setInterval(() => { if (document.hidden) return; loads.t += 1; Object.assign(loads, { cpu: Math.round(16 + 22 * noise(loads.t * 0.6, 1)), gpu: Math.round(34 + 18 * noise(loads.t * 0.4, 2)), ram: Math.round(62 + 2 * noise(loads.t * 0.2, 3)) }); emit('loads'); }, 1000);


  /* Theme and the way back; both belong to the samples, not to Nyx */
  const systemDark = matchMedia('(prefers-color-scheme: dark)');
  const saved = () => { try { return localStorage.getItem('tema'); } catch { return null; } };
  function setTheme(name) { document.documentElement.dataset.theme = name; emit('theme'); }
  setTheme(saved() ?? (systemDark.matches ? 'dark' : 'light'));
  systemDark.addEventListener('change', () => { if (!saved()) setTheme(systemDark.matches ? 'dark' : 'light'); });
  function themeBtn() {
    const el = btn('', () => {
      const next = document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark';
      try { localStorage.setItem('tema', next); } catch { /* the choice then lasts for this page only */ }
      setTheme(next);
    }, 'plain');
    const sync = () => { el.textContent = el.ariaLabel = document.documentElement.dataset.theme === 'dark' ? 'Açık tema' : 'Koyu tema'; };
    on('theme', sync); sync();
    return el;
  }

  const api = { calm, clamp, mix, smooth, Spring, run, flip, h, on, emit, glyph, setGlyph, iconBtn, btn, draw, slider, toggle, mark, rove, choice, rgb, hex, css, dim, hsv, toHsv, kelvin, noise,
    EFFECTS, MOODS, music, lamp, setLamp, setLook, lampColor, styleOf, doing, moves, colorAt, Leds, fit, token, ledBar, SONGS, media, setMedia, skip, clock, seek, transport, cover, crescent,
    CHECKS, WORDS, troubles, verdict, act, SCENES, applyScene, themeBtn,
    now, hm, today, live, LAMP_NAME, link, unlink, COLORS, A, setA, VOICES, CLOUDS, MASCOTS, TOPICS, wrongLine, addLine, dropLine, REACTIONS, GAME, CLIPS, DAYS, PLANS, ACTS, planText, daysText, setPlan, addPlan, dropPlan,
    REMIND, EVENTS, TIMERS, addTimer, DIARY, note: note_, PLAYED, fold, parse, nyx, setNyx, quiet, reply, doIt, send, talk, talkOrStop, KUBRA, approval, ask, deny, approve, holder, isle, hud, loads, LOADS };
  return api;
})();
