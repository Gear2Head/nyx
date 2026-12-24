'use strict';
// What the three samples share: springs, the frame loop, controls, the lamp and its strip, Nyx, sample data.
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

  return { calm, clamp, mix, smooth, Spring, run, flip, h, on, emit, glyph, setGlyph, iconBtn, btn, draw, slider, toggle, mark, rove, choice, rgb, hex, css, dim, hsv, toHsv, kelvin, noise,
    EFFECTS, MOODS, music, lamp, setLamp, setLook, lampColor, styleOf, doing, moves, colorAt, Leds, fit, token, ledBar, SONGS, media, setMedia, skip, clock, seek, transport, cover, crescent,
    CHECKS, WORDS, troubles, verdict, act, SCENES, applyScene, themeBtn };
})();
