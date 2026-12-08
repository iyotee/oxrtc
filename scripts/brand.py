"""Draw oxrtc's identity from its numbers: monogram, wordmark, banners, icons.

The shapes are the maintainer's identity sheet redrawn as vectors. Captions use outlines of Inter
Medium kept in brand_type.json, so that an image reads the same on a machine without the font.
docs/BRAND.md says what each file is for.

    python scripts/brand.py            write the files
    python scripts/brand.py --check    exit 1 when a file on disk differs
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TYPE = json.loads((ROOT / "scripts" / "brand_type.json").read_text(encoding="utf-8"))

NIGHT = "#0b0f14"
WHITE = "#ffffff"
CYAN = "#00d4ff"
ORANGE = "#ff6b35"
MERGE = "#4d7e99"  # where the cyan arm passes behind the routed stream

DARK = {"ground": NIGHT, "strip": "#10161d", "ink": WHITE, "soft": "#8d9aa8", "line": "#1d2833"}
LIGHT = {"ground": WHITE, "strip": "#f3f6f9", "ink": NIGHT, "soft": "#52606f", "line": "#e2e8ef"}


def num(value: float) -> str:
    text = f"{value:.3f}".rstrip("0").rstrip(".")
    return "0" if text in ("", "-0") else text


def place(body: str, x: float, y: float, scale: float = 1.0) -> str:
    return f'<g transform="translate({num(x)} {num(y)}) scale({num(scale)})">{body}</g>'


# --- the monogram: the O routes its streams into the X ------------------------------------------

MONO_W, MONO_H = 945, 445  # drawn from (45, 43)


def monogram(cyan: str = CYAN, orange: str = ORANGE, merge: str = MERGE) -> str:
    """The coloured monogram, its top left corner at (0, 0)."""
    body = (
        f'<path d="M625 212H748L793 266L745 320H620L665 266Z" fill="{merge}"/>'
        f'<path d="M475 43H600L742 212H625Z" fill="{cyan}"/>'
        f'<path d="M475 488H600L742 320H620ZM860 43H990L820 238L757 163ZM757 365L820 292L990 488H862Z" '
        f'fill="{orange}"/>'
        f'<path fill-rule="evenodd" fill="{cyan}" d="'
        "M170 43H370C410 43 440 58 462 85L590 236C600 248 612 252 628 252H718V222L778 266L718 310V280"
        "H628C612 280 600 284 590 296L462 447C440 474 410 488 370 488H170C100 488 45 433 45 363V168"
        "C45 98 100 43 170 43Z"
        "M187 132C165 132 147 150 147 172V360C147 382 165 400 187 400H350C372 400 390 382 390 360V172"
        "C390 150 372 132 350 132Z"
        'M489 171L571 266L489 361Z"/>'
    )
    return place(body, -45, -43)


SOLID_W, SOLID_H = 1090, 524  # drawn from (55, 62)


def monogram_solid(ink: str) -> str:
    """The one-colour monogram, with cut corners, for print, etching and single-ink uses."""
    body = (
        f'<path fill-rule="evenodd" fill="{ink}" d="'
        "M190 62H440Q458 62 470 76L677 324L470 572Q458 586 440 586H190Q170 586 156 573L68 487"
        "Q55 474 55 455V193Q55 174 68 161L156 75Q170 62 190 62Z"
        "M222 178H408Q420 178 429 187L450 207Q459 216 459 229V420Q459 433 450 442L429 462"
        "Q420 470 408 470H222Q210 470 201 462L181 442Q172 433 172 420V229Q172 216 181 207L201 187"
        "Q210 178 222 178Z"
        'M538 62H702L1145 586H980L842 422L702 586H538L758 325Z M980 62H1145L962 277L881 180Z"/>'
    )
    return place(body, -55, -62)


# --- the wordmark ------------------------------------------------------------------------------

WORD_W, WORD_H = 1163, 221  # drawn from (32, 22)

LETTERS = (
    # O
    "M95 22H190C227 22 253 48 253 85V180C253 217 227 243 190 243H95C58 243 32 217 32 180V85"
    "C32 48 58 22 95 22ZM108 67C91 67 80 78 80 95V170C80 187 91 198 108 198H176C193 198 204 187 204 170"
    "V95C204 78 193 67 176 67Z"
    # X: one arm runs through, the other is cut where it crosses
    "M265 243L447 22H505L325 243ZM265 22H322L372 81L343 117ZM415 133L505 243H446L385 169Z"
    # R
    "M530 22H685C718 22 737 42 737 75V108C737 138 722 156 692 161L745 243H687L637 163H580V243H530Z"
    "M580 67V118H670C682 118 688 111 688 100V85C688 73 682 67 670 67Z"
    # T
    "M756 22H963V67H885V243H835V67H756Z"
    # C
    "M1195 98V85C1195 48 1169 22 1132 22H1045C1008 22 982 48 982 85V180C982 217 1008 243 1045 243"
    "H1132C1169 243 1195 217 1195 180V165H1145V172C1145 188 1134 198 1117 198H1058C1041 198 1030 188"
    " 1030 172V93C1030 77 1041 67 1058 67H1117C1134 67 1145 77 1145 93V98Z"
)


def wordmark(ink: str) -> str:
    return place(f'<path fill-rule="evenodd" fill="{ink}" d="{LETTERS}"/>', -32, -22)


LOCK_SCALE = WORD_H / MONO_H  # the monogram stands as tall as the word
LOCK_GAP = 105
LOCK_W = MONO_W * LOCK_SCALE + LOCK_GAP + WORD_W
LOCK_H = WORD_H


def lockup(ink: str) -> str:
    return place(monogram(), 0, 0, LOCK_SCALE) + place(wordmark(ink), MONO_W * LOCK_SCALE + LOCK_GAP, 0)


# --- captions ----------------------------------------------------------------------------------


def caption_width(words: str, size: float, tracking: float) -> float:
    scale = size / TYPE["cap"]
    advance = sum(TYPE["glyphs"][c]["advance"] for c in words) * scale
    return advance + tracking * size * (len(words) - 1)


def caption(words: str, x: float, y: float, size: float, colour: str, tracking: float = 0.14) -> str:
    """Capitals `size` high on the baseline y, from x."""
    scale = size / TYPE["cap"]
    parts, at = [], x
    for char in words:
        glyph = TYPE["glyphs"][char]
        if glyph["d"]:
            parts.append(
                f'<path transform="translate({num(at)} {num(y)}) scale({num(scale)} {num(-scale)})" '
                f'd="{glyph["d"]}"/>'
            )
        at += glyph["advance"] * scale + tracking * size
    return f'<g fill="{colour}">{"".join(parts)}</g>'


# --- the sheet: a drawing board with its construction lines ------------------------------------

TAGLINE = "REAL-TIME INFRASTRUCTURE • OPEN SOURCE HIGH-PERFORMANCE ROUTING"
FOOTER = "OPEN SOURCE REAL-TIME STREAMING"


def cross(x: float, y: float) -> str:
    return f"M{num(x - 9)} {num(y)}H{num(x + 9)}M{num(x)} {num(y - 9)}V{num(y + 9)}"


def sheet(width: int, height: int, theme: dict[str, str], radius: int = 16) -> str:
    strip = 58
    board = height - strip
    cap = 92
    scale = cap / LOCK_H
    lock_w = LOCK_W * scale
    left = (width - lock_w) / 2
    right = left + lock_w
    top = (board - (cap + 58)) / 2
    bottom = top + cap
    mono_right = left + MONO_W * LOCK_SCALE * scale
    word_left = mono_right + LOCK_GAP * scale

    guides = [f"M0 {num(y)}H{width}" for y in (top - 20, top, bottom, bottom + 20)]
    guides += [f"M{num(x)} 0V{board}" for x in (left, mono_right, word_left, right)]
    slope = 1.18  # the X's arms carried beyond the letter
    for x0 in (left + 515 * LOCK_SCALE * scale, left + 705 * LOCK_SCALE * scale):
        guides.append(f"M{num(x0 - 30 / slope)} {num(top - 30)}L{num(x0 + (cap + 30) / slope)} {num(bottom + 30)}")
        guides.append(f"M{num(x0 - 30 / slope)} {num(bottom + 30)}L{num(x0 + (cap + 30) / slope)} {num(top - 30)}")
    corners = (
        f"M24 44V24H44M{width - 44} 24H{width - 24}V44"
        f"M24 {board - 44}V{board - 24}H44M{width - 44} {board - 24}H{width - 24}V{board - 44}"
    )
    crosses = "".join(
        cross(x, y) for x in (left - 34, right + 34) for y in (top - 20, bottom + 20)
    )

    tag_size = 13.5
    tracking = 0.1
    tag_x = (width - caption_width(TAGLINE, tag_size, tracking)) / 2

    swatches = "".join(
        f'<rect x="{width - 140 + i * 28}" y="{board + 20}" width="19" height="19" rx="4" fill="{c}" '
        f'stroke="{theme["soft"]}" stroke-opacity=".5"/>'
        for i, c in enumerate((NIGHT, WHITE, CYAN, ORANGE))
    )
    return (
        f'<clipPath id="card"><rect width="{width}" height="{height}" rx="{radius}"/></clipPath>'
        f'<g clip-path="url(#card)">'
        f'<rect width="{width}" height="{height}" fill="{theme["ground"]}"/>'
        f'<path d="{"".join(guides)}" fill="none" stroke="{theme["line"]}" stroke-width="1"/>'
        f'<path d="{crosses}{corners}" fill="none" stroke="{theme["soft"]}" stroke-opacity=".45"/>'
        f'<rect y="{board}" width="{width}" height="{strip}" fill="{theme["strip"]}"/>'
        f'<path d="M0 {board}H{width}" stroke="{theme["line"]}"/>'
        + place(lockup(theme["ink"]), left, top, scale)
        + caption(TAGLINE, tag_x, bottom + 53, tag_size, theme["soft"], tracking)
        + caption(FOOTER, 40, board + 34, 9.5, theme["soft"], 0.16)
        + swatches
        + "</g>"
    )


# --- files -------------------------------------------------------------------------------------


def svg(width: float, height: float, body: str, view: str = "", label: str = "oxrtc") -> str:
    view = view or f"0 0 {num(width)} {num(height)}"
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{num(width)}" height="{num(height)}" '
        f'viewBox="{view}" role="img" aria-label="{label}">{body}</svg>\n'
    )


def tile(size: int, radius: int, share: float) -> str:
    """The monogram on a night square, `share` of the square's width."""
    scale = size * share / MONO_W
    return (
        f'<rect width="{size}" height="{size}" rx="{radius}" fill="{NIGHT}"/>'
        + place(monogram(), (size - MONO_W * scale) / 2, (size - MONO_H * scale) / 2, scale)
    )


