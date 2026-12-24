'use strict';
const { h, btn, iconBtn, glyph, setGlyph, on, live, lamp, setLamp, setLook, media, setMedia, calm, clamp, mix, smooth, Spring, run, A, setA } = N;
const $ = (s, el = document) => el.querySelector(s);
const stage = $('main'), front = $('#front .cam'), behind = $('#behind .cam'), things = $('#things'), names = $('#names'), leads = $('#leads');
const say = text => { $('#live').textContent = text; };
const narrow = matchMedia('(max-width: 720px)');

/* ------------------------------------------------------------------ the drawing, in units of about 2 mm */
const rnd = (() => { let s = 7; return () => (s = s * 16807 % 2147483647) / 2147483647; })();
const R = (x, y, w, hh, c = 'w', r = 0, more = '') => `<rect x="${x}" y="${y}" width="${w}" height="${hh}" rx="${r}" class="${c}" ${more}/>`;
const P = (d, c = 'l', more = '') => `<path d="${d}" class="${c}" ${more}/>`;
const C = (x, y, r, c = 'w', more = '') => `<circle cx="${x}" cy="${y}" r="${r}" class="${c}" ${more}/>`;
const lines = (n, f, c) => P(Array.from({ length: n }, (_, i) => f(i)).join(''), c);
const FLOOR = 820;

// Wall, window, radiator, curtain, floor: what the light falls on.
function drawWall() {
  let s = `<rect x="-3000" y="-3000" width="8000" height="${3000 + FLOOR}" fill="var(--wall)"/><rect x="-3000" y="${FLOOR}" width="8000" height="3000" fill="var(--floor)"/>`;
  // Floor boards, closer together towards the wall
  s += lines(7, i => `M-3000 ${FLOOR + 10 + i * i * 7 + i * 9}H5000`, 'l');
  s += lines(26, i => { const x = -1300 + i * 170; return `M${x} ${FLOOR + 1}L${800 + (x - 800) * 1.6} ${FLOOR + 320}`; }, 'l');
  s += P(`M-3000 ${FLOOR}H5000M-3000 ${FLOOR - 20}H5000M-3000 ${FLOOR - 16}H5000`, 't');
  // Window onto the street
  s += R(66, 140, 268, 366, 'w') + R(78, 152, 244, 342, 'g');
  s += `<g>${P('M78 494V392h26v-30h40v44h22v-70h44v96h18v-52h38v28h20v-60h36v146z', 'far', 'fill="var(--far)" stroke="var(--fine)"')}`;
  for (let i = 0; i < 34; i++) { const col = [84, 92, 112, 122, 132, 172, 182, 192, 236, 246, 254, 296, 306][Math.floor(rnd() * 13)], top = col < 100 ? 402 : col < 140 ? 372 : col < 200 ? 346 : col < 260 ? 390 : 358; const y = top + Math.floor(rnd() * 8) * 11; if (y < 482) s += `<rect x="${col}" y="${y}" width="4" height="6" fill="var(--lit)" opacity="${(0.35 + rnd() * 0.65).toFixed(2)}"/>`; }
  s += '</g>' + R(194, 152, 12, 342, 'w') + P('M200 152V494M78 262H194M206 262H322', 't') + R(78, 258, 116, 7, 'w') + R(206, 258, 116, 7, 'w');
  s += R(188, 330, 7, 22, 'm', 2) + P('M84 158V488M188 158V252M212 158V252M316 158V488', 'l') + R(54, 506, 292, 9, 'f', 1) + P('M62 515V521H338V515', 't');
  // Curtain, pulled to the side
  s += P('M22 112H356', 't') + C(20, 112, 4, 'm') + C(358, 112, 4, 'm');
  s += P('M34 116C30 300 24 560 18 778C34 784 48 776 62 782C76 788 88 778 98 782C92 560 96 300 100 116z', 'w');
  s += P('M44 117C42 330 36 560 32 780M56 117C56 330 52 560 50 778M68 117C70 330 68 560 66 782M79 117C82 330 80 560 80 783M90 117C92 330 88 560 90 780', 'l') + lines(7, i => `M${36 + i * 10.5} 112v6`, 't');
  // Radiator
  s += R(126, 614, 184, 150, 'w', 4) + lines(14, i => `M${139 + i * 13} 626V752`, 'l') + lines(13, i => `M${145.5 + i * 13} 622V756`, 't') + P('M140 764v36M296 764v36M126 742H112V800M310 636h12', 't') + R(318, 628, 14, 16, 'm', 3);
  return s;
}

const leaf = (x, y, a, l) => { const r = a * Math.PI / 180, ex = x + Math.cos(r) * l, ey = y + Math.sin(r) * l, nx = -Math.sin(r) * l * 0.2, ny = Math.cos(r) * l * 0.2, mx = (x + ex) / 2, my = (y + ey) / 2; return P(`M${x} ${y}Q${mx + nx} ${my + ny} ${ex} ${ey}Q${mx - nx} ${my - ny} ${x} ${y}`, 'b3') + P(`M${x} ${y}L${mix(x, ex, .85)} ${mix(y, ey, .85)}`, 't'); };
// A run of books standing on `floor`, from x to end; heights and spines differ, one leans.
function books(x, end, floor, tall, lean = -1) {
  let s = '', i = 0;
  while (true) {
    const w = Math.round(8 + rnd() * 12), hh = Math.round(tall * (0.7 + rnd() * 0.3)), k = Math.floor(rnd() * 5);
    if (x + w > end) break;
    const y = floor - hh; let b = R(x, y, w, hh, `b${k}`, 0.8);
    const kind = Math.floor(rnd() * 4), ink = k === 4 ? 'stroke="var(--wood)"' : '';
    if (kind === 0) b += P(`M${x} ${y + 8}h${w}M${x} ${y + 11}h${w}M${x} ${floor - 10}h${w}`, 't', ink);
    if (kind === 1) b += `<rect x="${x + 2.5}" y="${y + hh * .22}" width="${w - 5}" height="${hh * .3}" fill="none" class="t" ${ink}/>`;
    if (kind === 2) b += P(`M${x + w / 2} ${y + 10}v${hh * .45}`, 't', ink);
    if (kind === 3) b += P(`M${x} ${y + hh * .3}h${w}M${x} ${y + hh * .62}h${w}`, 't', ink);
    if (i === lean) { b = `<g transform="rotate(9 ${x} ${floor}) translate(1.5 -1.6)">${b}</g>`; x += hh * 0.17; }
    s += b; x += w + 0.6; i++;
  }
  return s;
}
const speaker = (x, y, w, hh, id) => {
  const cx = x + w / 2;
  return `<g data-go="ses">${R(x + 6, y + hh, 9, 4, 'b4')}${R(x + w - 15, y + hh, 9, 4, 'b4')}${R(x, y, w, hh, 'w o', 3)}${R(x + 3, y + 3, w - 6, hh - 6, 'l', 2)}
  ${C(cx, y + 17, 9, 'm')}${C(cx, y + 17, 5.5, 'd')}${C(cx, y + 17, 2, 'b4')}
  ${C(cx, y + 57, 25, 'm')}${[45, 135, 225, 315].map(a => C(cx + 22.6 * Math.cos(a * Math.PI / 180), y + 57 + 22.6 * Math.sin(a * Math.PI / 180), 1.1, 'd')).join('')}
  ${C(cx, y + 57, 20, 'b3')}<g class="cone" data-c="${cx} ${y + 57}">${C(cx, y + 57, 16.5, 'd')}${C(cx, y + 57, 12, 'l')}${C(cx, y + 57, 6.5, 'm')}${P(`M${cx - 4} ${y + 54.5}a5 5 0 0 1 4-2.5`, 't')}</g></g>`;
};

