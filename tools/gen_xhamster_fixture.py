#!/usr/bin/env python3
"""Regenerates tests/fixtures/sites/xhamster/ from yt-dlp's own deciphering code.

xHamster hides its stream URLs: the bytes of the URL (plus one check byte) are
XORed with a seeded stream (yt-dlp's `_ByteGenerator`, algorithms 0-5), the
4-byte seed tail is appended, and the result is written in base64 with the
site's own alphabet (`XHamsterIE._TABLE`). The seed is the tail XOR `_KEY`; the
algorithm is picked from it through `_ORDER`. Recorded pages would carry the
recorder's IP inside the ciphertext, so the fixture is synthetic: made-up URLs
are *encrypted* with yt-dlp's real generator and constants, every ciphertext is
checked to decipher back through yt-dlp's real `_decipher_format_url`, and the
Rust decipherer must give them back too. Each algorithm is used at least once.

Usage: gen_xhamster_fixture.py /path/to/yt-dlp-clone
"""
import json
import sys
from pathlib import Path

sys.path.insert(0, sys.argv[1])
from yt_dlp.extractor.xhamster import XHamsterIE, _ByteGenerator, _math_imul  # noqa: E402

OUT = Path(__file__).resolve().parent.parent / "tests/fixtures/sites/xhamster"
TABLE, KEY, ORDER = XHamsterIE._TABLE, XHamsterIE._KEY, XHamsterIE._ORDER
IE = XHamsterIE()
IE.report_warning = lambda *args, **kwargs: None  # no downloader attached


def algo_of(tail: int) -> int:
    return ORDER[(_math_imul(tail ^ KEY, 0xE8980BA3) >> 16) % 6]


def b64(data: bytes) -> str:
    """The inverse of yt-dlp's decoding: 3 bytes -> 4 symbols, k trailing bytes -> k + 1."""
    out = []
    for i in range(0, len(data), 3):
        chunk = data[i:i + 3]
        n = int.from_bytes(chunk.ljust(3, b"\0"), "big")
        sym = "".join(TABLE[(n >> s) & 63] for s in (18, 12, 6, 0))
        out.append(sym[:len(chunk) + 1])
    return "".join(out)


def encrypt(plain: str, algo: int, start: int, check: bool = True) -> str:
    """Ciphertext of `plain` with the first seed tail >= `start` that selects `algo`."""
    tail = start
    while algo_of(tail) != algo:
        tail += 1
    seed = tail ^ KEY
    gen = _ByteGenerator(algo, seed + KEY)
    body = bytes(b ^ next(gen) for b in plain.encode() + b"!")  # the check byte is dropped
    enc = b64(body + tail.to_bytes(4, "little"))
    if check:
        got = IE._decipher_format_url(enc, "fixture")
        assert got == plain, (plain, algo, got)
    return enc


def main() -> None:
    cases = {}  # plaintext URLs by name, for the test's expectations
    cases["hls_url"] = "https://hls.cdn.example.test/v/1/master.m3u8?token=a1"
    cases["hls_fallback"] = "https://fb.cdn.example.test/media=hls4/multi=256x144:144p,426x240:240p/token=b2/master.m3u8"
    cases["h264_720"] = "https://mp4.cdn.example.test/key=k720,end=1999999999/data=203.0.113.7/720p.h264.mp4"
    cases["h264_720_fallback"] = "https://mp4b.cdn.example.test/key=k720b/data=203.0.113.7/720p.h264.mp4"
    cases["h264_480"] = "https://mp4.cdn.example.test/key=k480/480p.h264.mp4"
    cases["av1_1080"] = "https://mp4.cdn.example.test/key=k1080/1080p.av1.mp4"
    cases["h264_360"] = "https://mp4.cdn.example.test/key=k360/360p.mp4"
    cases["h264_240_m3u8"] = "https://hls.cdn.example.test/v/1/240p.m3u8"
    cases["h264_144"] = "https://mp4.cdn.example.test/key=k144/144p.mp4"
    plan = {  # name -> (algorithm, first seed tail to try)
        "hls_url": (0, 7),
        "hls_fallback": (1, 31337),
        "h264_720": (2, 1234567),
        "h264_720_fallback": (3, 987654321),
        "h264_480": (4, 2000000000),
        "av1_1080": (5, 42),
        "h264_360": (0, 1999999999),
        "h264_240_m3u8": (1, 77),
        "h264_144": (2, 5),
    }
    enc = {k: encrypt(cases[k], *plan[k]) for k in plan}
    assert {a for a, _ in plan.values()} == set(range(6))
    # Deciphers to text that is not a URL: skipped by yt-dlp and by us.
    not_a_url = encrypt("not a url at all", 3, 99, check=False)
    assert IE._decipher_format_url(not_a_url, "fixture") is None
    initials = {
        "videoModel": {
            "id": 1234567,
            "title": "Synthetic xHamster test video",
            "description": "A test description",
            "created": 1562181903,
            "duration": 46,
            "views": 18070,
            "thumbURL": "https://thumb.cdn.example.test/1280x720.jpg",
            "author": {"name": "tester", "pageURL": "https://xhamster.com/users/tester"},
            "categories": [{"name": "Test"}, {"name": "Other"}],
            "sources": {
                "mp4": {"480p": "https://old.cdn.example.test/480.mp4", "bad": "not a url"},
                "download": {"480p": {"size": 123456}},
            },
        },
        "xplayerSettings": {
            "sources": {
                "hls": {"url": enc["hls_url"], "fallback": enc["hls_fallback"]},
                "standard": {
                    "h264": [
                        {"url": enc["h264_720"], "fallback": enc["h264_720_fallback"], "quality": "720p", "label": "720p"},
                        {"url": enc["h264_480"], "fallback": "076a", "quality": "480p"},
                        {"url": enc["h264_360"], "fallback": "zz.not!table", "label": "360p"},
                        {"url": enc["h264_240_m3u8"], "quality": "240p"},
                        {"url": enc["h264_144"], "quality": 144},
                    ],
                    "av1": [{"url": enc["av1_1080"], "quality": "1080p"}],
                    "weird": [{"url": not_a_url, "quality": "99p"}],
                },
            }
        },
    }
    OUT.mkdir(parents=True, exist_ok=True)
    page = (
        "<html><head><title>Synthetic</title></head><body>\n"
        "<script>window.initials = " + json.dumps(initials) + ";</script>\n</body></html>\n"
    )
    (OUT / "page.html").write_text(page)
    doc = {"plain": cases, "enc": enc, "not_a_url": not_a_url}
    (OUT / "cases.json").write_text(json.dumps(doc, indent=1, sort_keys=True) + "\n")
    print("wrote", OUT)
    print("doc example, https://cdn.example/v.mp4 with algorithm 0:", encrypt("https://cdn.example/v.mp4", 0, 1))


main()