def avatar() -> str:
    """The square with the name's tab, for a profile picture."""
    scale = 360 / MONO_W
    word = 150 / WORD_W
    return svg(
        512,
        512,
        f'<rect width="512" height="512" fill="{NIGHT}"/>'
        + place(monogram(), (512 - MONO_W * scale) / 2, 150, scale)
        + '<rect x="156" y="364" width="200" height="62" rx="12" fill="#2a333d"/>'
        + place(wordmark(WHITE), 181, 381, word),
    )


def logo(ink: str, height: int = 74) -> str:
    return svg(round(height * LOCK_W / LOCK_H), height, lockup(ink), f"0 0 {num(LOCK_W)} {LOCK_H}")


def files() -> dict[str, str]:
    return {
        "docs/brand/logo-on-light.svg": logo(NIGHT),
        "docs/brand/logo-on-dark.svg": logo(WHITE),
        "docs/brand/wordmark-black.svg": svg(388, 74, wordmark(NIGHT), f"0 0 {WORD_W} {WORD_H}"),
        "docs/brand/wordmark-white.svg": svg(388, 74, wordmark(WHITE), f"0 0 {WORD_W} {WORD_H}"),
        "docs/brand/monogram.svg": svg(315, 148, monogram(), f"0 0 {MONO_W} {MONO_H}"),
        "docs/brand/monogram-black.svg": svg(312, 150, monogram_solid(NIGHT), f"0 0 {SOLID_W} {SOLID_H}"),
        "docs/brand/monogram-white.svg": svg(312, 150, monogram_solid(WHITE), f"0 0 {SOLID_W} {SOLID_H}"),
        "docs/brand/app-icon.svg": svg(512, 512, tile(512, 112, 0.74)),
        "docs/brand/avatar.svg": avatar(),
        "docs/brand/banner-dark.svg": svg(1280, 380, sheet(1280, 380, DARK), label="oxrtc: real-time infrastructure"),
        "docs/brand/banner-light.svg": svg(1280, 380, sheet(1280, 380, LIGHT), label="oxrtc: real-time infrastructure"),
        "docs/brand/social-preview.svg": svg(1280, 640, sheet(1280, 640, DARK, radius=0), label="oxrtc: real-time infrastructure"),
        "crates/api/src/web/icon.svg": svg(64, 64, tile(64, 13, 0.84)),
        "crates/api/src/web/logo-light.svg": logo(NIGHT, 18),
        "crates/api/src/web/logo-dark.svg": logo(WHITE, 18),
    }


def stale() -> list[str]:
    out = []
    for name, content in files().items():
        path = ROOT / name
        if not path.is_file() or path.read_bytes().replace(b"\r\n", b"\n") != content.encode("utf-8"):
            out.append(name)
    return out


def main(argv: list[str]) -> int:
    if "--check" in argv:
        differing = stale()
        for name in differing:
            print(f"differs from scripts/brand.py: {name}")
        return 1 if differing else 0
    for name, content in files().items():
        path = ROOT / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(content.encode("utf-8"))
        print(name, len(content))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