const SHELF = { x: 1100, y: 144, w: 232, floors: [290, 410, 540, 670] };
const APPS = media.apps.map((a, i) => ({ a, x: 1116 + i * 69, y: 316, w: 62, h: 94 }));
function drawFront() {
  let s = '<g id="leds"></g>';
  // Cable of the strip: the box, the wire and the plug are moved by drawPlug
  s += `<path id="feed" class="t" d="M1338 806C1346 806 1350 790 1356 776"/>${R(1348, 746, 20, 32, 'w', 3)}${P('M1353 752h10M1353 756h10', 'l')}`;
  s += `<g data-go="plug"><rect class="hit" x="1370" y="700" width="86" height="120"/>${R(1398, 712, 36, 36, 'f o', 4)}${C(1416, 730, 12, 'd')}${C(1411, 730, 1.8, 'b4')}${C(1421, 730, 1.8, 'b4')}<path id="wire" fill="none" stroke="var(--edge)" stroke-width="1.5"/><g id="plugtop">${R(-10, -8, 20, 16, 'm o', 4)}${P('M-10 -3h-3M-10 3h-3', 't')}<path id="prongs" class="t" stroke-width="2" d="M10 -4h6M10 4h6"/></g></g>`;

  // Bookcase
  const b = SHELF;
  s += R(b.x, b.y, b.w, FLOOR - b.y, 'w') + R(b.x + 8, b.y + 8, b.w - 16, 652, 'd') + P(`M${b.x + 8} ${b.y + 8}l4 5M${b.x + b.w - 8} ${b.y + 8}l-4 5`, 'l') + R(b.x - 3, b.y - 5, b.w + 6, 6, 'f', 1) + P(`M${b.x + 8} 804H${b.x + b.w - 8}M${b.x + 24} 804v16M${b.x + b.w - 24} 804v16`, 't');
  s += `<g data-go="calan"><rect class="hit" x="1108" y="152" width="216" height="138"/><g id="disc">${C(1178, 238, 50, 'b4', 'style="fill:var(--glass)"')}${[44, 38, 32, 26].map(r => C(1178, 238, r, 'l')).join('')}${C(1178, 238, 15, 'f')}<path d="M1178 226v5" class="t"/>${C(1178, 238, 1.6, 'b4')}</g><image id="sleeve" x="1116" y="188" width="101" height="101"/>${R(1116, 188, 101, 101, 'o', 0, 'fill="none" stroke="var(--trim)"')}</g>`;
  s += `<g data-go="uygulama"><rect class="hit" x="1108" y="296" width="216" height="114"/>${APPS.map(({ x, y, w, h: hh }, i) => `<g>${R(x, y, w, hh, 'w o', 3)}${C(x + w / 2, y + 27, 19, 'm')}<g class="cone" data-app="${i}" data-c="${x + w / 2} ${y + 27}">${C(x + w / 2, y + 27, 14.5, 'd')}${C(x + w / 2, y + 27, 9, 'l')}${C(x + w / 2, y + 27, 4.5, 'm')}</g></g>`).join('')}</g>`;
  s += books(1110, 1262, 540, 112, 9) + R(1270, 520, 46, 20, 'b1', 2) + R(1274, 508, 38, 12, 'b3', 1) + P('M1270 526h46M1274 513h38', 't') + P('M1284 508c0-10-4-14 0-24M1296 508c0-12 6-16 4-28', 't') + leaf(1284, 484, -120, 22) + leaf(1284, 488, -60, 18) + leaf(1300, 480, -100, 24) + leaf(1299, 488, -30, 20);
  s += R(1112, 604, 74, 66, 'f', 2) + R(1136, 624, 26, 9, 'd', 2) + P('M1112 616h74', 'l') + books(1196, 1320, 670, 106, 4);
  for (let i = 0; i < 6; i++) { const x = 1112 + i * 25; s += R(x, 692, 23, 112, ['b1', 'b0', 'b3', 'b1', 'b2', 'b0'][i], 1) + R(x + 5, 706, 13, 30, 'f', 1) + C(x + 11.5, 782, 4, 'd'); }
  s += R(1266, 776, 52, 28, 'b0', 1) + R(1270, 758, 46, 18, 'b3', 1) + R(1264, 744, 50, 14, 'b1', 1) + P('M1266 784h52M1270 763h46M1264 748h50', 't');
  s += `<path id="rim" d="M${b.x} 519V${b.y}M${b.x + b.w} ${b.y}V${FLOOR}M${b.x - 3} ${b.y - 5}h${b.w + 6}" fill="none" stroke-width="1.5"/>`;
  for (const y of b.floors) s += R(b.x + 8, y, b.w - 16, 6, 'f') + P(`M${b.x + 10} ${y + 10}h${b.w - 20}`, 'l');

  // Desk
  s += R(532, 534, 426, 104, 'd') + P('M532 628H958', 'l');
  // The computer under it, and a paper bin
  s += R(566, 612, 82, 196, 'w', 3) + lines(11, i => `M574 ${680 + i * 10}h66`, 'l') + R(574, 622, 66, 40, 'd', 2) + C(632, 670, 3, 'm') + P('M572 808h12v12h-12zM630 808h12v12h-12z', 'b3');
  s += P('M884 738h58l-6 82h-46z', 'w') + P('M881 736h64', 't') + lines(5, i => `M${893 + i * 10} 742L${896 + i * 8.6} 816`, 'l') + P('M892 736l8-14 12 6 9-9 14 17', 'b1');
  const legs = (x) => R(x + 6, 806, 14, 14, 'b3') + R(x + 100, 806, 14, 14, 'b3');
  const drawer = (x, y, hh) => R(x + 5, y, 110, hh, 'f', 1) + R(x + 42, y + 8, 36, 5, 'd', 2.5);
  s += legs(412) + R(412, 534, 120, 272, 'w') + drawer(412, 540, 82) + drawer(412, 627, 82) + drawer(412, 714, 86);
  s += legs(958) + R(958, 534, 120, 272, 'w') + drawer(958, 627, 82) + drawer(958, 714, 86);
  s += `<g data-go="kubra">${R(963, 540, 110, 82, 'f o', 1)}${C(1059, 554, 6.5, 'm')}${C(1059, 554, 4, 'd')}${P('M1059 551.5v5', 't', 'stroke-width="1.5"')}</g>`;
  s += R(398, 520, 694, 14, 'w', 1) + P('M398 530H1092', 'l') + '<path id="edge" d="M399 520H1091" fill="none" stroke-width="1.5"/>';
  // Wires down behind the desk
  // Microphone
  s += `<g data-go="mikrofon"><rect class="hit" x="406" y="392" width="68" height="128"/>${P('M441 452V514', 't', 'stroke-width="3"')}${R(420, 513, 42, 7, 'm o', 3)}${P('M422 420v18a19 19 0 0 0 38 0v-18', 't', 'stroke-width="2"')}${C(422, 419, 2.6, 'm')}${C(460, 419, 2.6, 'm')}${R(427, 394, 28, 56, 'w o', 14)}${P('M427 424h28M427 428h28', 't')}${lines(7, i => `M${429 + i * 4} ${i % 6 ? 399 : 405}V423`, 'l')}${lines(5, i => `M${i === 0 ? 431 : 428} ${402 + i * 4.6}h${i === 0 ? 20 : 26}`, 'l')}${C(441, 437, 2.2, 'b4')}${P('M441 457a3 3 0 1 0 .1 0', 't')}</g>`;
  s += speaker(494, 402, 66, 114) + speaker(882, 402, 66, 114);
  // Monitor
  s += `<g data-go="monitor">${R(710, 486, 20, 28, 'm')}${P('M714 486v28', 'l')}${R(676, 513, 88, 7, 'm o', 2)}${R(578, 318, 284, 168, 'w o', 5)}${R(583, 323, 274, 155, 'g', 1.5)}${P('M716 482h8', 't')}</g>`;
  // Laptop on its stand
  s += `<g data-go="bilgisayar">${P('M976 520L990 474h60l14 46M984 494h72', 't', 'stroke-width="2"')}${R(966, 388, 108, 76, 'w o', 4)}${R(970, 392, 100, 68, 'g', 1)}${P('M958 464h124l-4 7H962z', 'm o')}${P('M1008 464c1 3 23 3 24 0', 't')}</g>`;
  // Clock
  s += `<g data-go="saat">${C(470, 236, 39, 'w o')}${C(470, 236, 35, 'f')}${Array.from({ length: 60 }, (_, i) => { const a = i * 6 * Math.PI / 180, r = i % 5 ? 32 : 29; return `<path d="M${470 + r * Math.sin(a)} ${236 - r * Math.cos(a)}L${470 + 33.5 * Math.sin(a)} ${236 - 33.5 * Math.cos(a)}" stroke="var(--${i % 5 ? 'trim' : 'text'})"/>`; }).join('')}<path id="hourhand" d="M470 240V218" stroke="var(--text)" stroke-width="3"/><path id="minhand" d="M470 242V208" stroke="var(--text)" stroke-width="2"/><path id="sechand" d="M470 246V206" stroke="var(--edge)"/>${C(470, 236, 2, 'b4')}</g>`;
  s += '<g data-go="nyx" id="perch"><rect class="hit" x="792" y="278" width="48" height="42"/></g>';
  return s;
}
behind.innerHTML = drawWall(); front.innerHTML = drawFront();
live($('#sleeve'), el => el.setAttribute('href', media.song.art), 'media');
const cones = [...front.querySelectorAll('.cone')];
const perch = N.crescent(36), perchBox = $('#perch'); perch.setAttribute('x', 798); perch.setAttribute('y', 284); perch.style.setProperty('--back', 'var(--wall)'); perch.removeAttribute('role'); perchBox.append(perch);

