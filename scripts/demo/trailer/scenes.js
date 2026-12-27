const WORKERS = [
  ['enemies', 'Claude Code'],
  ['score', 'Claude Code'],
  ['neon', 'Claude Code'],
];
const MODS = ['Mission Control', 'Code Review', 'Status Cards'];
const modsNotice = (shown) =>
  `<div class="mods" style="opacity:${shown}"><span><b>Custom mods</b>, not in a plain install: ${MODS.join(', ')}</span></div>`;
let M = {},
  mark = '';
const img = (dir, i) =>
  `<img class="full" src="frames/${dir}/${String(Math.max(0, Math.floor(i))).padStart(5, '0')}.jpg">`;
const shake = (t, at, size) => {
  const k = Math.max(0, 1 - (t - at) / 0.45);
  return t < at
    ? ''
    : `transform:translate(${Math.sin(t * 90) * size * k * k}px,${Math.cos(t * 71) * size * k * k}px) scale(${1 + 0.03 * k * k});`;
};
const whole = (style) => screen(0, 0, 112, 34, style);
const flash = (t, at, colour) =>
  t < at || t > at + 0.35
    ? ''
    : `<div class="full" style="background:${colour};opacity:${0.5 * (1 - (t - at) / 0.35)}"></div>`;
const TILES = [
  [0, 2],
  [56, 2],
  [0, 17],
  [56, 17],
].map(([x, y]) => ({ x, y, w: 56, h: 15 }));
const glow = (p, colour, a) =>
  `<div style="position:absolute;left:${p.x * CW}px;top:${p.y * CH}px;width:${p.w * CW}px;height:${p.h * CH}px;border:6px solid ${colour};box-shadow:0 0 ${80 + 120 * a}px ${28 * a}px ${colour};opacity:${a}"></div>`;

