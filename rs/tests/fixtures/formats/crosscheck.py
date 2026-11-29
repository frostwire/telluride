#!/usr/bin/env python3
"""Regenerates tests/fixtures/formats/expected/*.json from Python yt-dlp.

The Rust tests (test_codecs, test_m3u8, test_mpd, test_format_sort) compare
the telluride-rs parsers with what yt-dlp computes for the same fixture, so
this script is the oracle. Run it after adding a fixture:

    python3 -I crosscheck.py [codecs|m3u8|mpd|sort ...]

It needs the yt-dlp package (any recent build) and no network.
"""
import hashlib
import json
import re
import sys
import urllib.parse
import xml.etree.ElementTree as ET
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


M3U8_MASTERS = {
    'apple_adv_master.m3u8': 'https://devstreaming-cdn.apple.com/videos/streaming/examples/img_bipbop_adv_example_fmp4/master.m3u8',
    'apple_hevc_master.m3u8': 'https://devstreaming-cdn.apple.com/videos/streaming/examples/bipbop_adv_example_hevc/master.m3u8',
    'apple_bipbop_16x9_master.m3u8': 'https://devstreaming-cdn.apple.com/videos/streaming/examples/bipbop_16x9/bipbop_16x9_variant.m3u8',
    'apple_bipbop_4x3_master.m3u8': 'https://devstreaming-cdn.apple.com/videos/streaming/examples/bipbop_4x3/bipbop_4x3_variant.m3u8',
    'oceans_aes_master.m3u8': 'https://playertest.longtailvideo.com/adaptive/oceans_aes/oceans_aes.m3u8',
    'mux_bbb_master.m3u8': 'https://test-streams.mux.dev/x36xhzz/x36xhzz.m3u8',
}

FORMAT_KEYS = ('format_id', 'url', 'tbr', 'width', 'height', 'fps', 'vcodec', 'acodec', 'abr', 'vbr',
               'ext', 'protocol', 'format_note', 'source_preference', 'language', 'has_drm', 'asr',
               'dynamic_range')


def ie():
    return InfoExtractor(YoutubeDL({'quiet': True}))


def m3u8():
    out = {}
    for name, url in M3U8_MASTERS.items():
        doc = (HERE / name).read_text()
        formats, subs = ie()._parse_m3u8_formats_and_subtitles(doc, url, m3u8_id='hls')
        out[name] = {
            'url': url,
            'formats': [{k: f.get(k) for k in FORMAT_KEYS} for f in formats],
            'subtitles': {lang: [{'url': s['url'], 'ext': s['ext']} for s in v] for lang, v in subs.items()},
        }
    (OUT / 'm3u8_master.json').write_text(json.dumps(out, indent=1) + '\n')


M3U8_MEDIA = {
    'apple_adv_v5_media.m3u8': 'https://devstreaming-cdn.apple.com/videos/streaming/examples/img_bipbop_adv_example_fmp4/v5/prog_index.m3u8',
    'apple_adv_audio_media.m3u8': 'https://devstreaming-cdn.apple.com/videos/streaming/examples/img_bipbop_adv_example_fmp4/a1/prog_index.m3u8',
    'apple_bipbop_4x3_gear1_media.m3u8': 'https://devstreaming-cdn.apple.com/videos/streaming/examples/bipbop_4x3/gear1/prog_index.m3u8',
    'oceans_aes_media.m3u8': 'https://playertest.longtailvideo.com/adaptive/oceans_aes/oceans_aes-audio=65000-video=236000.m3u8',
    'mux_bbb_media.m3u8': 'https://test-streams.mux.dev/x36xhzz/url_0/193039199_mp4_h264_aac_hd_7.m3u8',
}


def m3u8_media():
    out = {}
    for name, url in M3U8_MEDIA.items():
        doc = (HERE / name).read_text()
        segments = [line for line in doc.splitlines() if line.strip() and not line.startswith('#')]
        # yt-dlp's own VOD duration helper; None while the playlist is live.
        out[name] = {
            'url': url,
            'segments': len(segments),
            'first_segment': __import__('urllib.parse').parse.urljoin(url, segments[0].strip()),
            'last_segment': __import__('urllib.parse').parse.urljoin(url, segments[-1].strip()),
            'vod_duration': ie()._parse_m3u8_vod_duration(doc, 'x'),
            'extinf_sum': sum(float(line[len('#EXTINF:'):].split(',')[0]) for line in doc.splitlines()
                              if line.startswith('#EXTINF:')),
            'live': '#EXT-X-ENDLIST' not in doc,
        }
    (OUT / 'm3u8_media.json').write_text(json.dumps(out, indent=1) + '\n')