/* ------------------------------------------------------------------ the strip: round the bookcase, then along the back of the desk; it starts at the plug */
const leds = new N.Leds(), PITCH = 11.5;
const way = [[1338, 806], [1338, 132], [1094, 132], [1094, 514], [404, 514]];
const spots = [];
{ let left = 0; for (let i = 0; i + 1 < way.length; i++) { const [ax, ay] = way[i], [bx, by] = way[i + 1], len = Math.hypot(bx - ax, by - ay); while (left < len) { const t = left / len; spots.push([mix(ax, bx, t), mix(ay, by, t), ax === bx]); left += PITCH; } left -= len; } }
const ledBox = $('#leds');
ledBox.innerHTML = '<path d="M1338 810V132H1094V514H400" fill="none" stroke="var(--trim)" stroke-width="1"/>' + spots.map(([x, y, up]) => `<rect x="${x - (up ? 1.7 : 3.6)}" y="${y - (up ? 3.6 : 1.7)}" width="${up ? 3.4 : 7.2}" height="${up ? 7.2 : 3.4}" rx="1"/>`).join('');
const ledEls = [...ledBox.querySelectorAll('rect')], ledWas = [];
const deskLine = $('#edge'), shelfLine = $('#rim');
// The wall is lit in a small picture that is drawn large, 10 units to a pixel. How much each part of
// the strip gives each pixel never changes, so it is worked out once.
const wash = $('#light'), WX = 100, WY = -170, WK = 10, WW = 155, WH = 118; wash.width = WW; wash.height = WH;
const paint2 = wash.getContext('2d'), sheet2 = paint2.createImageData(WW, WH), GROUP = 6, pools = [];
for (let i = 3; i < spots.length; i += GROUP) {
  const [x, y] = spots[Math.min(spots.length - 1, i + 3)], desk = y === 514 && x > 420 && x < 1070, w = new Float32Array(WW * WH);
  const pool = (px, py, reach, part) => { for (let r = 0, k = 0; r < WH; r++) for (let q = 0; q < WW; q++, k++) { const d = Math.hypot(WX + (q + 0.5) * WK - px, WY + (r + 0.5) * WK - py) / reach; if (d < 1) w[k] += part * (1 - d * d) ** 2 / (1 + 14 * d * d); } };
  pool(x, y, 300, 1);
  // The desk's strip also shines down behind it, onto the wall and the floor.
  if (desk) { pool(x, 665, 200, 0.7); pool(x, 850, 90, 0.35); }
  pools.push({ i, desk, w });
}
const sum = new Float32Array(WW * WH * 3);
let lampWait = 0;
function lampFrame(dt) {
  const plugged = plugAt.value > 0.93;
  leds.lit.to(lamp.linked && lamp.power && plugged ? 1 : 0);
  const more = leds.step(dt); lampWait -= dt;
  if (lampWait > 0 && more) return true;
  lampWait = 1 / 24;
  const n = spots.length, day = document.documentElement.dataset.theme === 'light', cols = spots.map((_, i) => leds.at(1 - i / n, i, i / n)), bright = leds.bright.value;
  cols.forEach(([c, l], i) => {
    const lit = clamp(l * 6, 0, 1); const now = lit < 0.02 ? 'var(--metal)' : N.css(c.map(v => mix(0.35, v, lit)), 1).replace('/ 1', `/ ${(0.5 + 0.5 * l * mix(0.4, 1, bright)).toFixed(2)}`);
    if (ledWas[i] !== now) { ledWas[i] = now; ledEls[i].style.fill = now; }
  });
  const power = mix(0.05, 1, bright) * (day ? 0.5 : 0.42); let deskMix = [0, 0, 0], deskN = 0; sum.fill(0);
  for (const { i, desk, w } of pools) {
    let r = 0, g = 0, b = 0; const e = Math.min(n, i + GROUP); for (let j = i; j < e; j++) { const [c, l] = cols[j]; r += c[0] * l; g += c[1] * l; b += c[2] * l; }
    const k = power / (e - i); r *= k; g *= k; b *= k; if (r + g + b < 0.003) continue;
    for (let p = 0, q = 0; p < w.length; p++, q += 3) { const v = w[p]; if (v) { sum[q] += r * v; sum[q + 1] += g * v; sum[q + 2] += b * v; } }
    if (desk) { deskMix = [deskMix[0] + r, deskMix[1] + g, deskMix[2] + b]; deskN++; }
  }
  // The edge of the bookcase that faces the strip catches it.
  const side = cols[Math.floor(n * 0.2)]; shelfLine.style.stroke = N.css(side[0], clamp(side[1] * power * 1.6, 0, 0.8));
  const cap = day ? 0.62 : 0.45, px = sheet2.data;
  for (let p = 0, q = 0; q < sum.length; p += 4, q += 3) { const m = Math.max(sum[q], sum[q + 1], sum[q + 2]); if (m < 0.002) { px[p + 3] = 0; continue; } const a = cap * (1 - Math.exp(-m / cap)); px[p] = sum[q] / m * 255; px[p + 1] = sum[q + 1] / m * 255; px[p + 2] = sum[q + 2] / m * 255; px[p + 3] = a * 255; }
  paint2.putImageData(sheet2, 0, 0);
  const top = Math.max(...deskMix, 0.001); deskLine.style.stroke = N.css(deskMix.map(v => v / top), clamp(top / Math.max(1, deskN) * 3, 0, 0.9));
  if (current === 'isik') paintHue();
  return more;
}
on('lamp', () => { leds.sync(); plugAt.to(lamp.linked ? 1 : lamp.linking ? 1 : 0); run(plugFrame); lampWait = 0; run(lampFrame); });
on('theme', () => { ledWas.length = 0; lampWait = 0; run(lampFrame); });
// The plug: from the floor into the socket. 0 lies there, 1 is in.
const plugAt = new Spring(lamp.linked ? 1 : 0, 70, 15, 0.002);
function plugFrame(dt) {
  const more = plugAt.step(dt), p = plugAt.value, a = clamp(p / 0.72, 0, 1.2), into = smooth(0.7, 1, p);
  const x = mix(1398, 1388, a) + into * 24, y = mix(808, 730, a) - Math.sin(clamp(a, 0, 1) * Math.PI) * 14, turn = mix(24, 0, a);
  $('#plugtop').setAttribute('transform', `translate(${x} ${y}) rotate(${turn})`); $('#prongs').style.opacity = 1 - into;
  const r = turn * Math.PI / 180, bx = x - 13 * Math.cos(r), by = y - 13 * Math.sin(r);
  $('#wire').setAttribute('d', `M1358 778C1358 ${mix(818, 826, p)} ${bx - 26} ${by + mix(6, 60, p)} ${bx} ${by}`);
  if (!more) { lampWait = 0; run(lampFrame); }
  return more;
}

/* ------------------------------------------------------------------ the camera: middle of the view and the logarithm of its scale */
let sized = false, vw = innerWidth, vh = innerHeight, u = 1, current = 'home', home = { x: 800, y: 440, s: 1 };
const cam = { x: new Spring(800, 120, 22, 0.05), y: new Spring(440, 120, 22, 0.05), z: new Spring(0, 120, 22, 0.0006) };
const at = () => ({ x: cam.x.value, y: cam.y.value, s: Math.exp(cam.z.value) });
const proj = (x, y, c = at()) => [(x - c.x) * c.s + vw / 2, (y - c.y) * c.s + vh / 2];

