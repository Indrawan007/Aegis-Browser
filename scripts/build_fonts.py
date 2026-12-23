#!/usr/bin/env python3
"""Rebuild the fonts bundled in crates/aegis-text/fonts.

Downloads the pinned upstream files from google/fonts, verifies their Git blob
hashes, and reduces them to the characters and tables the engine uses. Running
it again with the same fontTools version reproduces the committed files.

    pip install fonttools==4.69.1
    python3 scripts/build_fonts.py
"""

from __future__ import annotations

import hashlib
import io
import urllib.request
from collections.abc import Iterable
from pathlib import Path

from fontTools.subset import Options, Subsetter
from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

OUTPUT = Path(__file__).resolve().parent.parent / "crates/aegis-text/fonts"
BLOB_URL = "https://api.github.com/repos/google/fonts/git/blobs/{}"

# Output name -> (Git blob in google/fonts, weight to pin for variable fonts).
FONTS = {
    "Arimo-Regular": ("428b8cb4539e4910832f64384b53ae73de91e423", 400),
    "Arimo-Bold": ("428b8cb4539e4910832f64384b53ae73de91e423", 700),
    "Arimo-Italic": ("2d2519e651227ab7c6bb6c9d1722529291a1f626", 400),
    "Arimo-BoldItalic": ("2d2519e651227ab7c6bb6c9d1722529291a1f626", 700),
    "Tinos-Regular": ("893a1b525962984481aee5ce275516d384eb4865", None),
    "Tinos-Bold": ("887fc97a95d30a08190217b6075a5e0a0f92bec7", None),
    "Tinos-Italic": ("5aed4f3757537bf334ca89dd6893063a3ef9ecc9", None),
    "Tinos-BoldItalic": ("a9abd086816f68d6eb3672f1d0babd1db1807d4a", None),
    "Cousine-Regular": ("e01ff6f05338a180c65ebadb5617f732d941e961", None),
    "Cousine-Bold": ("966b5bdb8b94770baa7bb72ac269095946418f80", None),
    "Cousine-Italic": ("e40f400320afdf8ae0d34181e8ac5e98ca51fc14", None),
    "Cousine-BoldItalic": ("2c8731f8a5ab7aa32b966b162d8dc60993dca8e6", None),
}

# Scripts that render correctly without shaping.
RANGES = [
    (0x0020, 0x052F),  # Latin, IPA, combining marks, Greek, Cyrillic
    (0x1D00, 0x1DBF),  # phonetic extensions
    (0x1E00, 0x1FFF),  # Latin Extended Additional, Greek Extended
    (0x2000, 0x2BFF),  # punctuation, currency, arrows, math, symbols
    (0xFB00, 0xFB06),  # Latin ligatures
    (0xFFFD, 0xFFFD),  # replacement character
]

# Fonts for characters that the ones above lack. They exist in one weight only.
CJK_BLOB = "fb0637bafbcd804fe32152370a1225990745b4bc"  # Noto Sans SC
EMOJI_BLOB = "c2c26ab612a88a8610ff9cfbb89299bf2aea6c7a"  # Noto Emoji
ARABIC_BLOB = "f1d01edce4ebaedcbe9a06fc75fec07b304ec3df"  # Noto Sans Arabic

ARABIC_RANGES = [
    (0x0600, 0x06FF),  # Arabic, Persian, Urdu, and others
    (0x0750, 0x077F),  # letters of more languages
    (0x0870, 0x08FF),
    (0xFB50, 0xFDFF),  # presentation forms
    (0xFE70, 0xFEFC),
]

CJK_RANGES = [
    (0x2460, 0x24FF),  # enclosed alphanumerics
    (0x3000, 0x312F),  # punctuation, kana, bopomofo
    (0x31F0, 0x33FF),  # more kana, enclosed characters, units
    (0xFF01, 0xFFEE),  # half and full width forms
]
# Everyday characters: simplified Chinese, Japanese, and the first of the two
# levels of traditional Chinese.
CJK_CHARSETS = [
    ("gb2312", range(0xA1, 0xFF)),
    ("euc_jp", range(0xA1, 0xFF)),
    ("big5", range(0xA4, 0xC7)),
]


def expand(ranges: Iterable[tuple[int, int]]) -> set[int]:
    return {code for first, last in ranges for code in range(first, last + 1)}


def cjk_characters() -> set[int]:
    codes = expand(CJK_RANGES)
    for charset, leads in CJK_CHARSETS:
        for lead in leads:
            for trail in range(0x40, 0xFF):
                text = bytes([lead, trail]).decode(charset, errors="ignore")
                if len(text) == 1 and ord(text) >= 0x4E00:
                    codes.add(ord(text))
    return codes


def fetch(blob: str) -> bytes:
    request = urllib.request.Request(
        BLOB_URL.format(blob), headers={"Accept": "application/vnd.github.raw"}
    )
    with urllib.request.urlopen(request, timeout=60) as response:
        data = response.read()
    digest = hashlib.sha1(b"blob %d\0" % len(data) + data).hexdigest()
    if digest != blob:
        raise SystemExit(f"blob {blob} has unexpected hash {digest}")
    return data


def subset_options(*, shaped: bool) -> Options:
    options = Options()
    options.hinting = False
    options.layout_features = ["*"] if shaped else []
    options.drop_tables += ["STAT", "DSIG", "meta"]
    if not shaped:
        options.drop_tables += ["GSUB", "GPOS", "GDEF"]
    options.name_IDs = [0, 1, 2, 3, 4, 5, 6, 13, 14]
    options.notdef_outline = True
    options.recalc_timestamp = False
    return options


def main() -> None:
    common = expand(RANGES)
    fonts = {name: (*source, common) for name, source in FONTS.items()}
    fonts["NotoSansSC-Regular"] = (CJK_BLOB, 400, cjk_characters())
    # Skin tones are left out: without color they would only add a gray square.
    emoji = expand([(0x2000, 0x1F3FA), (0x1F400, 0x1FFFF)])
    fonts["NotoEmoji-Regular"] = (EMOJI_BLOB, 400, emoji)
    arabic = expand(ARABIC_RANGES)
    fonts["NotoSansArabic-Regular"] = (ARABIC_BLOB, 400, arabic)
    fonts["NotoSansArabic-Bold"] = (ARABIC_BLOB, 700, arabic)

    OUTPUT.mkdir(parents=True, exist_ok=True)
    for name, (blob, weight, unicodes) in fonts.items():
        font = TTFont(io.BytesIO(fetch(blob)), recalcTimestamp=False)
        if weight is not None:
            location = {axis.axisTag: axis.defaultValue for axis in font["fvar"].axes}
            instantiateVariableFont(font, location | {"wght": weight}, inplace=True)
        # Arabic letters change their shape within a word.
        subsetter = Subsetter(subset_options(shaped=unicodes is arabic))
        subsetter.populate(unicodes=unicodes)
        subsetter.subset(font)
        path = OUTPUT / f"{name}.ttf"
        font.save(path)
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        print(f"{digest}  {name}.ttf  {path.stat().st_size} bytes")


if __name__ == "__main__":
    main()
