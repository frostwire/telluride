#!/usr/bin/env python3
"""Generates rs/tests/fixtures/download/sanitize.tsv from the real yt-dlp.

Each row is four JSON strings separated by tabs: title, id, ext, expected
filename as produced by `YoutubeDL.prepare_filename` with the options
telluride.py uses (restrictfilenames=True, trim_file_name=200). The Rust
tests replay the first three columns and compare with the fourth.

Run:  python3 -I rs/tools/gen_sanitize_corpus.py > rs/tests/fixtures/download/sanitize.tsv
Regenerate whenever yt-dlp's sanitize_filename changes (see PORTED.tsv).
"""
import json
import random
import unicodedata

import yt_dlp

TITLES = [
    "Plain Title", "  -hello: world?  ", "A/B\\C", "Ａｂｃ ① ™ …", "日本語のタイトル",
    "emoji 😀 test", "e\u0301 a\u0308", "a: b", "12:30:45 time", "...dots...",
    "", " ", "-_x", "-", "--", "_", "__", ".", "..", "...", "trailing dot.",
    "quote \"inside\" and 'single'", "pipe|star*lt<gt>", "tab\there\nnewline\r",
    "NUL\0byte", "DEL\x7fchar", "Café Münchën Æsop Œuvre Þor ß ÿ Ð", "ÀÁÂÃÄÅ àáâãäå",
    "(Official Video) [HD] {2024} #1 $5 &co; a,b ^c `d` !e",
    "Artist - Song: The Remix (feat. X) [Lyrics]", "::::", "a::b", "a:::b", "a : b",
    "1:2", "1:2:3:4", "x1:2y", "10:", ":10", "12:ab", "a:1:2", "1::2", "00:00:00",
    "ﬁne ﬂow ǆ ǅ Ǆ", "㎏ ㎝ ㍿ ㈱", "ｱｲｳ ｶﾞ", "한국어 제목", "Ελληνικά", "Русский язык",
    "العربية", "עברית", "हिन्दी", "ไทย", "zero\u200bwidth\u200djoiner", "\ufeffBOM",
    "soft\u00adhyphen", "nbsp\u00a0here", "em\u2003space", "line\u2028sep", "\u0085nel",
    "combining a\u0300\u0301\u0302 stack", "\u0301leading combining", "private\ue000use",
    "unassigned\u0378char", "nonchar\ufdd0\uffff\U0001fffe", "plane14\U000e0080\U000e0fff", "\U0001f600\U0001f601", "a\U0001f600b", "\U0001d400 math bold",
    "x" * 300, "x" * 199 + ".y", "title.with.dots", "a.b.c.d", "a. b", "a .b",
    "long " * 80, "ü" * 150, "日" * 250, "a_" * 120, "-" * 5 + "x", "- -", "_ _",
    "a" + "\0_" + "b", "tilde~ plus+ equals= at@ percent% pct%(title)s",
    "%(id)s", "../../etc/passwd", "C:\\Windows\\x", "https://example.com/a?b=c",
    "NA", "None", "null",
]
IDS = ["abc123", "dQw4w9WgXcQ", "-leading", "_lead", "id with space", "ünï", "1:2:3", "a/b", "", "x" * 50]
EXTS = ["mp4", "webm", "m4a", "mkv", "mp3", "f4v", "weird ext"]


def random_titles(n=400):
    rng = random.Random(0xF105)
    ranges = [(0x20, 0x7F), (0xA0, 0x24F), (0x300, 0x36F), (0x370, 0x58F), (0x600, 0x6FF),
              (0x900, 0xDFF), (0x1100, 0x11FF), (0x1E00, 0x1FFF), (0x2000, 0x2BFF),
              (0x3000, 0x33FF), (0x3400, 0x4DBF), (0xAC00, 0xD7A3), (0xE000, 0xF8FF),
              (0xFB00, 0xFFEF), (0x10000, 0x1FFFF), (0xE0000, 0xE007F)]
    out = []
    for _ in range(n):
        s = ""
        for _ in range(rng.randint(1, 40)):
            lo, hi = rng.choice(ranges)
            c = rng.randint(lo, hi)
            if 0xD800 <= c <= 0xDFFF:
                continue
            # Skip code points unassigned in this Python's Unicode version: the
            # Rust side normalizes with a newer Unicode, where some of them
            # are assigned. Permanent holes are covered by TITLES instead.
            if unicodedata.category(chr(c)) == "Cn":
                continue
            s += chr(c)
            if rng.random() < 0.15:
                s += rng.choice(" :-_.")
        out.append(s)
    return out


def main():
    ydl = yt_dlp.YoutubeDL({"restrictfilenames": True, "trim_file_name": 200, "quiet": True, "no_color": True})
    rows = []
    for t in TITLES + random_titles():
        rows.append((t, "abc123", "mp4"))
    for i in IDS:
        rows.append(("Title", i, "mp4"))
    for e in EXTS:
        rows.append(("Title", "abc123", e))
    for row in rows:
        title, vid, ext = row
        expected = ydl.prepare_filename({"id": vid, "title": title, "ext": ext})
        print("\t".join(json.dumps(x, ensure_ascii=True) for x in (title, vid, ext, expected)))


if __name__ == "__main__":
    main()