// Where the camera stands for each thing (r) and where its controls are drawn (box), both in the room.
// On a narrow window a thing too wide to fit is cut at the sides, or the controls take a sheet below it.
const WALLY = new Set(['isik', 'saat', 'mikrofon']);
const VIEWS = {
  isik: { r: [396, 100, 700, 438], box: [552, 100, 500, 178], small: { r: [560, 40, 330, 500], up: 278, high: 372 } },
  renk: { with: 'isik', box: [400, 498, 690, 36] },
  monitor: { r: [576, 316, 288, 172], box: [583, 323, 274, 155], small: { fill: true } },
  bilgisayar: { r: [964, 384, 112, 82], box: [970, 392, 100, 68], small: { fill: true } },
  ses: { r: [484, 396, 86, 124], box: [495, 486, 64, 29], small: { r: [488, 396, 78, 124] } },
  calan: { r: [1104, 148, 224, 146], box: [1235, 158, 84, 130], small: { r: [1108, 176, 122, 116], sheet: 218 } },
  uygulama: { r: [1104, 300, 224, 114], small: { r: [1104, 300, 224, 114], sheet: 240 } },
  saat: { r: [424, 160, 300, 152], box: [526, 164, 194, 146], small: { r: [420, 186, 100, 100], sheet: 372 } },
  mikrofon: { r: [346, 262, 232, 262], box: [350, 268, 224, 116], small: { r: [346, 200, 190, 320], up: 382, high: 290 } },
  kubra: { r: [950, 500, 136, 160], box: [964, 556, 108, 64], small: { r: [962, 536, 112, 90], fillBox: true } },
};
const panels = {}; // name → { el, box, s }
function frameOf(name) {
  const v = VIEWS[name], top = narrow.matches ? 64 : 62 * u, foot = 44, side = narrow.matches ? 12 : 40 * u;
  const sm = narrow.matches ? v.small : null, r = sm?.r ?? v.r;
  let s = Math.min((vw - side * 2) / r[2], (vh - top - foot) / r[3]), cx = r[0] + r[2] / 2, cy = r[1] + r[3] / 2, box = v.box?.slice();
  if (sm?.fill) { s = (vh - top - foot - 8) / v.box[3]; box = [cx - (vw - 24) / 2 / s, v.box[1], (vw - 24) / s, v.box[3]]; cy = v.box[1] + v.box[3] / 2; }
  if (sm?.fillBox) { s = Math.min(4.6, (vw - 16) / 122); cy = 590; box = [964, 552, 108, 66]; }
  let mid = top + (vh - top - foot) / 2;
  if (sm?.sheet) { const room = vh - top - foot - sm.sheet - 16; s = Math.min((vw - side * 2) / r[2], room / r[3]); mid = top + room / 2; }
  const c = { x: cx, y: cy - (mid - vh / 2) / s, s };
  if (sm?.sheet) { const [x, y] = [c.x - (vw / 2 - 12) / s, c.y + (vh / 2 - foot - sm.sheet) / s]; box = [x, y, (vw - 24) / s, sm.sheet / s]; }
  if (sm?.up) box = [c.x - (vw / 2 - 16) / s, sm.up - sm.high / s, (vw - 32) / s, sm.high / s];
  return { cam: c, box, sheet: !!sm?.sheet };
}
function layout() {
  vw = innerWidth; vh = innerHeight; u = narrow.matches ? 1 : clamp(Math.min(vw / 1240, vh / 720), 0.86, 1.9);
  if (narrow.matches) { const s = vw / 966; home = { x: 870, y: 0, s }; home.y = FLOOR - (vh * 0.87 - vh / 2) / s; }
  else { const s = Math.max(vw / 1780, Math.min(vw / 1580, vh / 900)); home = { x: 806, s }; home.y = FLOOR - (vh * 0.915 - vh / 2) / s; }
  for (const [name, p] of Object.entries(panels)) {
    const v = VIEWS[name], main_ = v.with ?? name, f = frameOf(main_); let box = f.box;
    if (name === 'renk') { box = v.box.slice(); if (narrow.matches) { const half = (vw / 2 - 16) / f.cam.s; box[0] = f.cam.x - half; box[2] = half * 2; } }
    if (name === 'uygulama') { p.el.classList.toggle('three', !f.sheet); if (!f.sheet) box = [APPS[0].x, APPS[0].y, APPS[2].x + APPS[2].w - APPS[0].x, APPS[0].h]; }
    p.box = box; p.s = f.cam.s; p.fades = f.sheet || WALLY.has(main_) || (narrow.matches && !!v.small?.fill); p.el.classList.toggle('sheet', f.sheet);
    p.el.style.width = `${box[2] * p.s / u}px`; p.el.style.height = `${box[3] * p.s / u}px`;
  }
  const t = current === 'home' ? home : frameOf(current).cam; cam.x.jump(t.x); cam.y.jump(t.y); cam.z.jump(Math.log(t.s)); run(move); leadIn();
}
let near = 0, flying = false;
function move(dt) {
  const more = [cam.x.step(dt), cam.y.step(dt), cam.z.step(dt)].some(Boolean), c = at();
  if (more !== flying) { flying = more; things.classList.toggle('fly', more); }
  const t = `translate(${(vw / 2 - c.x * c.s).toFixed(2)} ${(vh / 2 - c.y * c.s).toFixed(2)}) scale(${c.s.toFixed(4)})`;
  front.setAttribute('transform', t); behind.setAttribute('transform', t);
  const [lx, ly] = proj(WX, WY, c); wash.style.transform = `translate(${lx}px, ${ly}px) scale(${c.s * WK})`;
  const zl = Math.log(home.s); near = current === 'home' ? 1 - clamp((cam.z.value - zl) / 0.5, 0, 1) : 0;
  const away = clamp((cam.z.value - zl) / 0.35, 0, 1), dim = 1 - away;
  names.style.opacity = leads.style.opacity = dim; names.style.visibility = leads.style.visibility = dim > 0.01 || current === 'home' ? 'visible' : 'hidden'; // at once on the way home, so the keyboard can return
  if (dim > 0.01) placeNames(c);
  for (const [name, p] of Object.entries(panels)) {
    const mine = current !== 'home' && (VIEWS[name].with ?? name) === current, [x, y] = proj(p.box[0], p.box[1], c), k = c.s / p.s;
    const seen = p.fades || name === 'renk' ? mine ? smooth(0.55, 0.92, k) * (1 - smooth(1.15, 1.8, k)) : 0 : 1;
    const inView = x < vw && y < vh && x + p.box[2] * c.s > 0 && y + p.box[3] * c.s > 0 && seen > 0.01;
    p.el.style.visibility = inView || mine ? 'visible' : 'hidden'; if (!inView && !mine) continue; // what is used keeps the keyboard on the way
    p.el.style.opacity = seen; p.el.style.transform = `translate(${x.toFixed(2)}px, ${y.toFixed(2)}px) scale(${(k * u).toFixed(4)})`;
  }
  return more;
}
let cameFrom = null;
function go(name, focus = true) {
  if (name === 'nyx') return N.talkOrStop();
  if (name === 'plug') return lamp.linked ? N.unlink() : N.link();
  if (name === current) return;
  if (current === 'home' && name !== 'home') cameFrom = document.activeElement?.closest?.('#names button') ?? cameFrom;
  const t = name === 'home' ? home : frameOf(name).cam, closer = Math.log(t.s) > cam.z.value;
  current = name;
  // Closing in, the thing comes to the middle first; leaving, the room opens first.
  cam.x.to(t.x, closer ? 150 : 95, closer ? 24.5 : 19.5); cam.y.to(t.y, closer ? 150 : 95, closer ? 24.5 : 19.5); cam.z.to(Math.log(t.s), closer ? 92 : 120, closer ? 19 : 22);
  for (const [n, p] of Object.entries(panels)) { const mine = (VIEWS[n].with ?? n) === name; p.el.inert = !mine; p.el.classList.toggle('away', !mine); }
  names.inert = name !== 'home'; $('#back').classList.toggle('here', name !== 'home');
  front.querySelectorAll('[data-go]').forEach(g => g.classList.toggle('on', false));
  run(move); if (name === 'isik') { lampWait = 0; run(lampFrame); }
  if (!focus) return;
  if (name === 'home') { names.style.visibility = 'visible'; if (cameFrom && !N.approval) cameFrom.focus({ preventScroll: true }); cameFrom = null; }
  else { say(THINGS.find(x => x.go === name)?.name ?? ''); panels[name].el.style.visibility = 'visible'; (panels[name].first?.() ?? panels[name].el.querySelector('button, input'))?.focus({ preventScroll: true }); }
}
$('#back').addEventListener('click', () => go('home'));
addEventListener('keydown', e => { if (e.key === 'Escape' && !N.approval) { if (N.nyx.mood === 'listening') N.quiet(); else go('home'); } });
stage.addEventListener('scroll', () => { stage.scrollTop = stage.scrollLeft = 0; });
// Letting go of Onayla over the drawing is not a click on the drawing.
let askedAt = -1e9; on('ask', () => { askedAt = performance.now(); });
$('#front').addEventListener('click', e => { if (performance.now() - askedAt < 500) return; const g = e.target.closest('[data-go]'); go(g ? g.dataset.go : 'home'); });
$('#front').addEventListener('pointerover', e => { const g = e.target.closest?.('[data-go]')?.dataset.go; markLead(g === 'nyx' ? 'mikrofon' : g); });
addEventListener('resize', layout);

