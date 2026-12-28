const WORKERS = [
  ['enemies', 'Claude Code'],
  ['score', 'Claude Code'],
  ['neon', 'Claude Code'],
];
const modsNotice = (shown) =>
  `<div class="mods" style="opacity:${shown}"><span><b>Custom mod</b>, not in a plain install: Mission Control</span></div>`;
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
const PANE = { x: 70, w: 84 };
const glow = (p, colour, a) =>
  `<div style="position:absolute;left:${p.x * CW}px;top:${p.y * CH}px;width:${p.w * CW}px;height:${p.h * CH}px;border:5px solid ${colour};box-shadow:0 0 30px 2px ${colour};opacity:${a}"></div>`;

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
    len: 7,
    src: () => [
      [0, M.type - 0.6],
      [6, M.sent],
      [7, M.sent + 0.8],
    ],
    draw(t) {
      const row = findRow(/❯\s(M|█)/) + 1 || 28;
      const cam = path(t, [
        { at: 0, x: 50, y: row, w: 44, ry: -9, rx: 7 },
        { at: 3.8, x: 92, y: row, w: 44, ry: 6, rx: 4 },
        { at: 4.6, x: 54, y: row + 1, w: 48, ry: -5, rx: 5 },
        { at: 6, x: 60, y: row + 1, w: 54, ry: 3, rx: 3 },
        { at: 6.8, x: 56, y: 17, w: 118, ease: out },
      ]);
      $('#stage').innerHTML = camera(cam, whole());
      $('#hud').innerHTML = title('Ask *once.', t - 0.5);
    },
  },
  {
    name: 'dispatch',
    len: 7,
    src: () => [
      [0, M.sent + 0.8],
      [2, M.workers - 2],
      [3.6, M.workers + 1],
      [7, M.dispatched + 1.8],
    ],
    draw(t) {
      const cam = path(t, [
        { at: 0, x: 56, y: 17, w: 118 },
        { at: 1.2, x: 56, y: 17, w: 114, rx: 3 },
        { at: 2, x: 21, y: 6, w: 46, ry: 6, rx: 3 },
        { at: 7, x: 21, y: 6, w: 42, ry: 3 },
      ]);
      const cards = WORKERS.map(([n, agent], i) => {
        const p = back(seg(t, 3.8 + i * 0.16, 4.5 + i * 0.16));
        return `<div style="position:absolute;left:${110 + i * 580}px;top:250px;width:540px;height:350px;border:4px solid #ff5c54;border-radius:18px;background:#200b0ef2;padding:34px 38px;opacity:${clamp(p * 2)};transform:translate(${(1 - p) * (1 - i) * 580}px,${(1 - p) * 260}px) rotate(${(1 - p) * (i - 1) * 24}deg) scale(${lerp(0.3, 1, p)});box-shadow:0 30px 90px #000"><div style="font-size:68px;font-weight:800;color:#fff">${n}</div><div style="font-size:34px;line-height:54px;color:#c9b8ad;margin-top:20px">${agent}<br>its own git worktree<br><span style="color:#ffb627">branch ${n}</span></div></div>`;
      }).join('');
      $('#stage').innerHTML =
        `<div class="full" style="opacity:${lerp(1, 0.1, seg(t, 3.7, 4.1))}">${camera(cam, whole())}</div>${cards}`;
      $('#hud').innerHTML = title('*Fleet starts the agents.', t - 2.2);
    },
  },
  {
    name: 'decide',
    len: 8,
    src: () => [
      [0, M.question - 5],
      [1.2, M.question + 0.3],
      [5.6, M.answered + 0.1],
      [6.6, M.answered + 1.5],
      [8, M.agent + 2],
    ],
    draw(t) {
      const ask = findRow(/Ask · /),
        y = ask < 0 ? 20 : ask + 6;
      const cam = path(t, [
        { at: 0, x: 56, y: 17, w: 118 },
        { at: 1.1, x: 56, y: 17, w: 114 },
        { at: 1.8, x: 66, y, w: 76, ease: out },
        { at: 5.6, x: 66, y, w: 70 },
        { at: 6.4, x: 56, y: 17, w: 116, ease: out },
        { at: 8, x: 56, y: 17, w: 110 },
      ]);
      $('#stage').innerHTML = camera(cam, whole());
      $('#hud').innerHTML =
        flash(t, 5.6, '#6eff6e') + title('They ask. *You *decide.', t - 1.2, 5.6);
    },
  },
  {
    name: 'quit',
    len: 7,
    src: () => [
      [0, M.agent + 2],
      [0.7, M.quit - 0.05],
      [1.1, M.list],
      [2.7, M.back - 1.2],
      [3.6, M.back],
      [4.5, M.returned - 1.5],
      [7, M.opened],
    ],
    draw(t, s) {
      const shell = s >= M.quit + 0.3 && s < M.back + 1.2,
        hit = back(seg(t, 0.15, 0.4)) * (1 - seg(t, 0.8, 1));
      const squeeze = shell ? out(seg(t, 0.75, 1.2)) : 1 - io(seg(t, 0.55, 0.75));
      const cam = shell
        ? path(t, [
            { at: 0, x: 44, y: 8, w: 92 },
            { at: 2.2, x: 44, y: 8, w: 92 },
            { at: 2.9, x: 26, y: 5.6, w: 56, ease: out },
          ])
        : path(t, [
            { at: 0, x: 56, y: 17, w: 114 },
            { at: 4.4, x: 56, y: 17, w: 90 },
            { at: 5, x: 56, y: 17, w: 118, rx: 8, ry: -8, rz: 1, ease: out },
            { at: 7, x: 60, y: 17, w: 104 },
          ]);
      $('#stage').innerHTML =
        `<div class="full" style="transform:scaleY(${Math.max(0.004, t > 1.3 ? 1 : squeeze)})">${camera(cam, whole())}</div>`;
      $('#hud').innerHTML =
        (hit > 0
          ? `<div style="position:absolute;left:0;right:0;top:330px;text-align:center;opacity:${clamp(hit * 2)};transform:scale(${lerp(2.2, 1, hit)})"><span class="key">Ctrl</span> <span class="key">Q</span></div>`
          : '') + title('Quit. They *keep *working.', t - 1, 5.6);
    },
  },
  {
    name: 'sleep',
    len: 8,
    src: () => [
      [0, M.opened + 3],
      [2.6, M.paused - 2.6],
      [3.2, M.paused + 0.1],
      [8, M.paused + 5],
    ],
    draw(t) {
      const cam = path(t, [
        { at: 0, x: PANE.x, y: 20, w: 92, ry: -6, rx: 4 },
        { at: 2.6, x: PANE.x, y: 20, w: 82 },
        { at: 3.3, x: PANE.x, y: 16, w: 56, ease: out },
        { at: 5.2, x: PANE.x, y: 16, w: 52 },
        { at: 6, x: 28, y: 8, w: 62 },
        { at: 8, x: 27, y: 8, w: 58 },
      ]);
      $('#stage').innerHTML = camera(cam, whole());
      $('#hud').innerHTML =
        title('Pull requests *open.', t - 0.3, 2.6) + title('Nothing to do? They *sleep.', t - 3.3);
    },
  },
  {
    name: 'merge',
    len: 6,
    src: () => [
      [0, M.merge - 0.3],
      [3.2, M.merged],
      [6, M.merged + 1.6],
    ],
    draw(t) {
      const cam = path(t, [
        { at: 0, x: 60, y: 6, w: 76, ry: -5, rx: 4 },
        { at: 3.2, x: 58, y: 5.5, w: 62 },
        { at: 6, x: 60, y: 5.5, w: 66 },
      ]);
      $('#stage').innerHTML = camera(cam, whole());
      $('#hud').innerHTML = flash(t, 3.25, '#6eff6e') + title('Merge *one.', t - 0.4);
    },
  },
  {
    name: 'wake',
    len: 12,
    src: () => [
      [0, M.waiting + 0.6],
      [1.4, M.waiting + 2],
      [2.6, M.waking - 0.6],
      [3.6, M.told - 0.1],
      [4.2, M.told + 0.4],
      [10.8, M.told + 1.2],
      [12, M.told + 5],
    ],
    draw(t) {
      const row = findRow(/mergeable: no|Bigger explosions/),
        y = row < 0 ? 12 : row;
      const cam = path(t, [
        { at: 0, x: PANE.x, y: 15, w: 70 },
        { at: 2.4, x: PANE.x, y: 15, w: 60 },
        { at: 3.4, x: 60, y: 17, w: 112, ease: out },
        { at: 4.4, x: PANE.x, y: 17, w: 100 },
        { at: 5.2, x: 66, y: y - 1, w: 74, ease: out },
        { at: 11, x: 66, y: y - 1, w: 68 },
        { at: 12, x: PANE.x, y: 17, w: 92 },
      ]);
      const line =
        row < 0 || t < 5
          ? ''
          : glow(
              { x: 29, y: row, w: 82, h: 1 },
              '#ffb627',
              seg(t, 5, 5.4) * (1 - seg(t, 11, 11.4)),
            );
      $('#stage').innerHTML = camera(cam, whole() + line);
      $('#hud').innerHTML =
        flash(t, 3, '#ffb627') +
        title('Fleet *wakes the right one.', t - 2.9, 3.6) +
        title('*Nobody typed this.', t - 6.7, 5.1);
    },
  },
  {
    name: 'fix',
    len: 6,
    src: () => [
      [0, M.told + 5],
      [4, M.pushed],
      [6, M.fixed + 1],
    ],
    draw(t) {
      const cam = path(t, [
        { at: 0, x: PANE.x, y: 17, w: 92 },
        { at: 4, x: PANE.x, y: 18, w: 100, ry: -7, rx: 5 },
        { at: 4.8, x: PANE.x, y: 19, w: 84, ease: out },
        { at: 6, x: PANE.x, y: 19, w: 80 },
      ]);
      $('#stage').innerHTML = camera(cam, whole());
      $('#hud').innerHTML = title('It fixes the *conflict.', t - 0.3);
    },
  },
  {
    name: 'mod',
    len: 13,
    src: () => [
      [0, M['ask-mod'] - 0.2],
      [4, M['sent-mod']],
      [6, M.installed],
      [6.6, M.wall],
      [8.6, M.wall + 2],
      [13, Math.max(M['merged-last'], M.wall) + 12],
    ],
    draw(t, s) {
      const row = findRow(/❯\s(A|█)/) + 1 || 28;
      const cam =
        s >= M.wall + 0.1
          ? path(t, [
              { at: 0, x: 56, y: 17, w: 150, rx: 18, ry: -14, rz: 2, sy: 480 },
              { at: 6.6, x: 56, y: 17, w: 150, rx: 18, ry: -14, rz: 2, sy: 480 },
              { at: 8, x: 56, y: 17, w: 120, rx: 4, ry: 4, sy: 480, ease: out },
              { at: 13, x: 56, y: 17, w: 114, sy: 480 },
            ])
          : path(t, [
              { at: 0, x: 52, y: row, w: 48, ry: -7, rx: 6 },
              { at: 3.4, x: 88, y: row, w: 48, ry: 5, rx: 4 },
              { at: 4.2, x: PANE.x, y: 18, w: 96, ease: out },
              { at: 6, x: PANE.x, y: 18, w: 88 },
            ]);
      $('#stage').innerHTML = camera(cam, whole());
      $('#hud').innerHTML =
        flash(t, 6.6, '#ff5c54') +
        title('Want a new view? *Ask.', t - 0.4, 5.6) +
        title('Every agent *at *once.', t - 7.4, 5);
    },
  },
  {
    name: 'after',
    len: 7,
    draw(t) {
      const open = io(seg(t, 0.5, 1.1)) * 960,
        half = (side) =>
          `<div class="full" style="clip-path:inset(0 ${side < 0 ? '50% 0 0' : '0 0 50%'});transform:translateX(${side * open}px) rotate(${(side * open) / 200}deg)">${img('before', 0)}</div>`;
      $('#stage').innerHTML =
        `<div class="full" style="transform:scale(${lerp(1.15, 1, out(seg(t, 0.5, 1.6)))})">${img('after', t * 60)}</div>${open < 960 ? half(-1) + half(1) : ''}`;
      $('#hud').innerHTML = title('Not boring *any *more.', t - 1.4, 4);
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
      (s.name === 'mod' ? modsNotice(seg(t, 0.1, 0.5)) : '') +
      clock(real - M.type, rate < 0.75 ? rate.toFixed(1) : Math.max(1, Math.round(rate)));
  await Promise.all([...document.images].map((i) => i.decode()));
};
