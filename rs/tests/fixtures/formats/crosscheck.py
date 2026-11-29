#!/usr/bin/env python3
"""Regenerates tests/fixtures/formats/expected/*.json from Python yt-dlp.

The Rust tests (test_codecs, test_m3u8, test_mpd, test_format_sort) compare
the telluride-rs parsers with what yt-dlp computes for the same fixture, so
this script is the oracle. Run it after adding a fixture:

    python3 -I crosscheck.py [codecs|m3u8|mpd|sort ...]

It needs the yt-dlp package (any recent build) and no network.
"""
import json
import sys
from pathlib import Path

from yt_dlp import YoutubeDL
from yt_dlp.extractor.common import InfoExtractor
from yt_dlp.utils import FormatSorter, parse_codecs

HERE = Path(__file__).resolve().parent
OUT = HERE / 'expected'
OUT.mkdir(exist_ok=True)

CODEC_INPUTS = [
    'avc1.64001f,mp4a.40.2', ' mp4a.40.2 , avc1.4d401e ', 'avc1.640028', 'opus', 'ec-3',
    'AVC1.4D401E,MP4A.40.2', 'Opus', 'avc1.64001f,hvc1.2.4.L123.B0,mp4a.40.2,ac-3',
    'dvh1.05.06', 'dvhe.08.07,ec-3', 'av1.0.08M.10', 'av01.0.08M.10.0.110.09.16.09.0',
    'av01.0.04M.08', 'vp09.02.10.10', 'vp9.2', 'vp9', 'vp09.00.10.08', 'avc1.64001f',
    'stpp.ttml.im1t', 'wvtt,avc1.4d401e', 'foo,bar', 'foo', 'foo,bar,baz', '', ' ', ',', ',,',
    'avc1.64001f,', ',mp4a.40.2', 'mp4a.40.2,mp4a.40.5', 'avc1.66.30,mp4a.40.2', 'flac', 'vorbis,vp8',
    'hev1.1.6.L93.B0,ac-4', 'theora', 'mp4v.20.9,mp4a.40.2', 'h264,aac', 'vp08.00.41.08',
]


def codecs():
    rows = []
    for s in CODEC_INPUTS:
        p = parse_codecs(s)
        rows.append({
            'input': s,
            'vcodec': p.get('vcodec') if p else None,
            'acodec': p.get('acodec') if p else None,
            'scodec': p.get('scodec') if p else None,
            'dynamic_range': p.get('dynamic_range') if p else None,
            'recognised': bool(p),
        })
    (OUT / 'codecs.json').write_text(json.dumps(rows, indent=1) + '\n')


WHAT = {'codecs': codecs}

if __name__ == '__main__':
    for name in sys.argv[1:] or WHAT:
        WHAT[name]()
        print('wrote', name)