/* ------------------------------------------------------------------ names: where the text stands, and the point its line ends at */
const lampSays = () => { const d = N.doing(); return d[0].toLocaleUpperCase('tr') + d.slice(1); };
const THINGS = [
  { go: 'isik', name: 'Işık', value: lampSays, ev: ['lamp'], text: [1120, 58], to: [1176, 130], bend: 1 },
  { go: 'saat', name: 'Zamanlama', value: () => { const p = nextPlan(); return p ? `${p.time} ${N.planText(p)}` : 'Kayıtlı zaman yok'; }, ev: ['plan', 'minute'], text: [530, 176], to: [506, 214] },
  { go: 'mikrofon', name: 'Nyx', value: () => A.voice ? 'Win+Alt+N' : 'Sesli komut kapalı', ev: ['assistant'], text: [364, 322], to: [434, 396] },
  { go: 'ses', name: 'Ses', value: () => media.muted ? 'Sessiz' : `%${media.volume}`, ev: ['media'], text: [500, 330], to: [527, 400] },
  { go: 'monitor', name: 'Kendini kontrol', value: () => N.troubles().length ? N.troubles().map(c => c.name).join(', ') : 'Her şey çalışıyor', ev: ['check'], text: [690, 250], to: [732, 316] },
  { go: 'bilgisayar', name: 'Asistan', value: () => A.voice ? 'Sesli komut açık' : 'Sesli komut kapalı', ev: ['assistant'], text: [908, 290], to: [1000, 386] },
  { go: 'calan', name: 'Şimdi çalıyor', value: () => media.song.title, ev: ['media'], text: [1372, 186], to: [1326, 222] },
  { go: 'uygulama', name: 'Uygulama sesleri', value: () => media.apps.map(a => a.muted ? `${a.name} sessiz` : '').filter(Boolean).join(', ') || 'Hepsi açık', ev: ['media'], text: [1372, 322], to: [1326, 358] },
  { go: 'kubra', name: 'Kübra', value: () => 'Bilgisayar yönetimi', ev: [], text: [726, 706], to: [962, 600], flip: true },
  { go: 'plug', name: '', ev: ['lamp'], text: [1462, 700], to: [1436, 730] },
];
const nextPlan = () => { const now = N.hm(), l = N.PLANS.filter(p => p.on); return l.find(p => p.time > now) ?? l[0]; };
for (const t of THINGS) {
  t.b = h('b'); t.v = h('span', { class: 'elide' });
  t.el = h('button', { type: 'button', onclick: () => go(t.go), onfocus: () => markLead(t.go), onblur: () => markLead(), onpointerenter: () => markLead(t.go), onpointerleave: () => markLead() }, t.b, t.v);
  t.line = document.createElementNS('http://www.w3.org/2000/svg', 'path'); leads.append(t.line); names.append(t.el);
  live(t.el, () => {
    t.b.textContent = t.go === 'plug' ? lamp.linked ? 'Bağlantıyı kes' : lamp.linking ? 'Bağlanıyor…' : 'Işığı bağla' : t.name;
    const v = t.go === 'plug' ? N.LAMP_NAME : t.value(); if (t.v.textContent !== v) { t.v.textContent = t.v.title = v; leadIn(); }
  }, ...t.ev);
}
function markLead(name) { for (const t of THINGS) { const on_ = t.go === name; t.line.classList.toggle('on', on_); front.querySelector(`[data-go="${t.go}"]`)?.classList.toggle('on', on_); } }
function leadIn() { sized = false; run(move); }
function placeNames(c) {
  if (narrow.matches) return;
  if (!sized) { for (const t of THINGS) { t.w = t.el.offsetWidth; t.tall = t.el.offsetHeight; } sized = true; }
  for (const t of THINGS) {
    const [x, y] = proj(...t.text, c), [px, py] = proj(...t.to, c), left = Math.min(x, vw - t.w - 12);
    t.el.style.transform = `translate(${left.toFixed(1)}px, ${(y - t.tall / 2).toFixed(1)}px)`;
    // Under the words, then to the thing; or straight from the side they face.
    const b = y + t.tall / 2 + 3, side = px < left ? left - 6 : px > left + t.w ? left + t.w + 6 : 0;
    t.line.setAttribute('d', side && Math.abs(py - y) < t.tall * 1.1 ? `M${side} ${y}L${px} ${py}` : side && t.flip ? `M${side} ${y}H${side + 18}L${px} ${py}` : `M${left} ${b}H${clamp(px, left + 12, left + t.w)}L${px} ${py}`);
  }
}

/* ------------------------------------------------------------------ controls that stand on the things */
const panel = (name, el, first) => { el.classList.add('on-thing', 'away'); el.inert = true; things.append(el); panels[name] = { el, first }; return el; };
const field = (label, props = {}) => h('input', { class: 'field', type: 'text', 'aria-label': label, autocomplete: 'off', spellcheck: false, ...props });

/* Lamp, on the wall: how high the light stands is how bright it is */
{
  const mark = h('u'), up = h('div', { class: 'up', role: 'slider', tabindex: 0, 'aria-label': 'Parlaklık', 'aria-orientation': 'vertical', 'aria-valuemin': 1, 'aria-valuemax': 100 }, h('i'), mark);
  const set = v => lamp.linked && setLamp({ bright: clamp(Math.round(v), 1, 100) });
  const point = e => { const r = up.getBoundingClientRect(); set((1 - (e.clientY - r.top) / r.height) * 100); };
  up.addEventListener('pointerdown', e => { up.setPointerCapture(e.pointerId); point(e); }); up.addEventListener('pointermove', e => { if (up.hasPointerCapture(e.pointerId)) point(e); });
  up.addEventListener('keydown', e => { const d = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1, PageUp: 10, PageDown: -10 }[e.key]; if (d) { e.preventDefault(); set(lamp.bright + d); } if (e.key === 'Home') set(1); if (e.key === 'End') set(100); });
  const power = N.toggle({ text: 'Işık', change: v => setLamp({ power: v }) }), join = btn('Işığı bağla', N.link, 'primary'), said = h('p', { class: 'grow elide', role: 'status', style: 'font-weight:600' });
  const effects = N.EFFECTS.slice(0, 12).map(([n]) => h('button', { type: 'button', role: 'radio' }, n)), group = h('div', { class: 'effects', role: 'radiogroup', 'aria-label': 'Animasyonlar' }, effects);
  N.rove(effects, i => setLook({ style: i }), Math.max(0, lamp.look.style));
  const scenes = h('div', { class: 'scenes', role: 'group', 'aria-label': 'Sahneler' }, h('b', {}, 'Sahneler'), N.SCENES.map(s => h('button', { type: 'button', onclick: () => N.applyScene(s) }, s.name)));
  const el = panel('isik', h('section', { id: 'lamp', 'aria-label': 'Işık' }, up, h('div', { class: 'row head' }, said, join, power), group, scenes), () => lamp.linked ? up : join);
  live(el, () => {
    said.textContent = lampSays(); join.hidden = lamp.linked; join.textContent = lamp.linking ? 'Bağlanıyor…' : 'Işığı bağla'; power.hidden = !lamp.linked; power.set(lamp.power);
    // The figure stays inside the scale at the bottom.
    up.setAttribute('aria-valuenow', lamp.bright); up.setAttribute('aria-disabled', !lamp.linked); mark.textContent = `%${lamp.bright}`; mark.style.transform = `translateY(${-(lamp.bright - 1) / 99 * Math.max(0, up.offsetHeight - 20)}px)`;
    effects.forEach((b, i) => { b.disabled = !lamp.linked; b.setAttribute('aria-checked', String(lamp.linked && i === lamp.look.style)); b.tabIndex = i === Math.max(0, lamp.look.style) ? 0 : -1; }); scenes.querySelectorAll('button').forEach(b => { b.disabled = !lamp.linked; });
  }, 'lamp');
  new ResizeObserver(() => N.emit('lamp')).observe(up);
  let had = lamp.linked; on('lamp', () => { if (lamp.linked && !had && current === 'isik') up.focus({ preventScroll: true }); had = lamp.linked; if (!lamp.linked) return; });
}
const hue = h('input', { type: 'range', min: 0, max: 359, value: 20, 'aria-label': 'Renk', oninput: () => setLook({ style: -1, color: N.hsv(hue.value / 360, 1, 1) }) });
panel('renk', h('div', { id: 'hue' }, h('div', { class: 'ramp' }), hue));
function paintHue() { const solid = lamp.look.style < 0; hue.disabled = !lamp.linked; if (solid && document.activeElement !== hue) { const c = N.toHsv(lamp.look.color); hue.value = Math.round(c[0] * 360); } hue.setAttribute('aria-valuetext', solid ? N.hex(lamp.look.color) : N.doing()); }
on('lamp', paintHue);

