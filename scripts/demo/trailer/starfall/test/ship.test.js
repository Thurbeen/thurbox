import test from 'node:test';
import assert from 'node:assert/strict';
import { createState } from '../src/state.js';
import { update } from '../src/update.js';

test('the ship moves right', () => {
  const state = createState();
  const x = state.ship.x;
  update(state, { right: true }, 0.1);
  assert.ok(state.ship.x > x);
});
