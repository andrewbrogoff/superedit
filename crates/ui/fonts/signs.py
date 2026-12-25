"""Makes signs.ttf, the font for emoji on Linux, from Noto Emoji. src/font.rs says why it is needed.

    pip install fonttools
    python3 signs.py

It takes the regular weight, and gives the font a name of its own, because it is a changed copy. It also gets a letter "m" without a shape:
GPUI leaves out any font that has none. That letter is never seen, because the font is only asked for what the others lack.

The small squares are left to the fonts of the system. There they are mostly as wide as a letter of code, and here they are not.
"""

import hashlib
import io
import pathlib
import urllib.request

from fontTools.ttLib import TTFont
from fontTools.varLib.instancer import instantiateVariableFont

SOURCE = "https://raw.githubusercontent.com/google/fonts/b979dba422e445492b0eb9951ac52ee0b4d648c3/ofl/notoemoji/NotoEmoji%5Bwght%5D.ttf"
SHA256 = "de6c18832938afc99caf132b39d6a30a19bac7f2e812e28db2535b4608d27551"
NAME = "superedit signs"

original = urllib.request.urlopen(SOURCE).read()
assert hashlib.sha256(original).hexdigest() == SHA256, hashlib.sha256(original).hexdigest()
font = instantiateVariableFont(TTFont(io.BytesIO(original), recalcTimestamp=False), {"wght": 400})
for table in font["cmap"].tables:
    if table.isUnicode():
        table.cmap[ord("m")] = table.cmap[ord(" ")]
        for square in "▪▫◻◼":
            table.cmap.pop(ord(square), None)
for entry in font["name"].names:
    if entry.nameID in (1, 3, 4, 16):
        entry.string = NAME
    elif entry.nameID == 6:
        entry.string = NAME.replace(" ", "-")
font.save(pathlib.Path(__file__).with_name("signs.ttf"))
