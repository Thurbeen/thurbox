import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { parse } from 'node-html-parser';

const IMAGE_SIGNATURES = [
  ['GIF', [0x47, 0x49, 0x46, 0x38]],
  ['PNG', [0x89, 0x50, 0x4e, 0x47]],
  ['JPEG', [0xff, 0xd8, 0xff]],
];

const imageKind = (bytes) =>
  IMAGE_SIGNATURES.find(([, signature]) => signature.every((b, i) => bytes[i] === b))?.[0];

function galleryCards(html) {
  return parse(html)
    .querySelectorAll('[data-plugin]')
    .map((card) => ({
      name: card.querySelector('h2 a').textContent.trim(),
      official: card.getAttribute('data-badge') === 'official',
      media: card.querySelector('.plugin-preview img')?.getAttribute('src') ?? null,
    }));
}

async function mediaProblem(url, request) {
  let response;
  try {
    response = await request(url, { redirect: 'follow', signal: AbortSignal.timeout(30000) });
  } catch (error) {
    return `${url} could not be fetched: ${error.message}`;
  }
  if (!response.ok) return `${url} answers HTTP ${response.status}`;
  const bytes = new Uint8Array(await response.arrayBuffer());
  if (!imageKind(bytes)) return `${url} is not an image`;
  return null;
}

export async function brokenOfficialMedia(html, request = fetch) {
  const problems = [];
  for (const { name, media } of galleryCards(html).filter((card) => card.official)) {
    const problem = media ? await mediaProblem(media, request) : 'no preview';
    if (problem) problems.push(`${name}: ${problem}`);
  }
  return problems;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const page = process.argv[2] ?? '_site/mods.html';
  const problems = await brokenOfficialMedia(readFileSync(page, 'utf8'));
  if (problems.length) {
    console.error(problems.join('\n'));
    process.exit(1);
  }
  console.log(`Every official card in ${page} shows an image`);
}
