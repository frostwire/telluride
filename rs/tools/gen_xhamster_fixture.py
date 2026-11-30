#!/usr/bin/env python3
"""Regenerates tests/fixtures/sites/xhamster/ from yt-dlp's own byte generator.

xHamster hides its stream URLs behind a seeded XOR stream (yt-dlp's
`_ByteGenerator`, algorithms 1-7). Recorded pages would carry the recorder's
IP inside the ciphertext, so the fixture is synthetic: made-up URLs are
*encrypted* with yt-dlp's real class, and the Rust decipherer must give them
back. Usage: gen_xhamster_fixture.py /path/to/yt-dlp-clone
"""
import json
import struct
import sys
from pathlib import Path

sys.path.insert(0, sys.argv[1])
from yt_dlp.extractor.xhamster import _ByteGenerator  # noqa: E402

OUT = Path(__file__).resolve().parent.parent / "tests/fixtures/sites/xhamster"


def encrypt(plain: str, algo: int, seed: int) -> str:
    gen = _ByteGenerator(algo, seed)
    body = bytes(b ^ next(gen) for b in plain.encode("latin-1"))
    return (bytes([algo]) + struct.pack("<i", seed) + body).hex()


def main() -> None:
    cases = {}  # plaintext URLs by name, for the test's expectations
    cases["hls_url"] = "https://hls.cdn.example.test/v/1/master.m3u8?token=a1"
    cases["hls_fallback_path"] = "media=hls4/multi=256x144:144p,426x240:240p/token=b2"
    cases["h264_720"] = "https://mp4.cdn.example.test/key=k720,end=1999999999/data=203.0.113.7/720p.h264.mp4"
    cases["h264_720_fallback"] = "https://mp4b.cdn.example.test/key=k720b/data=203.0.113.7/720p.h264.mp4"
    cases["h264_480"] = "https://mp4.cdn.example.test/key=k480/480p.h264.mp4"
    cases["av1_1080"] = "https://mp4.cdn.example.test/key=k1080/1080p.av1.mp4"
    cases["h264_360"] = "https://mp4.cdn.example.test/key=k360/360p.mp4"
    cases["h264_240_m3u8"] = "https://hls.cdn.example.test/v/1/240p.m3u8"
    cases["h264_144"] = "https://mp4.cdn.example.test/key=k144/144p.mp4"
    algos = {
        "hls_url": (3, 123456789),
        "h264_720": (1, -1234567),
        "h264_720_fallback": (2, 987654321),
        "h264_480": (4, -2000000000),
        "av1_1080": (5, 42),
        "h264_360": (6, 1999999999),
        "h264_240_m3u8": (7, -77),
        "h264_144": (3, 5),
    }
    enc = {k: encrypt(cases[k], *algos[k]) for k in algos}
    fallback_hex = encrypt(cases["hls_fallback_path"], 2, 31337)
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
                "hls": {
                    "url": enc["hls_url"],
                    "fallback": f"https://fb.cdn.example.test/{fallback_hex}/master.m3u8",
                },
                "standard": {
                    "h264": [
                        {"url": enc["h264_720"], "fallback": enc["h264_720_fallback"], "quality": "720p", "label": "720p"},
                        {"url": enc["h264_480"], "fallback": "076a390221", "quality": "480p"},
                        {"url": enc["h264_360"], "fallback": "zzzz-not-hex", "label": "360p"},
                        {"url": enc["h264_240_m3u8"], "quality": "240p"},
                        {"url": enc["h264_144"], "quality": 144},
                    ],
                    "av1": [{"url": enc["av1_1080"], "quality": "1080p"}],
                    "weird": [{"url": "0900000000aabbccddeeff00112233445566", "quality": "99p"}],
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
    (OUT / "cases.json").write_text(json.dumps({"plain": cases, "hex": enc, "fallback_hex": fallback_hex}, indent=1, sort_keys=True) + "\n")
    print("wrote", OUT)


main()