/* Monitor: the self-check */
{
  const line = h('p', { class: 'big grow', role: 'status' }), bad = h('ul', { class: 'bad-ones' }), rest = h('ul', { class: 'rest', 'aria-label': 'Kontrol sonuçları' });
  let busy = false;
  const sign = (c, fresh) => { const g = h('span', { class: 'sign', 'data-s': c.state }, glyph(c.state)); if (fresh) N.draw(g); return g; };
  const again = btn('Yeniden bak', async () => {
    if (busy) return; busy = true; again.textContent = 'Bakılıyor…'; line.textContent = 'Bakılıyor…'; bad.replaceChildren();
    rest.replaceChildren(); for (const c of N.CHECKS) { await new Promise(r => setTimeout(r, calm() ? 0 : 130)); rest.append(h('li', {}, sign(c, true), h('b', {}, c.name), h('span', { class: 'elide quiet', title: c.line }, c.line))); }
    busy = false; again.textContent = 'Yeniden bak'; paint();
  });
  const solve = c => { if (c.id === 'folders') { openTopic('folders'); go('bilgisayar', false); lapFocus(); } else N.act(c.id); };
  let before = new Map();
  const paint = () => {
    if (busy) return; const t = N.troubles(), held = bad.contains(document.activeElement); line.textContent = N.verdict();
    bad.replaceChildren(...t.map(c => { const b = btn(c.action, () => solve(c), 'primary', `${c.name}: ${c.action}`); b.disabled = !!c.busy; return h('li', {}, sign(c), h('b', {}, c.name), h('p', {}, c.line), b); }));
    rest.replaceChildren(...N.CHECKS.filter(c => !t.includes(c)).map(c => h('li', {}, sign(c, before.has(c.id) && before.get(c.id) !== c.state), h('b', {}, c.name), h('span', { class: 'elide quiet', title: c.line }, c.line))));
    before = new Map(N.CHECKS.map(c => [c.id, c.state])); if (held) (bad.querySelector('.btn:not(:disabled)') ?? again).focus({ preventScroll: true });
  };
  on('check', paint); panel('monitor', h('section', { id: 'screen', 'aria-label': 'Kendini kontrol' }, h('div', { class: 'row' }, line, again), bad, rest), () => bad.querySelector('.btn:not(:disabled)') ?? again); paint();
}

const lapFocus = () => { panels.bilgisayar.el.style.visibility = 'visible'; $('#lap .detail input')?.focus({ preventScroll: true }); };

/* Laptop: Asistan */
let openTopic;
{
  const index = h('div', { class: 'index', role: 'group', 'aria-label': 'Asistan ayarları' }), detail = h('div', { class: 'detail' }), lap = h('section', { id: 'lap', 'aria-label': 'Asistan' }, index, detail);
  const rows = N.TOPICS.map(t => h('button', { type: 'button', class: 'elide', onclick: () => { openTopic(t.id); if (narrow.matches) $('.back', detail).focus({ preventScroll: true }); } }, t.name)); index.append(...rows);
  index.addEventListener('keydown', e => { const i = rows.indexOf(document.activeElement), d = { ArrowDown: 1, ArrowUp: -1 }[e.key]; if (d && i >= 0) { e.preventDefault(); rows[(i + d + rows.length) % rows.length].focus(); } });
  const lister = t => {
    const list = h('ul', { class: 'wide' }), wrong = h('p', { class: 'note', role: 'status' }), inputs = t.labels.map((l, i) => field(l, { placeholder: t.places[i], class: `field ${t.id === 'folders' ? 'mono' : ''}`, style: `flex:${i ? 2 : 1};min-width:110px` }));
    const paint = () => list.replaceChildren(...(A[t.list].length ? A[t.list].map(r => { const [a, b] = [].concat(r); return h('li', { class: 'row' }, h('span', { class: t.id === 'folders' ? 'mono grow elide' : 'elide', style: b ? 'width:38%' : '' }, a), b && h('span', { class: 'quiet grow elide', title: b }, b), btn('Kaldır', () => { N.dropLine(t.list, r); paint(); inputs[0].focus({ preventScroll: true }); }, 'plain', `${a}, kaldır`)); }) : [h('li', { class: 'note' }, t.empty)]));
    const add = () => { const bad = N.addLine(t.list, inputs.map(i => i.value.trim())); wrong.textContent = bad; if (!bad) { inputs.forEach(i => { i.value = ''; }); paint(); } inputs[0].focus({ preventScroll: true }); };
    inputs.forEach(i => i.addEventListener('keydown', e => { if (e.key === 'Enter') add(); })); paint();
    return [list, h('div', { class: 'row wide', style: 'flex-wrap:wrap' }, inputs, btn('Ekle', add)), wrong];
  };
  let at_ = '';
  openTopic = id => {
    const t = N.TOPICS.find(x => x.id === id); at_ = id; lap.classList.add('deep'); rows.forEach((b, i) => { if (N.TOPICS[i] === t) b.setAttribute('aria-current', 'true'); else b.removeAttribute('aria-current'); });
    const kids = [btn('Bütün ayarlar', () => { lap.classList.remove('deep'); rows[N.TOPICS.indexOf(t)].focus({ preventScroll: true }); }, 'plain back'), h('h2', { class: 'big' }, t.name)];
    if (t.flag) { const g = N.toggle({ text: t.name, value: A[t.flag], change: v => setA({ [t.flag]: v }) }); g.dataset.flag = t.flag; kids.push(g); }
    if (t.pick) kids.push(N.choice({ label: t.name, options: t.options, index: A[t.pick], change: i => setA({ [t.pick]: i }) }));
    if (t.text) kids.push(h('label', { class: 'row wide' }, t.label, field(t.name, { class: `field grow ${t.mono ? 'mono' : ''}`, value: A[t.text], placeholder: t.place, onchange: e => setA({ [t.text]: e.target.value.trim() }) })));
    if (t.accounts) for (const [k, n] of [['agy', 'agy'], ['claude', 'Claude']]) { const b = btn('', () => setA({ [k]: !A[k] })), s = h('span', { class: 'quiet' }), sync = () => { b.textContent = A[k] ? 'Çıkış yap' : 'Giriş yap'; b.ariaLabel = `${n}: ${b.textContent}`; s.textContent = A[k] ? 'Giriş yapıldı' : 'Giriş yapılmadı'; }; sync(); b.addEventListener('click', sync); kids.push(h('div', { class: 'row wide' }, h('b', { style: 'width:72px;font-weight:600' }, n), h('span', { class: 'grow' }, s), b)); }
    kids.push(h('p', { class: 'note' }, t.note)); if (t.list) kids.push(...lister(t));
    if (id === 'speak') kids.push(N.choice({ label: 'Ses', options: N.VOICES, index: A.voiceName, change: i => setA({ voiceName: i }) }), N.slider({ label: 'Hız', value: A.rate, min: 70, max: 150, step: 5, prefix: '%', change: v => setA({ rate: v }) }), N.slider({ label: 'Ton', value: A.pitch, min: 80, max: 125, step: 5, prefix: '%', change: v => setA({ pitch: v }) }));
    detail.replaceChildren(...kids); detail.scrollTop = 0;
  };
  on('assistant', () => detail.querySelectorAll('[data-flag]').forEach(g => g.set(A[g.dataset.flag])));
  openTopic('voice'); lap.classList.remove('deep');
  panel('bilgisayar', lap, () => narrow.matches ? rows.find(r => r.hasAttribute('aria-current')) : rows.find(r => r.hasAttribute('aria-current')));
}

