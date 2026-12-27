import { WIDTH } from './state.js';
import { updateEnemies } from './enemies.js';
import { updateScore } from './score.js';

export function update(state, input, dt) {
  if (state.over) return;
  state.time += dt;
  state.events = [];
  const { ship } = state;
  if (input.left) ship.x -= 520 * dt;
  if (input.right) ship.x += 520 * dt;
  ship.x = Math.max(ship.r, Math.min(WIDTH - ship.r, ship.x));
  if (input.fire) state.shots.push({ x: ship.x, y: ship.y - 30, r: 5 });
  for (const shot of state.shots) shot.y -= 900 * dt;
  state.shots = state.shots.filter((shot) => shot.y > -20);
  updateEnemies(state, dt);
  updateScore(state, dt);
}