const scenes = [
  {
    name: 'boring',
    len: 4,
    draw(t) {
      const word = (w, at, hot) => {
        const p = back(seg(t, at, at + 0.3));
        return `<span style="opacity:${clamp(p * 2)};transform:translateY(${(1 - p) * 90}px) scale(${lerp(hot ? 3 : 1.5, 1, p)})">${hot ? `<em>${w}</em>` : w}</span>`;
      };
      $('#stage').innerHTML =
        `<div class="full" style="${shake(t, 2.2, 26)}">${img('before', t * 60)}</div>`;
      $('#hud').innerHTML =
        `<div class="fade" style="opacity:${seg(t, 0.5, 0.8)}"></div><div class="title">${word('This', 0.6)}${word('game', 0.72)}${word('is', 0.84)}${word('boring.', 1.95, true)}</div>`;
    },
  },
  {
    name: 'ask',
    len: 8,
    src: () => [
      [0, M.type - 0.6],
      [7, M.sent],
      [8, M.sent + 1],
    ],
    draw(t) {
      const row = findRow(/❯\s(M|█)/) + 1 || 28,
        second = /each\.|Make starfall exciting.*worker\s/.test(
          cells.map((_, y) => text(y)).join(''),
        );
      const cam = path(t, [
        { at: 0, x: 48, y: row, w: 44, ry: -9, rx: 7 },
        { at: 3.6, x: 88, y: row, w: 44, ry: 6, rx: 4 },
        { at: 4.3, x: 50, y: row + 1, w: 44, ry: -7, rx: 5 },
        { at: 6.7, x: 76, y: row + 1, w: 44, ry: 5, rx: 4 },
        { at: 7.4, x: 56, y: 17, w: 118, ease: out },
      ]);
      $('#stage').innerHTML = camera(cam, whole());
      $('#hud').innerHTML = title('Ask *once.', t - 0.5);
    },
  },
  {
    name: 'dispatch',
    len: 7,
    src: () => [
      [0, M.sent + 1],
      [2.4, M.dispatched],
      [7, M.dispatched + 1.8],
    ],
    draw(t) {
      const row = findRow(/Dispatched: enemies|Dispatched/);
      const cam = path(t, [
        { at: 0, x: 56, y: 17, w: 118 },
        { at: 2, x: 56, y: 17, w: 112, rx: 3 },
        { at: 2.6, x: 58, y: row < 0 ? 17 : row + 1.5, w: 60 },
        { at: 7, x: 58, y: row < 0 ? 17 : row + 1.5, w: 58 },
      ]);
      const cards = WORKERS.map(([n, agent], i) => {
        const p = back(seg(t, 3.8 + i * 0.16, 4.5 + i * 0.16));
        return `<div style="position:absolute;left:${110 + i * 580}px;top:250px;width:540px;height:350px;border:4px solid #ff5c54;border-radius:18px;background:#200b0ef2;padding:34px 38px;opacity:${clamp(p * 2)};transform:translate(${(1 - p) * (1 - i) * 580}px,${(1 - p) * 260}px) rotate(${(1 - p) * (i - 1) * 24}deg) scale(${lerp(0.3, 1, p)});box-shadow:0 30px 90px #000"><div style="font-size:68px;font-weight:800;color:#fff">${n}</div><div style="font-size:34px;line-height:54px;color:#c9b8ad;margin-top:20px">${agent}<br>its own git worktree<br><span style="color:#ffb627">branch ${n}</span></div></div>`;
      }).join('');
      $('#stage').innerHTML =
        `<div class="full" style="opacity:${lerp(1, 0.1, seg(t, 3.7, 4.1))}">${camera(cam, whole())}</div>${cards}`;
      $('#hud').innerHTML = title('*Fleet starts the agents.', t - 4.1);
    },
  },
  {
    name: 'wall',
    len: 6,
    src: () => [
      [0, M.wall + 0.3],
      [6, M.dive - 1.2],
    ],
    draw(t) {
      const cam = path(t, [
        { at: 0, x: 58, y: 20, w: 150, rx: 20, ry: -17, rz: 3, sy: 480 },
        { at: 5, x: 56, y: 18, w: 126, rx: 9, ry: 7, rz: -1.5, sy: 480, ease: (p) => p },
        { at: 6, x: 56, y: 18, w: 116, sy: 470 },
      ]);
      const tiles = TILES.map((p, i) => {
        const k = back(seg(t, 0.05 + i * 0.13, 0.8 + i * 0.13));
        return screen(
          p.x,
          p.y,
          p.w,
          p.h,
          `opacity:${clamp(k * 1.6)};transform:translate3d(${(1 - k) * (i % 2 ? 900 : -900)}px,${(1 - k) * (i > 1 ? 500 : -500)}px,${(1 - k) * 700}px) rotateY(${(1 - k) * (i % 2 ? -70 : 70)}deg)`,
        );
      }).join('');
      $('#stage').innerHTML = camera(
        cam,
        screen(0, 1, 112, 1, `opacity:${seg(t, 0.8, 1.2)}`) + tiles,
      );
      $('#hud').innerHTML = title('Watch them *all.', t - 0.9, 4.6);
    },
  },
  {
    name: 'decide',
    len: 9,
    src: () => [
      [0, M.dive - 1.2],
      [1.6, M.dive],
      [2.6, M.question + 0.2],
      [6.2, M.answered + 0.1],
      [7.6, M.answered + 6],
      [8, M.wall2 + 0.6],
      [9, M.wall2 + 3.1],
    ],
    draw(t, s) {
      const dived =
          s >= M.dive && s < M.wall2 && findRow(/Ask · |❯ /) >= 0 && findRow(/Mission control/) < 0,
        back2 = s >= M.wall2 + 0.5,
        i = TILES.findIndex((q) =>
          text(q.y)
            .slice(q.x, q.x + q.w)
            .includes('◆'),
        ),
        p = TILES[i < 0 ? 3 : i],
        ask = findRow(/Ask · /);
      const row = ask < 0 ? 23 : ask + 4,
        a = 0.5 + 0.5 * Math.sin(t * 9);
      const cam = back2
        ? path(t, [
            { at: 8, x: 56, y: 18, w: 70 },
            { at: 8.8, x: 56, y: 18, w: 118, ry: 4, rx: 4, ease: out },
          ])
        : dived
          ? path(t, [
              { at: 2.6, x: 70, y: row + 5, w: 92 },
              { at: 3.4, x: 70, y: row + 4, w: 86 },
              { at: 6.2, x: 70, y: row + 4, w: 82 },
              { at: 6.9, x: 70, y: 26, w: 88 },
            ])
          : path(t, [
              { at: 0, x: 56, y: 18, w: 116, sy: 470 },
              { at: 1.1, x: 56, y: 18, w: 114, sy: 470 },
              { at: 2.5, x: p.x + 28, y: p.y + 7, w: 60 },
            ]);
      $('#stage').innerHTML = camera(
        cam,
        whole() + (!dived && s < M.answered ? glow(p, '#ff3b30', a) : ''),
      );
      $('#hud').innerHTML =
        flash(t, 6.2, '#6eff6e') + title('They ask. *You *decide.', t - 1.5, 5.6);
    },
  },
  {
    name: 'quit',
    len: 11,
    src: () => [
      [0, M.wall2 + 3.1],
      [1.1, M.quit - 0.05],
      [1.5, M.list],
      [3, M.back - 1.2],
      [4, M.back],
      [4.9, M.wall3 + 0.3],
      [9, M.merging],
      [11, M.merging + 10],
    ],
    draw(t, s) {
      const shell = s >= M.quit + 0.3 && s < M.back + 1.2,
        hit = back(seg(t, 0.35, 0.6)) * (1 - seg(t, 1.1, 1.3));
      const squeeze = shell ? out(seg(t, 1.1, 1.6)) : 1 - io(seg(t, 0.85, 1.1));
      const cam = shell
        ? path(t, [
            { at: 0, x: 44, y: 8, w: 92 },
            { at: 2.5, x: 44, y: 8, w: 92 },
            { at: 3.2, x: 26, y: 5.6, w: 56, ease: out },
          ])
        : path(t, [
            { at: 0, x: 56, y: 18, w: 118, ry: 4, rx: 4 },
            { at: 0.8, x: 56, y: 18, w: 116 },
            { at: 4.8, x: 56, y: 18, w: 90 },
            { at: 5.4, x: 56, y: 18, w: 116, ease: out },
            { at: 9, x: 56, y: 18, w: 122, rx: 12, ry: -10, rz: 1.5 },
            { at: 9.5, x: 66, y: 17, w: 96, ease: out },
            { at: 11, x: 66, y: 17, w: 92 },
          ]);
      $('#stage').innerHTML =
        `<div class="full" style="transform:scaleY(${Math.max(0.004, t > 1.6 ? 1 : squeeze)})">${camera(cam, whole())}</div>`;
      $('#hud').innerHTML =
        (hit > 0
          ? `<div style="position:absolute;left:0;right:0;top:330px;text-align:center;opacity:${clamp(hit * 2)};transform:scale(${lerp(2.2, 1, hit)})"><span class="key">Ctrl</span> <span class="key">Q</span></div>`
          : '') + title('Quit. They *keep *working.', t - 1.3, 5.4);
    },
  },
  {
    name: 'review',
    len: 11,
    src: () => [
      [0, M.diff],
      [3.6, M.note],
      [6.6, M.send - 0.2],
      [7, M.send + 0.8],
      [8.3, M.send + 2.6],
      [8.4, M.fixed - 9],
      [9.9, M.fixed - 1.4],
      [10, M.reviewed + 1],
      [11, M.reviewed + 2],
    ],
    draw(t, s) {
      const note = findRow(/\[Note\]|Bigger expl/),
        sent = s >= M.send + 0.4,
        y = note < 0 ? 18 : note;
      const cam = sent
        ? path(t, [
            { at: 6.7, x: 66, y: 10, w: 60 },
            { at: 7.3, x: 62, y: 6, w: 70, ease: out },
            { at: 8.3, x: 62, y: 6, w: 66 },
            { at: 8.7, x: 69, y: 19, w: 86, ease: out },
            { at: 11, x: 69, y: 19, w: 82 },
          ])
        : path(t, [
            { at: 0, x: 66, y: 17, w: 92, ry: -24, rx: 9, rz: 2 },
            { at: 3, x: 68, y: 17, w: 84, ry: -13, rx: 6, rz: 1, ease: (p) => p },
            { at: 3.7, x: 56, y: 27, w: 66 },
            { at: 6.6, x: 56, y: 27, w: 62 },
          ]);
      $('#stage').innerHTML = camera(cam, whole());
      $('#hud').innerHTML =
        flash(t, 6.75, '#ffb627') + title('Review it. Send a *note.', t - 0.6, 6);
    },
  },
  {
    name: 'themes',
    len: 5,
    src: () =>
      LOOKS.flatMap(({ from }, i) => [
        [i, from()],
        [i + 0.98, from() + 0.9],
      ]),
    draw(t) {
      const p = seg(t % 1, 0, 1),
        i = Math.floor(t),
        z = lerp(1.08, 1, out(p * 3));
      $('#stage').innerHTML =
        `<div class="full" style="transform:scale(${z})">${camera({ ...NEUTRAL, ry: (i % 2 ? 1 : -1) * 5, rx: 3, ...LOOKS[Math.min(i, 4)].view }, whole())}</div>`;
      $('#hud').innerHTML = title('Make it *yours.', t - 0.2);
    },
  },
  {
    name: 'after',
    len: 9,
    draw(t) {
      const open = io(seg(t, 0.5, 1.1)) * 960,
        half = (side) =>
          `<div class="full" style="clip-path:inset(0 ${side < 0 ? '50% 0 0' : '0 0 50%'});transform:translateX(${side * open}px) rotate(${(side * open) / 200}deg)">${img('before', 0)}</div>`;
      $('#stage').innerHTML =
        `<div class="full" style="transform:scale(${lerp(1.15, 1, out(seg(t, 0.5, 1.6)))})">${img('after', t * 60)}</div>${open < 960 ? half(-1) + half(1) : ''}`;
      $('#hud').innerHTML = title('One *request later.', t - 1.4, 4.2);
    },
  },
  {
    name: 'logo',
    len: 5,
    draw(t) {
      const p = back(seg(t, 0.1, 0.7)),
        q = out(seg(t, 0.8, 1.3)),
        r = out(seg(t, 1.3, 1.8));
      $('#stage').innerHTML =
        `<div style="position:absolute;left:0;right:0;top:150px;text-align:center"><div class="mark" style="width:380px;height:380px;margin:auto;opacity:${clamp(p * 2)};transform:scale(${lerp(0.4, 1, p)}) rotate(${(1 - p) * -30}deg)">${mark}</div><div style="font-size:190px;font-weight:800;color:#ff5c54;letter-spacing:-8px;line-height:230px;opacity:${q};transform:translateY(${(1 - q) * 60}px)">thurbox</div><div style="font-size:68px;margin-top:26px;opacity:${r}">thurbox.thurbeen.eu</div></div>`;
      $('#hud').innerHTML = '';
    },
  },
];
const FULL = { x: 56, y: 17, w: 113, sy: 540 };
const LOOKS = [
  { from: () => M['theme-dracula'] + 0.3, view: { x: 28, y: 9.5, w: 58, sy: 470 } },
  { from: () => M['theme-tokyo-night'] - 2.4, view: FULL },
  { from: () => M['theme-tokyo-night'] + 0.3, view: FULL },
  { from: () => M['theme-synthwave'] + 0.3, view: FULL },
  { from: () => M['theme-doom'] + 0.3, view: FULL },
];
let at0 = 0;
for (const s of scenes) {
  s.at = at0;
  at0 += s.len;
}
window.total = at0;
window.setup = async () => {
  await load('take.cast');
  const lines = (await (await fetch('marks')).text()).trim().split('\n');
  for (const line of lines) {
    const [name, second] = line.split(' ');
    M[name] = Number(second);
  }
  mark = (await (await fetch('logo-mark.svg')).text()).replace(
    '<svg',
    '<svg style="width:100%;height:100%"',
  );
};
const neverBackwards = (keys) => {
  let latest = 0;
  return keys.map(([at, source]) => [at, (latest = Math.max(latest, source))]);
};
window.at = async (time) => {
  const s = scenes.findLast((x) => time >= x.at),
    t = time - s.at;
  let real = 0,
    rate = 0;
  if (s.src) {
    const k = neverBackwards(s.src());
    let i = 0;
    while (i < k.length - 2 && t >= k[i + 1][0]) i++;
    const [[a, x], [b, y]] = [k[i], k[i + 1]];
    if ([a, x, b, y].some(Number.isNaN)) throw new Error(`${s.name}: a mark is missing`);
    real = lerp(x, y, seg(t, a, b));
    rate = (y - x) / (b - a);
    await seek(real);
  }
  s.draw(t, real);
  if (s.src)
    $('#hud').innerHTML +=
      modsNotice(s.name === 'ask' ? seg(t, 0.1, 0.5) : 1) +
      clock(real - M.type, rate < 0.75 ? rate.toFixed(1) : Math.max(1, Math.round(rate)));
  await Promise.all([...document.images].map((i) => i.decode()));
};
