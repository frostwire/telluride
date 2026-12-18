#!/usr/bin/env python3
"""The one-sentence summary of a Telluride build and what is made from it.

release/summary.txt holds one line, written before the build is tagged:

    build 54: downloads that stopped partway now finish

The sentence is for users: plain words, no site names (say "a video website"), lower case first
word, no final period. The release turns it into the same text everywhere, without anyone
rewording it:

    tools/release_summary.py check N         the file is for build N and the tweet fits in 280
    tools/release_summary.py sentence N      the sentence alone (FrostWire's changelog lines)
    tools/release_summary.py tweet N         the announcement for X
    tools/release_summary.py card N --out card.png [--html card.html]
                                             the 1200x675 image of the announcement (needs Chrome)
"""

from __future__ import annotations

import argparse
import base64
import html
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SUMMARY = ROOT / "release" / "summary.txt"
LOGO = ROOT / "logo" / "1024X1024-white-telluride-logo.png"
REPO = "frostwire/telluride"
TWEET_LIMIT = 280
URL_LENGTH = 23  # X counts every link as 23 characters


class SummaryError(Exception):
    """release/summary.txt is missing, for another build, or not one plain sentence."""


def release_url(build: int) -> str:
    return f"https://github.com/{REPO}/releases/tag/telluride-build-{build}"


def parse_summary(text: str, build: int) -> str:
    """The sentence of TEXT, which must read `build N: sentence` for BUILD."""
    lines = [line for line in text.splitlines() if line.strip()]
    if len(lines) != 1:
        raise SummaryError(f"release/summary.txt must hold one line, it holds {len(lines)}")
    m = re.fullmatch(r"build (\d+): (.+)", lines[0].strip())
    if not m:
        raise SummaryError("release/summary.txt must read `build N: what changes for users`")
    if int(m.group(1)) != build:
        raise SummaryError(f"release/summary.txt is for build {m.group(1)}, not {build}: write this build's sentence")
    sentence = " ".join(m.group(2).split())
    if sentence.endswith("."):
        raise SummaryError("the summary ends in a period: the texts made from it add their own")
    if sentence[0].isupper():
        raise SummaryError("the summary starts with a capital: it follows a colon in every text")
    return sentence


def read_summary(build: int, path: Path = SUMMARY) -> str:
    if not path.is_file():
        raise SummaryError(f"{path} not found: write `build {build}: what changes for users` there")
    return parse_summary(path.read_text(encoding="utf-8"), build)


def tweet(build: int, sentence: str) -> str:
    """The announcement for X: the sentence, what Telluride is, where it ships, the release link."""
    return (
        f"Telluride build {build} is out: {sentence}. One small native program, MIT, no Python. "
        f"Coming to FrostWire Desktop, Android and fw CLI.\n{release_url(build)}"
    )


def tweet_length(text: str) -> int:
    """The length X counts: every link is 23 characters."""
    return len(re.sub(r"https?://\S+", "x" * URL_LENGTH, text))


def check(build: int, sentence: str) -> None:
    n = tweet_length(tweet(build, sentence))
    if n > TWEET_LIMIT:
        raise SummaryError(f"the tweet would be {n} characters (limit {TWEET_LIMIT}): shorten the summary by {n - TWEET_LIMIT}")


