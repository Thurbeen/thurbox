const PANE_LEFT = 29;
const CW = 24,
  CH = 52.8;
const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
const lerp = (a, b, t) => a + (b - a) * t;
const seg = (t, a, b) => clamp((t - a) / (b - a));
const io = (t) => ((t = clamp(t)), t < 0.5 ? 16 * t ** 5 : 1 - (-2 * t + 2) ** 5 / 2);
const out = (t) => 1 - (1 - clamp(t)) ** 4;
const back = (t) => ((t = clamp(t)), 1 + 2.4 * (t - 1) ** 3 + 1.4 * (t - 1) ** 2);
const esc = (s) => s.replace(/[&<>]/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;' })[c]);
const $ = (s) => document.querySelector(s);

const term = new Terminal({ cols: 112, rows: 34, allowProposedApi: true, scrollback: 0 });
let events = [],
  cursor = 0,
  sourceTime = -1,
  cells = [];
async function load(cast) {
  const lines = (await (await fetch(cast)).text()).trim().split('\n');
  events = lines
    .slice(1)
    .map((l) => JSON.parse(l))
    .filter((e) => e[1] === 'o');
}
const ANSI = [
  '#1a080a',
  '#ff5c54',
  '#6eff6e',
  '#ffb627',
  '#00d9ff',
  '#ff8c8c',
  '#8be9fd',
  '#e0e0e0',
  '#606060',
  '#ff8c84',
  '#9dff9d',
  '#ffd27a',
  '#7ae9ff',
  '#ffb0b0',
  '#b5f3ff',
  '#ffffff',
];
const cube = (n) =>
  n < 16
    ? ANSI[n]
    : n > 231
      ? `rgb(${[0, 0, 0].map(() => 8 + (n - 232) * 10)})`
      : `rgb(${[36, 6, 1].map((d) => ((v) => (v ? 55 + v * 40 : 0))(Math.floor((n - 16) / d) % 6))})`;
const hex = (n) => '#' + n.toString(16).padStart(6, '0');
const colour = (c, kind) =>
  c[`is${kind}Default`]()
    ? null
    : c[`is${kind}RGB`]()
      ? hex(c[`get${kind}Color`]())
      : cube(c[`get${kind}Color`]());
async function seek(t) {
  if (t < sourceTime) throw new Error(`source time runs backwards: ${t} < ${sourceTime}`);
  sourceTime = t;
  let data = '';
  while (cursor < events.length && events[cursor][0] <= t) data += events[cursor++][2];
  if (data || !cells.length) {
    if (data) await new Promise((r) => term.write(data, r));
    snapshot();
  }
}
const ACCOUNT_NOTICE =
  /Claude Team|You've got mail|Your organization may|settings are centrally|more notice/;
function snapshot() {
  const buffer = term.buffer.active;
  cells = [];
  for (let y = 0; y < term.rows; y++) {
    const line = buffer.getLine(buffer.viewportY + y),
      row = [];
    for (let x = 0; x < term.cols; x++) {
      const c = line.getCell(x);
      let fg = colour(c, 'Fg') ?? '#e0e0e0',
        bg = colour(c, 'Bg');
      if (c.isInverse()) [fg, bg] = [bg ?? '#1a080a', fg];
      row.push({
        ch: c.getChars() || ' ',
        w: c.getWidth(),
        fg,
        bg,
        s:
          (c.isBold() ? 'font-weight:700;' : '') +
          (c.isDim() ? 'opacity:.6;' : '') +
          (c.isItalic() ? 'font-style:italic;' : '') +
          (c.isUnderline() ? 'text-decoration:underline;' : ''),
      });
    }
    if (ACCOUNT_NOTICE.test(row.map((c) => c.ch).join('')))
      for (const c of row.slice(PANE_LEFT, -1)) Object.assign(c, { ch: ' ', bg: null });
    cells.push(row);
  }
}
const text = (y) => cells[y]?.map((c) => c.ch).join('') ?? '';
const findRow = (re) => cells.findIndex((_, y) => re.test(text(y)));
function screen(x, y, w, h, style = '') {
  let html = '';
  for (let r = y; r < y + h; r++) {
    let run = '',
      open = null,
      spans = '';
    const flush = () => {
      if (open)
        spans += `<span style="width:${open.n * CW}px;color:${open.fg};${open.bg ? `background:${open.bg};` : ''}${open.s}">${esc(run)}</span>`;
      run = '';
    };
    for (let c = x; c < x + w; c++) {
      const k = cells[r][c];
      if (!k || k.w === 0) {
        if (open) open.n++;
        continue;
      }
      const lone = k.ch.codePointAt(0) > 0x24ff && !(k.ch >= '\u2500' && k.ch <= '\u259f');
      if (!open || lone || open.lone || open.fg !== k.fg || open.bg !== k.bg || open.s !== k.s) {
        flush();
        open = { fg: k.fg, bg: k.bg, s: k.s, n: 0, lone };
      }
      run += k.ch;
      open.n++;
    }
    flush();
    html += `<div class="row" style="top:${(r - y) * CH}px">${spans}</div>`;
  }
  return `<div class="scr" style="left:${x * CW}px;top:${y * CH}px;width:${w * CW}px;height:${h * CH}px;${style}">${html}</div>`;
}
const camera = ({ x, y, w, rx = 0, ry = 0, rz = 0, sx = 960, sy = 450 }, inner) => {
  const z = 1920 / (w * CW);
  return `<div class="world" style="transform:translate(${sx}px,${sy}px) rotateX(${rx}deg) rotateY(${ry}deg) rotateZ(${rz}deg) scale(${z}) translate(${-x * CW}px,${-y * CH}px)">${inner}</div>`;
};
const NEUTRAL = { rx: 0, ry: 0, rz: 0, sx: 960, sy: 450 };
function path(t, keys) {
  let i = 0;
  while (i < keys.length - 1 && t >= keys[i + 1].at) i++;
  const a = { ...NEUTRAL, ...keys[i] },
    b = { ...NEUTRAL, ...(keys[i + 1] ?? keys[i]) };
  if (!keys[i + 1]) return a;
  const move = b.move ?? b.at - a.at,
    p = (b.ease ?? io)(seg(t, b.at - move, b.at)),
    r = {};
  for (const k of ['x', 'y', 'w', 'rx', 'ry', 'rz', 'sx', 'sy'])
    r[k] = k === 'w' ? Math.exp(lerp(Math.log(a[k]), Math.log(b[k]), p)) : lerp(a[k], b[k], p);
  return r;
}
const title = (words, t, end = 99) => {
  if (t < 0 || t > end) return '';
  const hide = seg(t, end - 0.18, end);
  return `<div style="opacity:${1 - hide}"><div class="fade" style="opacity:${seg(t, 0, 0.25)}"></div><div class="title">${words
    .split(' ')
    .map((w, i) => {
      const p = back(seg(t, i * 0.09, i * 0.09 + 0.32)),
        hot = w.startsWith('*');
      return `<span style="opacity:${clamp(p * 2)};transform:translateY(${(1 - p) * 90}px) scale(${lerp(1.5, 1, p)})">${hot ? `<em>${w.slice(1)}</em>` : w}</span>`;
    })
    .join('')}</div></div>`;
};
const mmss = (s) =>
  `${String(Math.floor(s / 60)).padStart(2, '0')}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
const clock = (s, rate) =>
  `<div class="clock">real time ${mmss(Math.max(0, s))} <b>×${rate}</b></div>`;
