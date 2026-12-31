import assert from 'node:assert/strict';
import { existsSync, readFileSync, statSync } from 'node:fs';
import { createServer } from 'node:http';
import { extname, join, normalize } from 'node:path';
import { after, before, test } from 'node:test';
import { chromium } from 'playwright-core';

const SITE = '_site';
const PAGES = ['mods.html', 'fleet-plugins.html'];
const COLUMNS = { 1440: 3, 1024: 2, 800: 2, 390: 1 };
const TALL_IMAGE = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAAICAIAAAC6UV0yAAAAEElEQVR4nGNgYGD4z4ARAANHAQEx3iOYAAAAAElFTkSuQmCC',
  'base64',
);
const TYPES = { '.html': 'text/html', '.css': 'text/css', '.js': 'text/javascript', '.svg': 'image/svg+xml' };

const BROWSERS = [
  process.env.CHROME_BIN,
  '/usr/bin/google-chrome',
  '/usr/bin/chromium',
  '/usr/bin/chromium-browser',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
].filter(Boolean);
const executablePath = BROWSERS.find((path) => existsSync(path));
const skip = !executablePath && !process.env.CI && 'no Chrome or Chromium found; set CHROME_BIN';

let server;
let origin;
let browser;

before(async () => {
  if (skip) return;
  assert.ok(executablePath, `no Chrome or Chromium found; set CHROME_BIN (looked in ${BROWSERS.join(', ')})`);
  server = createServer((req, res) => {
    const path = normalize(decodeURIComponent(new URL(req.url, 'http://x').pathname));
    const file = join(SITE, path.endsWith('/') ? `${path}index.html` : path);
    if (!existsSync(file) || !statSync(file).isFile()) return res.writeHead(404).end();
    res.writeHead(200, { 'content-type': TYPES[extname(file)] ?? 'application/octet-stream' });
    res.end(readFileSync(file));
  });
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  origin = `http://127.0.0.1:${server.address().port}`;
  browser = await chromium.launch({ executablePath });
});

after(async () => {
  await browser?.close();
  server?.closeAllConnections();
  server?.close();
});

async function open(path, width, media) {
  const page = await browser.newPage({ viewport: { width, height: 900 } });
  await page.route(
    (url) => url.origin !== origin,
    (route) =>
      media === 'tall' && route.request().resourceType() === 'image'
        ? route.fulfill({ contentType: 'image/png', body: TALL_IMAGE })
        : route.abort(),
  );
  await page.goto(`${origin}/${path}`, { waitUntil: 'load' });
  await page.evaluate(addEdgeCases);
  await page.evaluate(() => [...document.images].forEach((img) => (img.loading = 'eager')));
  await page.waitForFunction(() => [...document.images].every((img) => img.complete));
  return page;
}

function addEdgeCases() {
  const grid = document.getElementById('plugin-grid');
  const model = grid.querySelector('[data-plugin]');
  const long = model.cloneNode(true);
  long.querySelector('h2 a').textContent = 'thurbox-a-mod-with-an-exceptionally-long-repository-name-that-keeps-going';
  long.querySelector('.plugin-owner a').textContent = 'an-organization-with-a-very-long-name-indeed';
  long.querySelector('.plugin-desc').textContent = 'A very long description that goes on. '.repeat(30);
  const topics = long.querySelector('.plugin-topics') ?? document.createElement('ul');
  topics.className = 'plugin-topics';
  long.querySelector('.plugin-card-foot').before(topics);
  topics.innerHTML = Array.from({ length: 14 }, (_, i) => `<li><a href="#">topic-number-${i}</a></li>`).join('');
  const notes = long.querySelector('.plugin-notes') ?? document.createElement('p');
  notes.className = 'plugin-notes';
  notes.textContent = 'Needs extra setup before it works. '.repeat(20);
  long.querySelector('.plugin-install').append(notes);
  const short = model.cloneNode(true);
  short.querySelector('h2 a').textContent = 'x';
  short.querySelector('.plugin-desc').textContent = 'Short.';
  short.querySelectorAll('.plugin-topics, .plugin-notes, .plugin-meta > div:not(:first-child)').forEach((n) => n.remove());
  const bare = short.cloneNode(true);
  bare.querySelector('.plugin-desc').textContent = '';
  bare.querySelector('.plugin-preview').outerHTML =
    '<div class="plugin-preview"><div class="plugin-preview-placeholder"><span aria-hidden="true">&gt;_</span>No preview yet<br /><a href="#">Explore the README</a></div></div>';
  grid.prepend(long, short, bare);
}

function measure(page) {
  return page.evaluate(() =>
    [...document.querySelectorAll('#plugin-grid [data-plugin]:not([hidden])')].map((card) => {
      const box = (el) => {
        const r = el.getBoundingClientRect();
        return { top: Math.round(r.top + scrollY), left: Math.round(r.left), width: Math.round(r.width), height: Math.round(r.height), bottom: Math.round(r.bottom + scrollY) };
      };
      return {
        name: card.querySelector('h2').textContent,
        card: box(card),
        preview: box(card.querySelector('.plugin-preview')),
        footer: box(card.querySelector('.plugin-card-foot')),
        overflows: card.scrollWidth > card.clientWidth,
        badgeClipped:
          card.querySelector('.plugin-badge').getBoundingClientRect().right >
          card.querySelector('.plugin-owner').getBoundingClientRect().right,
      };
    }),
  );
}

