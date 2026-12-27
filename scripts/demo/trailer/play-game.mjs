import { mkdir } from 'node:fs/promises';
import path from 'node:path';
import { openPage } from './browser.mjs';

const FPS = 60;
const [root, out, seconds, skip, player, seed] = process.argv.slice(2);

function useSteppedClock(seed) {
  let now = 0;
  let queue = [];
  let random = seed;
  performance.now = () => now;
  Date.now = () => 1.8e12 + now;
  Math.random = () => (random = (random * 16807) % 2147483647) / 2147483647;
  window.requestAnimationFrame = (callback) => queue.push(callback);
  window.tick = (ms) => {
    now += ms;
    const due = queue;
    queue = [];
    for (const callback of due) callback(now);
  };
}

function steer(frame) {
  const { state, input } = window.game;
  const { ship, enemies } = state;
  const shotPixelsPerFrame = 16.25;
  const previousX = (window.previousX ??= new Map());
  const aim = (enemy) => {
    const drift = enemy.x - (previousX.get(enemy) ?? enemy.x);
    const framesToHit = Math.max(0, ship.y - enemy.y) / shotPixelsPerFrame;
    return Math.min(1220, Math.max(60, enemy.x + drift * framesToHit));
  };
  const distance = (enemy) => Math.abs(aim(enemy) - ship.x) - enemy.y * 0.6;
  const [target] = enemies
    .filter((enemy) => enemy.y > 0 && enemy.y < ship.y - 60)
    .sort((a, b) => distance(a) - distance(b));
  const threat = enemies.find(
    (enemy) => Math.abs(enemy.x - ship.x) < 70 && ship.y - enemy.y < 130 && enemy.y < ship.y + 50,
  );
  let x = target ? aim(target) : 640;
  if (threat) x = ship.x + (threat.x > ship.x ? -200 : 200);
  window.previousX = new Map(enemies.map((enemy) => [enemy, enemy.x]));
  input.left = x < ship.x - 9;
  input.right = x > ship.x + 9;
  if (frame % 9 === 0) input.fire = true;
}

await mkdir(out, { recursive: true });
const { page, close } = await openPage(root, 'index.html', useSteppedClock, Number(seed));
const first = Number(skip) * FPS;
const last = first + Number(seconds) * FPS;
for (let frame = 0; frame < last; frame++) {
  if (player === 'bot') await page.evaluate(steer, frame);
  await page.evaluate((ms) => window.tick(ms), 1000 / FPS);
  if (frame < first) continue;
  const name = `${String(frame - first).padStart(5, '0')}.jpg`;
  await page.screenshot({ path: path.join(out, name), type: 'jpeg', quality: 92 });
}
await close();
