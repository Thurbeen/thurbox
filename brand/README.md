# thurbox brand

The thurbox logo, in the forms the Thurbeen projects share. The rules for
using it are in the
[Thurbeen brand guide](https://github.com/Thurbeen/thurbeen.github.io/blob/main/brand/README.md).

| File | What it is |
|---|---|
| `mark-light.svg`, `mark-dark.svg` | The mark, still, for a light or a dark ground |
| `mark-animated-light.svg`, `mark-animated-dark.svg` | The mark, moving |
| `logo-light.svg`, `logo-dark.svg` | The mark with the name, still |
| `logo-animated-light.svg`, `logo-animated-dark.svg` | The mark with the name, moving |
| `mark-mono.svg` | The mark in one colour |
| `icon.svg`, `icon.png` | The mark on its plate, for a tab or a package; the PNG is 256×256 |

A moving file loops every 6 seconds and stays still for a reader who asks for
reduced motion. No file loads anything from outside itself.

The website serves these files from `assets/brand/`
(`eleventy.config.js`), and `scripts/ci/website.test.mjs` checks the set.

`website/assets/og-image.svg`, the card a link preview shows, holds a copy of
the dark mark and of the name; `scripts/dev/render-og-image.sh` draws
`og-image.png` from it. `website/assets/logo-mark.png` is a copy of `icon.png`
at the address that Chocolatey packages already published ask for.