/* Speaker: the volume, on its own front */
{
  const mute = iconBtn('speaker', 'Sesi kapat', () => setMedia({ muted: !media.muted })), out = h('span', { class: 'mono' }), s = N.slider({ label: 'Ses düzeyi', value: media.volume, bare: true, shown: v => `Yüzde ${v}`, change: v => { setMedia({ volume: v, muted: false }); } });
  live(panel('ses', h('section', { id: 'vol', 'aria-label': 'Ses' }, h('div', { class: 'row' }, h('b', { style: 'font-weight:600' }, 'Ses düzeyi'), h('span', { class: 'row' }, out, mute)), s), () => s.input), () => { s.set(media.volume); out.textContent = media.muted ? 'Sessiz' : `%${media.volume}`; setGlyph(mute, media.muted ? 'muted' : 'speaker'); mute.ariaLabel = mute.title = media.muted ? 'Sesi aç' : 'Sesi kapat'; }, 'media');
}
/* Three small speakers: one per program */
{
  const el = h('section', { id: 'apps3', 'aria-label': 'Uygulama sesleri' });
  const parts = media.apps.map(a => {
    const mute = iconBtn('speaker', '', () => { a.muted = !a.muted; N.emit('media'); }), out = h('span', { class: 'mono' }), s = N.slider({ label: `${a.name} ses düzeyi`, value: a.percent, bare: true, shown: v => `Yüzde ${v}`, change: v => { Object.assign(a, { percent: v, muted: false }); N.emit('media'); } });
    return live(h('div', { class: 'app' }, h('div', { class: 'row' }, h('b', { class: 'elide' }, a.name), out), h('div', { class: 'row' }, mute, h('div', { class: 'grow' }, s))), () => { s.set(a.percent); s.style.opacity = a.muted ? 0.5 : 1; out.textContent = a.muted ? 'Sessiz' : `%${a.percent}`; setGlyph(mute, a.muted ? 'muted' : 'speaker'); mute.ariaLabel = mute.title = `${a.name} ${a.muted ? 'sesini aç' : 'sesini kapat'}`; }, 'media');
  });
  el.append(...parts); panel('uygulama', el, () => $('input', el));
  document.head.append(h('style', {}, `#apps3.three { grid-template-columns: repeat(3, ${62 / 200 * 100}%); column-gap: ${7 / 200 * 100}%; }`));
}
/* Sleeve: what plays */
panel('calan', h('section', { id: 'song', 'aria-label': 'Şimdi çalıyor' }, live(h('h2', { class: 'big' }), el => { el.textContent = el.title = media.song.title; }, 'media'), live(h('p'), el => { el.textContent = media.song.artist; }, 'media'), N.transport(), N.seek()), () => $('#song .transport button:nth-child(2)'));

/* Clock: Zamanlama, reminders, timers */
{
  const list = h('ul'), more = h('ul'), time = field('Saat, örneğin 22:30', { value: '22:30', maxlength: 5, inputmode: 'numeric', class: 'field mono', style: 'width:68px' }); let act = 1;
  const what = N.choice({ label: 'Yapılacak', options: ['Işığı aç', 'Işığı kapat'], index: 1, change: i => { act = i; } }), add = btn('Zaman ekle', () => { if (/^([01]?\d|2[0-3])[:.][0-5]\d$/.test(time.value.trim())) N.addPlan({ time: time.value.trim().replace('.', ':').padStart(5, '0'), act }); else { time.select(); say('Saati 22:30 gibi yaz.'); } });
  const sync = () => list.replaceChildren(...N.PLANS.slice(0, 5).map(p => h('li', {}, h('span', { class: `at ${p.on ? '' : 'off'}` }, p.time), h('span', { class: 'elide' }, N.planText(p), h('span', { class: 'quiet' }, `, ${p.act === 2 ? N.daysText(p.days).toLocaleLowerCase('tr') : N.daysText(p.days).toLocaleLowerCase('tr')}`)), btn('Sil', () => { N.dropPlan(p); add.focus({ preventScroll: true }); }, 'plain', `${p.time} kaydını sil`), N.toggle({ label: `${p.time} ${N.planText(p)}`, value: p.on, change: v => { p.on = v; N.emit('plan'); } }))));
  const rest = () => more.replaceChildren(...[...N.TIMERS.map(t => [t.at, t.does]), ...N.REMIND.map(r => [r.at, `Hatırlatma: ${r.text}`])].sort((a, b) => a[0] - b[0]).filter(r => r[0] < N.today(24)).slice(0, 2).map(([at__, text]) => h('li', {}, h('span', { class: 'at' }, N.hm(at__)), h('span', { class: 'elide' }, text))));
  // A row keeps the keyboard while its own switch is used.
  on('plan', () => { const i = [...list.querySelectorAll('.toggle')].indexOf(document.activeElement); sync(); if (i >= 0) list.querySelectorAll('.toggle')[i]?.focus({ preventScroll: true }); }); on('timer', rest); sync(); rest();
  panel('saat', h('section', { id: 'plan', 'aria-label': 'Zamanlama' }, list, more, h('div', { class: 'row add' }, time, what, add)), () => $('.toggle', list));
  const hands = () => { const d = N.now(), m = d.getMinutes() + d.getSeconds() / 60; $('#hourhand').setAttribute('transform', `rotate(${(d.getHours() % 12 + m / 60) * 30} 470 236)`); $('#minhand').setAttribute('transform', `rotate(${m * 6} 470 236)`); $('#sechand').setAttribute('transform', `rotate(${d.getSeconds() * 6} 470 236)`); };
  hands(); setInterval(hands, 1000);
}
/* Microphone: talk, or write */
{
  const said = h('p', { class: 'said', role: 'status' }), heard = h('p', { class: 'heard elide' }), listen = btn('Dinle', N.talkOrStop, 'primary', 'Nyx, dinle'), write = field("Nyx'e yaz", { placeholder: 'Ne yapayım?', maxlength: 300 });
  const sendIt = text => { if (text.trim()) { N.send(text.trim()); write.value = ''; } }; write.addEventListener('keydown', e => { if (e.key === 'Enter') sendIt(write.value); });
  const tries = h('div', { class: 'tries', role: 'group', 'aria-label': 'Örnek komutlar' }, ['Işığı mavi yap', '10 saniye sonra sesi kıs', 'Bugün ne var?'].map(t => h('button', { type: 'button', onclick: () => sendIt(t) }, t)));
  live(panel('mikrofon', h('section', { id: 'talk', 'aria-label': 'Nyx' }, heard, said, h('div', { class: 'row' }, listen, write), tries), () => listen), () => {
    const m = N.nyx.mood, last = N.DIARY.at(-1);
    listen.textContent = m === 'idle' ? 'Dinle' : 'Dur'; listen.ariaLabel = m === 'idle' ? 'Nyx, dinle' : 'Dur';
    said.textContent = { idle: '"Nyx" de ya da Dinle\'ye bas.', listening: 'Dinliyorum…', thinking: 'Düşünüyorum…' }[m] ?? N.nyx.said; heard.textContent = m === 'idle' ? last ? `Son dediğin: ${last.heard}` : '' : N.nyx.heard;
  }, 'nyx', 'diary');
}
/* Drawer with a lock: Kübra */
{
  const last = h('p', { class: 'last quiet' }), one = (text, id) => btn(text, () => N.ask(id), '', `Kübra: ${text.toLocaleLowerCase('tr')}`);
  live(panel('kubra', h('section', { id: 'kub', 'aria-label': 'Kübra' }, h('h2', { class: 'big' }, 'Kübra'), h('p', {}, 'Her işlem tavandan inen levhada, basılı tutarak onaylanır.'), h('div', { class: 'row' }, one('Geçici dosyaları temizle', 'clean'), one('Ekranı kilitle', 'lock')), last), () => $('#kub .btn')), () => { const e = N.DIARY.filter(d => d.about === 'ask' && d.said !== 'Onay istendi.').at(-1); last.textContent = e ? `${N.hm(e.at)} ${e.said}` : 'Henüz işlem yok.'; }, 'diary');
}

