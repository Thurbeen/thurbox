import assert from 'node:assert/strict';
import { test } from 'node:test';
import { brokenOfficialMedia } from './check-gallery-media.mjs';

const GIF = [0x47, 0x49, 0x46, 0x38, 0x39, 0x61];
const PNG = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a];

const card = (name, badge, media) => `
  <article data-plugin data-badge="${badge}">
    <h2><a href="https://github.com/o/${name}">${name}</a></h2>
    ${media ? `<a class="plugin-preview"><img src="${media}" /></a>` : '<div class="plugin-preview">No preview yet</div>'}
  </article>`;

const page = (...cards) => `<main>${cards.join('')}</main>`;

function server(routes) {
  return async (url) => {
    const route = routes[url];
    if (route instanceof Error) throw route;
    const [status, bytes] = route ?? [404, []];
    return {
      ok: status >= 200 && status < 300,
      status,
      arrayBuffer: async () => new Uint8Array(bytes).buffer,
    };
  };
}

test('official cards whose preview loads as an image pass', async () => {
  const html = page(card('gif', 'official', 'https://x/a.gif'), card('png', 'official', 'https://x/b.png'));
  const request = server({ 'https://x/a.gif': [200, GIF], 'https://x/b.png': [200, PNG] });
  assert.deepEqual(await brokenOfficialMedia(html, request), []);
});

test('each broken official preview is named with its reason', async () => {
  const html = page(
    card('missing', 'official', null),
    card('gone', 'official', 'https://x/gone.gif'),
    card('html', 'official', 'https://x/page.gif'),
    card('down', 'official', 'https://x/down.gif'),
  );
  const request = server({
    'https://x/page.gif': [200, [...Buffer.from('<!DOCTYPE html>')]],
    'https://x/down.gif': new Error('connect ECONNREFUSED'),
  });
  assert.deepEqual(await brokenOfficialMedia(html, request), [
    'missing: no preview',
    'gone: https://x/gone.gif answers HTTP 404',
    'html: https://x/page.gif is not an image',
    'down: https://x/down.gif could not be fetched: connect ECONNREFUSED',
  ]);
});

test('community cards are not fetched or required to have a preview', async () => {
  const html = page(card('none', 'community', null), card('dead', 'community', 'https://x/dead.gif'));
  const request = async (url) => assert.fail(`fetched ${url}`);
  assert.deepEqual(await brokenOfficialMedia(html, request), []);
});
