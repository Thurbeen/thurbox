import { readFile } from 'node:fs/promises';
import http from 'node:http';
import path from 'node:path';
import { chromium } from 'playwright-core';

const TYPES = {
  '.html': 'text/html',
  '.js': 'text/javascript',
  '.css': 'text/css',
  '.svg': 'image/svg+xml',
  '.jpg': 'image/jpeg',
};

export async function openPage(root, start, beforeLoad, argument) {
  const server = http.createServer(async (request, response) => {
    try {
      const file = path.join(root, decodeURIComponent(request.url.split('?')[0]));
      if (path.relative(root, file).startsWith('..')) throw new Error(`outside ${root}: ${file}`);
      const body = await readFile(file);
      response.setHeader('content-type', TYPES[path.extname(file)] ?? 'application/octet-stream');
      response.end(body);
    } catch {
      response.statusCode = 404;
      response.end();
    }
  });
  await new Promise((ready) => server.listen(0, '127.0.0.1', ready));
  const browser = await chromium.launch({
    executablePath: process.env.CHROMIUM ?? '/usr/bin/chromium',
  });
  const page = await browser.newPage({ viewport: { width: 1920, height: 1080 } });
  page.on('pageerror', (error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
  if (beforeLoad) await page.addInitScript(beforeLoad, argument);
  await page.goto(`http://127.0.0.1:${server.address().port}/${start}`);
  const close = async () => {
    await browser.close();
    server.close();
  };
  return { page, close };
}
