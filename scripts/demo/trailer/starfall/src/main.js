import { createState } from './state.js';
import { update } from './update.js';
import { render } from './render.js';
import { hudHtml } from './score.js';

const ctx = document.getElementById('screen').getContext('2d');
const hud = document.getElementById('hud');
const input = { left: false, right: false, fire: false };
const keys = { ArrowLeft: 'left', ArrowRight: 'right' };
addEventListener('keydown', (e) => {
  if (keys[e.key]) input[keys[e.key]] = true;
  if (e.key === ' ' && !e.repeat) input.fire = true;
});
addEventListener('keyup', (e) => {
  if (keys[e.key]) input[keys[e.key]] = false;
});

window.game = { state: createState(), input };
let last = performance.now();
function frame(now) {
  update(window.game.state, input, Math.min(0.05, (now - last) / 1000));
  input.fire = false;
  last = now;
  render(ctx, window.game.state);
  hud.innerHTML = hudHtml(window.game.state);
  requestAnimationFrame(frame);
}
requestAnimationFrame(frame);