/* ------------------------------------------------------------------ the board from the ceiling */
const board = $('#board'), hang = $('#hang'), cords = $('#cords path'), sitter = h('div', { id: 'sitter', hidden: true }), sitterFace = N.crescent(40); sitter.append(sitterFace);
const bars = n => h('span', { class: 'bars', 'aria-hidden': true }, Array.from({ length: n }, () => h('i')));
const hudIcon = glyph('speaker'), hudFill = h('i'), hudOut = h('span', { class: 'mono' }), leftOut = h('span', { class: 'mono quiet' }), askText = h('p', { id: 'asked' }), voiceText = h('p');
const fill = h('span', { class: 'fill', 'aria-hidden': true }, 'Onayla'), yesBtn = h('button', { type: 'button' }, 'Onayla', fill), noBtn = h('button', { type: 'button', onclick: () => N.deny() }, 'İptal');
N.holder(yesBtn, p => { fill.style.clipPath = `inset(0 ${(1 - p) * 100}% 0 0)`; });
const V = {
  notch: h('div', { style: 'width:96px;height:30px' }),
  music: h('button', { id: 'v-music', type: 'button', 'aria-label': 'Şimdi çalıyor', onclick: () => go('calan') }, N.cover(18), bars(5)),
  track: h('div', { id: 'v-track' }, N.cover(40), h('div', { class: 'grow' }, live(h('b', { class: 'elide' }), el => { el.textContent = media.song.title; }, 'media'), live(h('span', { class: 'quiet elide', style: 'display:block' }), el => { el.textContent = media.song.artist; }, 'media')), bars(4)),
  hud: h('div', { id: 'v-hud' }, hudIcon, h('div', { class: 'rail' }, hudFill), hudOut),
  voice: h('div', { id: 'v-voice' }, voiceText),
  ask: h('div', { id: 'v-ask', role: 'alertdialog', 'aria-labelledby': 'asker', 'aria-describedby': 'asked' }, h('div', { class: 'row' }, h('h2', { id: 'asker', class: 'grow' }, 'Kübra onayı'), leftOut), askText, h('div', { class: 'two' }, noBtn, yesBtn)),
};
$('.plate').append(...Object.values(V).map(el => { el.classList.add('v'); el.inert = true; return el; })); board.append(sitter); V.music.classList.add('v');
sitterFace.style.setProperty('--back', 'var(--wall)');
const CORD = { notch: 0, music: 14, track: 26, hud: 18, voice: 40, ask: 34 };
const drop = new Spring(-34, 190, 21, 0.1), wide = new Spring(96, 260, 28, 0.1), tall = new Spring(30, 260, 28, 0.1), swing = new Spring(0, 62, 3.6, 0.004);
const fades = Object.fromEntries(Object.keys(V).map(k => [k, 0])); let shownView = '';
function aimBoard() {
  const v = N.isle.view, el = V[v];
  if (v !== shownView) { V[shownView]?.classList.remove('here'); if (shownView) V[shownView].inert = true; el.classList.add('here'); el.inert = false; }
  const w = el.offsetWidth, hh = el.offsetHeight, down = v === 'notch' ? -hh - 4 : CORD[v];
  if (v !== shownView && !calm()) swing.v += clamp((down - drop.value) * 0.16, -11, 11) * (shownView === 'music' && v === 'notch' ? 0 : 1);
  if (v === 'ask') { swing.to(0, 80, 9); } else swing.to(0, 62, 3.6);
  drop.to(down); wide.to(w); tall.to(hh); shownView = v; hang.inert = v === 'notch'; run(swingFrame);
}
function swingFrame(dt) {
  const more = [drop.step(dt), wide.step(dt), tall.step(dt), swing.step(dt)].some(Boolean), w = wide.value, y = drop.value; let fading = false;
  hang.style.transform = `rotate(${swing.value.toFixed(3)}deg)`;
  board.style.transform = `translate(${(-w / 2).toFixed(2)}px, ${y.toFixed(2)}px)`; board.style.width = `${w.toFixed(2)}px`; board.style.height = `${tall.value.toFixed(2)}px`;
  // The cords spread from the rail to the two corners of the board.
  const a = Math.min(w * 0.36, w / 2 - 12), r = Math.min(56, a); cords.setAttribute('d', y > 0 ? `M${300 - r} 0L${300 - a} ${y}M${300 + r} 0L${300 + a} ${y}` : '');
  for (const k in V) { const goal = k === shownView ? 1 : 0; if (fades[k] !== goal) { fades[k] = calm() ? goal : clamp(fades[k] + (goal ? dt / 0.16 : -dt / 0.09), 0, 1); fading = true; V[k].style.opacity = fades[k]; V[k].style.visibility = fades[k] > 0 ? 'visible' : 'hidden'; } }
  return more || fading;
}
on('isle', aimBoard);
on('ask', () => { if (N.approval) { askText.textContent = N.approval.text; leftOut.textContent = `${N.approval.left} sn`; asker = document.activeElement; aimBoard(); V.ask.style.visibility = 'visible'; noBtn.focus({ preventScroll: true }); say(`Kübra onayı. ${N.approval.text}`); } else { yesBtn.blur(); if (asker?.isConnected && !asker.closest('[inert]')) asker.focus({ preventScroll: true }); } });
let asker = null; on('left', () => { leftOut.textContent = `${N.approval.left} sn`; });
on('nyx', () => {
  const m = N.nyx.mood, t = { listening: N.nyx.heard || 'Dinliyorum…', thinking: N.nyx.about === 'ask' ? N.nyx.heard : 'Düşünüyorum…' }[m] ?? N.nyx.said;
  if (m !== 'idle') { voiceText.textContent = t; if (m !== 'listening' && m !== 'thinking') say(t); if (N.isle.view === 'voice') aimBoard(); }
  // There is one Nyx: she leaves the monitor for the board while she talks.
  const up = m !== 'idle'; sitter.hidden = !up; perchBox.style.opacity = up ? 0 : 1; run(alive);
});
const level = new Spring(0, 420, 40, 0.1), hudFrame = dt => { const more = level.step(dt); hudFill.style.transform = `scaleX(${clamp(level.value / 100, 0, 1)})`; return more; };
function hudNow() { const b = N.isle.hud === 'bright', v = b ? lamp.bright : media.muted ? 0 : media.volume; hudIcon.firstChild.setAttribute('d', glyph(b ? 'sun' : v ? 'speaker' : 'muted').firstChild.getAttribute('d')); hudOut.textContent = `%${v}`; level.to(v); run(hudFrame); }
on('hud', () => { hudNow(); aimBoard(); });
// The board tells a level that was changed anywhere in the room.
let was = { v: media.volume, m: media.muted, b: lamp.bright };
on('media', () => { if (media.volume !== was.v || media.muted !== was.m) { was.v = media.volume; was.m = media.muted; N.hud('volume'); } run(alive); });
on('lamp', () => { if (lamp.bright !== was.b) { was.b = lamp.bright; N.hud('bright'); } });
live(hang, () => hang.style.setProperty('--ink', document.documentElement.dataset.theme === 'light' ? 'var(--text)' : media.song.accent), 'media', 'theme');

/* What moves by itself: cones, the record, Nyx; 30 times a second is enough for them */
let clockT = 0, rest30 = 0, spin = 0;
function alive(dt) {
  clockT += dt; rest30 += dt; if (rest30 < 1 / 32) return true; const passed = rest30; rest30 = 0;
  const talking = N.nyx.mood !== 'idle', m = N.music.levels(clockT), still = calm(), v = media.muted ? 0 : media.volume / 100;
  cones.forEach((g, i) => { const a = g.dataset.app ? media.apps[g.dataset.app] : null, k = still || !media.playing ? 1 : 1 + (a ? (a.name === 'Spotify' && !a.muted ? 0.1 * a.percent / 100 * v * 2 * m.bass : 0) : 0.17 * Math.sqrt(v) * m.bass), [x, y] = g.dataset.c.split(' '); if (g.k !== k) { g.k = k; g.setAttribute('transform', `translate(${x} ${y}) scale(${k.toFixed(3)}) translate(${-x} ${-y})`); } });
  if (media.playing && !still) { spin = (spin + passed * 120) % 360; $('#disc').setAttribute('transform', `rotate(${spin.toFixed(1)} 1178 238)`); }
  if (talking) sitterFace.frame(clockT, N.nyx.mood, { voice: N.nyx.mood === 'speaking' ? N.noise(clockT * 9, 1) : 0, jump: performance.now() / 1000 - N.nyx.jump }); else perch.frame(clockT, 'idle');
  const lv = [m.bass, m.mid, m.high, m.mid * 0.8, m.bass * 0.7]; for (const k of ['music', 'track']) if (shownView === k) [...$('.bars', V[k]).children].forEach((b, j) => { b.style.transform = `scaleY(${still ? 0.5 : clamp(lv[j], 0.14, 1)})`; });
  return !still && !document.hidden;
}
// The first tick of a paused page would be lost otherwise.
document.addEventListener('visibilitychange', () => run(alive));

$('footer').append(N.themeBtn());
layout(); plugFrame(0); leds.sync(); if (lamp.linked) leds.lit.jump(1); run(lampFrame); aimBoard(); if (N.isle.view === 'music') { drop.jump(CORD.music); swing.jump(0); } run(swingFrame); run(alive);
document.fonts.ready.then(() => { layout(); aimBoard(); });
if (location.hash.length > 1 && VIEWS[location.hash.slice(1)]?.r) { go(location.hash.slice(1), false); layout(); }
