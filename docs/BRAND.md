# oxrtc's identity

The monogram is an O that routes its streams into an X. The name is set in capitals as the wordmark,
and in lower case (`oxrtc`) in running text, commands and file names.

<p align="center">
  <img src="brand/monogram.svg" alt="The OX monogram: a cyan O whose branches join in an arrow crossing a cyan and orange X" width="315">
</p>

## Files

| File | Use |
|---|---|
| [`brand/banner-dark.svg`](brand/banner-dark.svg), [`brand/banner-light.svg`](brand/banner-light.svg) | Head of the README, by the reader's theme |
| [`brand/logo-on-dark.svg`](brand/logo-on-dark.svg), [`brand/logo-on-light.svg`](brand/logo-on-light.svg) | Monogram and wordmark on one line |
| [`brand/wordmark-white.svg`](brand/wordmark-white.svg), [`brand/wordmark-black.svg`](brand/wordmark-black.svg) | The name alone, one colour |
| [`brand/monogram.svg`](brand/monogram.svg) | The monogram in colour, on light or dark |
| [`brand/monogram-white.svg`](brand/monogram-white.svg), [`brand/monogram-black.svg`](brand/monogram-black.svg) | One ink: print, etching, embroidery. Its corners are cut, not round |
| [`brand/app-icon.svg`](brand/app-icon.svg) | Application and container registry icon |
| [`brand/avatar.svg`](brand/avatar.svg) | Profile picture, with the name's tab |
| [`brand/social-preview.svg`](brand/social-preview.svg) | Link preview, 1280 x 640 |
| `crates/api/src/web/icon.svg`, `logo-light.svg`, `logo-dark.svg` | The web interface's favicon and header |

## Colours

| Name | Value | Use |
|---|---|---|
| Night | `#0b0f14` | Dark ground, ink on light |
| White | `#ffffff` | Light ground, ink on dark |
| Cyan | `#00d4ff` | The O and what flows from it; links and actions on dark |
| Orange | `#ff6b35` | The X. A mark, not a state: warnings and errors have their own colours |
| Deep cyan | `#00708a` | Links and actions on light, where `#00d4ff` cannot be read as text |

## Rules

- Keep a clear space around the logo of at least half its height.
- Below 16 pixels of height, use the monogram without the wordmark.
- Do not recolour, outline, slant or stretch the monogram. When one ink is all there is, use the
  one-ink monogram.
- On a photograph or a busy ground, put the logo on a night or white plate.

## Changing a file

Every file above is drawn by [`scripts/brand.py`](../scripts/brand.py): change the script, run
`python scripts/brand.py`, and commit both. A test fails when a file and the script disagree.

The small captions are outlines of Inter Medium, copied into `scripts/brand_type.json` so that the
pictures read the same everywhere. Inter is under the SIL Open Font License
([`scripts/brand_type.OFL.txt`](../scripts/brand_type.OFL.txt)).