def card_html(build: int, sentence: str, logo_png: bytes | None) -> str:
    """The announcement image as one self-contained page (1200x675, no network)."""
    logo = (
        f'<img class="logo" src="data:image/png;base64,{base64.b64encode(logo_png).decode()}">' if logo_png else ""
    )
    text = html.escape(sentence[0].upper() + sentence[1:] + ".")
    return f"""<!DOCTYPE html><html><head><meta charset="utf-8"><style>
html,body{{margin:0;width:1200px;height:675px;overflow:hidden;color:#fff;
font-family:"Helvetica Neue",Helvetica,Arial,"Liberation Sans","DejaVu Sans",sans-serif}}
body{{background:radial-gradient(ellipse at 78% 28%,#1d5f86 0%,rgba(29,95,134,0) 55%),
radial-gradient(ellipse at 95% 95%,#2b2a6e 0%,rgba(43,42,110,0) 50%),linear-gradient(135deg,#0b1220,#111c2e 60%,#0d1626)}}
.block{{position:absolute;left:72px;top:88px;width:600px;border-left:6px solid #4fc3ff;padding-left:28px}}
.kicker{{font-size:26px;letter-spacing:6px;font-weight:600;color:#9fd8ff}}
.ver{{font-size:120px;font-weight:800;line-height:1;margin-top:12px;letter-spacing:-3px}}
.sum{{font-size:29px;line-height:1.4;color:#e4eef7;margin-top:28px}}
.term{{position:absolute;left:740px;top:120px;width:400px;border-radius:16px;background:rgba(8,14,24,.85);
border:1px solid #2b4a63;font:17px/1.7 Menlo,"DejaVu Sans Mono","Liberation Mono",monospace;color:#cfe6f5;
padding:44px 22px 22px;box-sizing:border-box}}
.dots{{position:absolute;left:16px;top:14px}}.dots i{{display:inline-block;width:11px;height:11px;border-radius:6px;margin-right:6px}}
.g{{color:#3ddc84}}.d{{color:#7f97a8}}
.ships{{position:absolute;left:740px;top:430px;width:400px;font-size:20px;color:#bcd3e3}}
.chip{{display:inline-block;padding:6px 12px;border:1px solid #3a6688;border-radius:18px;margin:8px 8px 0 0;color:#e8f4fc;font-size:18px}}
.foot{{position:absolute;left:72px;bottom:40px;font-size:21px;color:#8fb3c9;letter-spacing:1px}}
.logo{{position:absolute;right:56px;bottom:28px;width:72px;height:72px}}
</style></head><body>
<div class="block"><div class="kicker">TELLURIDE &middot; MIT &middot; RUST</div><div class="ver">Build {build}</div>
<div class="sum">{text}</div></div>
<div class="term"><div class="dots"><i style="background:#ff5f57"></i><i style="background:#febc2e"></i><i style="background:#28c840"></i></div>
<div><span class="g">$</span> telluride --version</div><div class="d">Telluride Cloud Video Downloader.</div><div class="d">Build {build}</div>
<div style="margin-top:10px"><span class="g">$</span> cargo add telluride-rs</div></div>
<div class="ships">Ships in<br><span class="chip">FrostWire Desktop</span><span class="chip">FrostWire Android</span><span class="chip">fw CLI</span></div>
<div class="foot">One small native program. No Python. Free and open source.</div>
{logo}
</body></html>
"""


def find_chrome() -> str:
    for name in ("google-chrome", "google-chrome-stable", "chromium", "chromium-browser"):
        found = shutil.which(name)
        if found:
            return found
    mac = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
    if os.path.exists(mac):
        return mac
    raise SummaryError("no Chrome or Chromium found to render the card")


def render(page: Path, png: Path) -> None:
    with tempfile.TemporaryDirectory() as profile:
        subprocess.run(
            [find_chrome(), "--headless=new", "--disable-gpu", "--hide-scrollbars", "--no-sandbox",
             f"--user-data-dir={profile}", "--window-size=1200,675", f"--screenshot={png}", page.resolve().as_uri()],
            check=True, capture_output=True,
        )
    if not png.is_file() or png.stat().st_size == 0:
        raise SummaryError(f"Chrome wrote no image to {png}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("command", choices=["check", "sentence", "tweet", "card"])
    parser.add_argument("build", type=int)
    parser.add_argument("--summary", type=Path, default=SUMMARY, help="the summary file (default release/summary.txt)")
    parser.add_argument("--out", type=Path, help="card: the PNG to write")
    parser.add_argument("--html", type=Path, help="card: also keep the page here")
    args = parser.parse_args(argv)
    try:
        sentence = read_summary(args.build, args.summary)
        check(args.build, sentence)
        if args.command == "sentence":
            print(sentence)
        elif args.command == "tweet":
            print(tweet(args.build, sentence))
        elif args.command == "card":
            if not args.out:
                raise SummaryError("card needs --out card.png")
            page = args.html or args.out.with_suffix(".html")
            page.write_text(card_html(args.build, sentence, LOGO.read_bytes() if LOGO.is_file() else None), encoding="utf-8")
            render(page, args.out)
            print(f"release: card written to {args.out}")
        else:
            print(f"release: release/summary.txt is ready for build {args.build}")
    except SummaryError as e:
        print(f"release: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
