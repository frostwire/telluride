#!/usr/bin/env python3
"""Regenerates tests/fixtures/formats/expected/*.json from Python yt-dlp.

The Rust tests (test_codecs, test_m3u8, test_mpd, test_format_sort) compare
the telluride-rs parsers with what yt-dlp computes for the same fixture, so
this script is the oracle. The sort/*.json fixtures are `yt-dlp -J` output (formats trimmed to the
sorting inputs; their order is yt-dlp's own); `sort` re-checks them against
the installed yt-dlp and adds 80 randomized lists as a differential test.
Run it after adding a fixture:

    python3 -I crosscheck.py [codecs|m3u8|mpd|sort ...]

It needs the yt-dlp package (any recent build) and no network.
"""
import copy
import hashlib
import json
import random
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


def python_order(formats, sort_fields=()):
    """Format ids worst to best, as yt-dlp's FormatSorter orders them."""
    sorter = FormatSorter(YoutubeDL({'quiet': True}), list(sort_fields))
    formats = copy.deepcopy(formats)
    return [f['format_id'] for f in sorted(formats, key=sorter.calculate_preference)]


def fixed_ext(f):
    """Our parsers name ext for HLS renditions (yt-dlp leaves it None)."""
    if f.get('ext') is None:
        f['ext'] = 'm4a' if f.get('vcodec') == 'none' else 'mp4'
    return f


SPECS = [
    [], ['quality', 'res', 'fps', 'hdr:12', 'source', 'vcodec', 'channels', 'acodec', 'lang', 'proto'],
    ['quality', 'res', 'fps', 'hdr:12', 'source'], ['+size', '+br'], ['res:720', 'fps~30'],
    ['vcodec:vp9.2'], ['codec:vp9:opus'], ['ext'], ['+res'], ['height', 'width'], ['tbr~2000', 'filesize:10M'],
    ['hdr'], ['asr', 'channels'], ['proto:https'], ['aext', 'vext'], ['abr', 'vbr'], ['+id'], ['source', '+id'],
    ['+codec'], ['res~480', 'br:1000'], ['size~5M'], ['fs_approx', 'filesize'], ['+hasaud'], ['lang', 'quality'],
]

VCODECS = [None, 'none', 'avc1.64001f', 'AVC1.4D401E', 'vp9', 'vp09.02.10.10', 'vp09.00.40.08', 'av01.0.08M.08',
           'av01.0.12M.10', 'hev1.1.6.L93.B0', 'hvc1.2.4.L123.B0', 'h264', 'theora', 'mp4v.20.9', 'vp8', 'dvh1.05.06', 'foo']
ACODECS = [None, 'none', 'mp4a.40.2', 'mp4a.40.5', 'opus', 'vorbis', 'ac-3', 'ec-3', 'flac', 'mp3', 'ac-4', 'dtse']
EXTS = ['mp4', 'webm', 'm4a', 'mp3', 'flv', 'mov', 'ogg', 'opus', 'weba', 'mhtml', 'aac', None]
PROTOS = ['https', 'http', 'm3u8_native', 'm3u8', 'http_dash_segments', 'rtmp', 'websocket_frag', 'ftp', None]
HDRS = [None, None, 'SDR', 'HDR10', 'DV', 'HLG', 'HDR10+', 'HDR12']


def random_format(rng, i):
    pick = rng.choice
    maybe = lambda p, v: v if rng.random() < p else None
    ext = pick(EXTS)
    f = {
        'format_id': pick(['f', 'v-', '', '137', 'hls-']) + str(rng.randrange(1000)) + f'_{i}',
        'vcodec': pick(VCODECS), 'acodec': pick(ACODECS), 'ext': ext, 'protocol': pick(PROTOS),
        'height': maybe(.8, pick([0, 144, 240, 360, 480, 720, 1080, 1440, 2160])),
        'width': maybe(.7, pick([0, 256, 426, 640, 854, 1280, 1920, 2560, 3840])),
        'fps': maybe(.5, pick([0, 15, 24, 25, 30, 50, 60])),
        'tbr': maybe(.7, round(rng.uniform(0, 9000), 3)), 'vbr': maybe(.3, round(rng.uniform(0, 8000), 3)),
        'abr': maybe(.3, round(rng.uniform(0, 320), 3)),
        'filesize': maybe(.3, rng.randrange(0, 10**9)), 'filesize_approx': maybe(.3, rng.randrange(0, 10**9)),
        'asr': maybe(.4, pick([8000, 22050, 44100, 48000])), 'audio_channels': maybe(.4, pick([1, 2, 6, 8])),
        'preference': maybe(.3, pick([-2000, -1000, -100, -1, 0, 1, 5])),
        'quality': maybe(.3, pick([0, 1, 2.5, 5, 10])), 'source_preference': maybe(.3, pick([-2, -1, 0, 1, 2])),
        'language_preference': maybe(.3, pick([-1, 0, 1, 10])), 'dynamic_range': pick(HDRS),
        'url': f'https://media.invalid/{i}' + ('.m3u8' if rng.random() < .1 else ''),
    }
    if f['format_id'] == '' or any(f['format_id'] == g for g in ()):
        f['format_id'] = str(i)
    return {k: v for k, v in f.items() if v is not None or k in ('vcodec', 'acodec', 'ext', 'protocol')}


def sort():
    out = {'manifests': {}, 'random': []}
    for name, url in M3U8_MASTERS.items():
        formats, _ = ie()._parse_m3u8_formats_and_subtitles((HERE / name).read_text(), url, m3u8_id='hls')
        out['manifests'][name] = python_order([fixed_ext(f) for f in formats])
    for name, url in MPDS.items():
        raw = (HERE / name).read_bytes().decode('utf-8-sig')
        base = re.match(r'https?://[^?#]+/', url).group()
        formats, _ = ie()._parse_mpd_formats_and_subtitles(ET.fromstring(raw), mpd_id='dash', mpd_base_url=base, mpd_url=url)
        out['manifests'][name] = python_order([f for f in formats if f.get('ext') != 'mhtml'])
    for path in sorted((HERE / 'sort').glob('*.json')):
        rec = json.loads(path.read_text())
        mine = python_order(rec['formats'], rec['sort_fields'])
        assert mine == [f['format_id'] for f in rec['formats']], f'{path.name}: oracle disagrees with recorded order'
    rng = random.Random(20261129)
    for case in range(80):
        formats = [random_format(rng, i) for i in range(rng.randrange(2, 14))]
        spec = rng.choice(SPECS)
        try:
            order = python_order(formats, spec)
        except Exception as e:  # yt-dlp itself rejects some combinations
            print('skipped', spec, type(e).__name__, e)
            continue
        out['random'].append({'sort_fields': spec, 'formats': formats, 'expected': order})
    (OUT / 'sort.json').write_text(json.dumps(out, separators=(',', ':')) + '\n')


WHAT = {'codecs': codecs, 'm3u8': m3u8, 'm3u8_media': m3u8_media, 'mpd': mpd, 'sort': sort}

if __name__ == '__main__':
    for name in sys.argv[1:] or WHAT:
        WHAT[name]()
        print('wrote', name)