MPDS = {
    '5a.mpd': 'https://dash.akamaized.net/dash264/TestCases/5a/1/manifest.mpd',
    'axinom_drm.mpd': 'https://media.axprod.net/TestVectors/v7-MultiDRM-SingleKey/Manifest_1080p.mpd',
    'bbb_30fps.mpd': 'https://dash.akamaized.net/akamai/bbb_30fps/bbb_30fps.mpd',
    'bbc.mpd': 'https://rdmedia.bbc.co.uk/elephants_dream/1/client_manifest-all.mpd',
    'dashif_livesim_dynamic.mpd': 'https://livesim.dashif.org/livesim/testpic_2s/Manifest.mpd',
    'dashif_livesim_timeline.mpd': 'https://livesim.dashif.org/livesim/segtimeline_1/testpic_2s/Manifest.mpd',
    'dashif_periods.mpd': 'https://livesim.dashif.org/livesim/periods_60/testpic_2s/Manifest.mpd',
    'dashif_vod.mpd': 'https://livesim.dashif.org/dash/vod/testpic_2s/Manifest.mpd',
    'elephants_captions.mpd': 'https://dash.akamaized.net/akamai/test/caption_test/ElephantsDream/elephants_dream_480p_heaac5_1.mpd',
    'envivio.mpd': 'https://dash.akamaized.net/envivio/EnvivioDash3/manifest.mpd',
    'frau.mpd': 'https://dash.akamaized.net/dash264/TestCases/3a/fraunhofer/aac-lc_stereo_without_video/Sintel/sintel_audio_only_aaclc_stereo_sidx.mpd',
    'gpac_live.mpd': 'https://download.tsi.telecom-paristech.fr/gpac/DASH_CONFORMANCE/TelecomParisTech/mp4-live/mp4-live-mpd-AV-BS.mpd',
    'gpac_main.mpd': 'https://download.tsi.telecom-paristech.fr/gpac/DASH_CONFORMANCE/TelecomParisTech/mp4-main-multi/mp4-main-multi-mpd-AV-NBS.mpd',
    'gpac_od.mpd': 'https://download.tsi.telecom-paristech.fr/gpac/DASH_CONFORMANCE/TelecomParisTech/mp4-onDemand/mp4-onDemand-mpd-AV.mpd',
    'q2a.mpd': 'https://dash.akamaized.net/dash264/TestCases/2a/qualcomm/1/MultiResMPEG2.mpd',
    'qualcomm_2b.mpd': 'https://dash.akamaized.net/dash264/TestCases/2b/qualcomm/1/MultiResMPEG2.mpd',
    'qualcomm_multires.mpd': 'https://dash.akamaized.net/dash264/TestCases/2c/qualcomm/1/MultiResMPEG2.mpd',
    'qualcomm_subs.mpd': 'https://dash.akamaized.net/dash264/TestCases/4b/qualcomm/1/ED_OnDemand_5SecSeg_Subtitles.mpd',
    'sony_1a.mpd': 'https://dash.akamaized.net/dash264/TestCases/1a/sony/SNE_DASH_SD_CASE1A_REVISED.mpd',
    'spring.mpd': 'https://dash.akamaized.net/akamai/streamroot/050714/Spring_4Ktest.mpd',
    'tiles.mpd': 'https://dash.akamaized.net/akamai/bbb_30fps/bbb_with_multiple_tiled_thumbnails.mpd',
    'uhd.mpd': 'https://dash.akamaized.net/dash264/TestCasesUHD/2b/11/MultiRate.mpd',
}


def fragment_urls(f):
    base = f.get('fragment_base_url')
    return [fr['url'] if 'url' in fr else urllib.parse.urljoin(base, fr['path'])
            for fr in f.get('fragments', [])]


def mpd():
    out = {}
    for name, url in MPDS.items():
        raw = (HERE / name).read_bytes().decode('utf-8-sig')
        doc = ET.fromstring(raw)
        base = re.match(r'https?://[^?#]+/', url).group()
        ie_ = ie()
        formats, subs = ie_._parse_mpd_formats_and_subtitles(doc, mpd_id='dash', mpd_base_url=base, mpd_url=url)
        rows = []
        for f in formats:
            urls = fragment_urls(f)
            durations = [fr.get('duration') for fr in f.get('fragments', [])]
            rows.append({
                **{k: f.get(k) for k in FORMAT_KEYS + ('filesize', 'container')},
                'fragments': len(urls),
                'first': urls[:3], 'last': urls[-3:],
                'sha1': hashlib.sha1('\n'.join(urls).encode()).hexdigest(),
                'duration_sum': sum(d for d in durations if d),
                'durations_known': sum(1 for d in durations if d),
            })
        out[name] = {
            'url': url,
            'formats': rows,
            'subtitles': {lang: [{'ext': s.get('ext'), 'url': s.get('url'), 'fragments': len(s.get('fragments', []))}
                                 for s in v] for lang, v in subs.items()},
        }
    (OUT / 'mpd.json').write_text(json.dumps(out, indent=1) + '\n')


WHAT = {'codecs': codecs, 'm3u8': m3u8, 'm3u8_media': m3u8_media, 'mpd': mpd}

if __name__ == '__main__':
    for name in sys.argv[1:] or WHAT:
        WHAT[name]()
        print('wrote', name)
