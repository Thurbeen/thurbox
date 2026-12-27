import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { openPage } from './browser.mjs';

const FPS = 60;
const [work, part, parts] = [process.argv[2], Number(process.argv[3]), Number(process.argv[4])];
const { page, close } = await openPage(work, 'stage.html');
const seconds = await page.evaluate(async () => {
  await document.fonts.load('800 20px "JetBrains Mono"');
  await window.setup();
  return window.total;
});
const frames = Math.round(seconds * FPS);
const encoder = spawn(
  'ffmpeg',
  [
    ...`-v error -y -f image2pipe -framerate ${FPS} -c:v mjpeg -i -`.split(' '),
    ...'-c:v libx264 -threads 2 -preset veryfast -crf 12 -pix_fmt yuv420p'.split(' '),
    `${work}/part${part}.mp4`,
  ],
  { stdio: ['pipe', 'inherit', 'inherit'] },
);
const encoded = once(encoder, 'close');
for (
  let frame = Math.round((frames * part) / parts);
  frame < Math.round((frames * (part + 1)) / parts);
  frame++
) {
  await page.evaluate((time) => window.at(time), frame / FPS);
  const picture = await page.screenshot({ type: 'jpeg', quality: 95 });
  if (!encoder.stdin.write(picture)) await once(encoder.stdin, 'drain');
}
encoder.stdin.end();
const [status] = await encoded;
if (status) process.exitCode = status;
await close();