function rows(cards) {
  const byTop = new Map();
  for (const card of cards) byTop.set(card.card.top, [...(byTop.get(card.card.top) ?? []), card]);
  return [...byTop.values()];
}

test('the header writes thurbox as one word, to the eye, the clipboard and a screen reader', { skip }, async () => {
  for (const width of [1280, 390]) {
    for (const path of ['index.html', 'docs/architecture.html']) {
      const page = await browser.newPage({ viewport: { width, height: 900 } });
      await page.route((url) => url.origin !== origin, (route) => route.abort());
      await page.goto(`${origin}/${path}`, { waitUntil: 'load' });
      const brand = page.locator('.nav-brand');
      const { gap, copied } = await brand.evaluate((link) => {
        const texts = document.createTreeWalker(link, NodeFilter.SHOW_TEXT);
        const [thur, box] = [texts.nextNode(), texts.nextNode()].map((node) => {
          const range = document.createRange();
          range.selectNodeContents(node);
          return range.getBoundingClientRect();
        });
        return { gap: box.left - thur.right, copied: link.innerText };
      });
      assert.ok(Math.abs(gap) < 1, `${path} at ${width}px: ${gap}px between "thur" and "box"`);
      assert.equal(copied.toLowerCase(), 'thurbox', `${path} at ${width}px: copied text`);
      assert.match(await brand.ariaSnapshot(), /link "thurbox"/i, `${path} at ${width}px: accessible name`);
      await page.close();
    }
  }
});

for (const path of PAGES) {
  for (const [width, columns] of Object.entries(COLUMNS).map(([w, c]) => [Number(w), c])) {
    test(`${path} at ${width}px: every card in a row has one size, media one frame, the footer one line`, { skip }, async () => {
      const page = await open(path, width, 'missing');
      const cards = await measure(page);
      await page.close();
      assert.ok(cards.length >= 4, 'the page lists cards plus the long, short and bare edge cases');
      const grid = rows(cards);
      for (const row of grid.slice(0, -1)) assert.equal(row.length, columns, `every full row has ${columns} columns`);
      assert.ok(grid.at(-1).length <= columns, 'the last row has no extra column');
      for (const row of grid) {
        const [first] = row;
        for (const card of row) {
          const at = `${card.name} beside ${first.name}`;
          assert.equal(card.card.height, first.card.height, `card height: ${at}`);
          assert.equal(card.card.width, first.card.width, `card width: ${at}`);
          assert.equal(card.preview.top, first.preview.top, `media top: ${at}`);
          assert.equal(card.footer.bottom, first.footer.bottom, `footer bottom: ${at}`);
        }
      }
      for (const card of cards) {
        assert.equal(card.preview.height, cards[0].preview.height, `media frame height: ${card.name}`);
        assert.ok(!card.overflows, `${card.name} overflows its card`);
        assert.ok(!card.badgeClipped, `${card.name}: the maintainer badge is cut off`);
        assert.equal(card.card.bottom - card.footer.bottom, cards[0].card.bottom - cards[0].footer.bottom, `${card.name}: footer sits at the card's bottom`);
      }
    });
  }

  test(`${path}: cards do not move when media loads`, { skip }, async () => {
    for (const width of [1440, 390]) {
      const missing = await open(path, width, 'missing');
      const tall = await open(path, width, 'tall');
      const [a, b] = [await measure(missing), await measure(tall)];
      await Promise.all([missing.close(), tall.close()]);
      assert.deepEqual(
        b.map((c) => [c.name, c.card]),
        a.map((c) => [c.name, c.card]),
        `${width}px: a loaded image changes no card's box`,
      );
    }
  });
}

async function firstFilmOn(path) {
  const page = await browser.newPage({ viewport: { width: 1280, height: 900 } });
  await page.route(
    (url) => url.origin !== origin,
    (route) => route.abort(),
  );
  await page.addInitScript(() => {
    HTMLMediaElement.prototype.play = function () {
      this.dataset.started = 'by the page';
      return Promise.resolve();
    };
  });
  await page.goto(`${origin}/${path}`, { waitUntil: 'load' });
  const film = page.locator('video').first();
  await film.scrollIntoViewIfNeeded();
  return film;
}

test('a film marked autoplay starts when it comes into view', { skip }, async () => {
  const trailer = await firstFilmOn('index.html');
  await trailer.and(trailer.page().locator('[data-started]')).waitFor();
  await trailer.page().close();
});

test('a film without autoplay shows its poster and waits for its reader', { skip }, async () => {
  const film = await firstFilmOn('docs/recipes.html');
  await film.and(film.page().locator('[poster]')).waitFor();
  await film.page().waitForTimeout(500);
  assert.equal(await film.getAttribute('data-started'), null);
  await film.page().close();
});
