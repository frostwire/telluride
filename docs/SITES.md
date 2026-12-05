# Supported websites

Telluride has dedicated extractors for many video websites, for music and audio websites, for
social media websites that happen to contain media (posts, reels, clips and live broadcast
recordings), for decentralized video instances and for a few adult video websites. Any other page
with a plain video or audio link, an `og:video` tag, a JSON-LD `contentUrl` or a `<video>` element
is handled by the generic extractor, and a direct media link is recognised by its extension or
`Content-Type`.

This page deliberately lists no names: the registry is generated from `src/extractor/` at build
time (one module per website, see `docs/ARCHITECTURE.md`), and `docs/PORTED.tsv` records which
yt-dlp file and commit each one mirrors.

## How a website is chosen

The target is the few hundred websites people actually paste into FrostWire, not all of yt-dlp's
thousand. Candidates come from the links FrostWire users paste and from yt-dlp's own extractor
list, ranked by popularity, and are ported in that order.

## Approach classes

| Class | Meaning |
|---|---|
| A | direct page scrape: Open Graph tags, JSON-LD, an embedded JSON blob |
| B | a simple JSON API |
| C | needs JavaScript, obfuscation or a token exchange |
| D | HLS or DASH only (the manifest parsers in `formats::m3u8` and `formats::mpd` expand the renditions) |
| E | fragile: anti-bot measures, signed requests, frequently rotating identifiers |

Effort is estimated in lines of the yt-dlp original: S under about 150, M under about 450, L above.

## Honest limits

- Login-gated content (private posts, protected accounts, age or region locks) fails with yt-dlp's
  wording; Telluride does not log in.
- Some social media websites refuse logged-out clients for their post pages.
- Websites that work only with browser impersonation are not supported.
- Dead links are dropped by the central probe (`probe` module) rather than by each extractor.

To add a website, follow `skills/telluride-extractor-sync/SKILL.md`: copy
`src/extractor/example_site.rs`, port the yt-dlp file, add its fixtures and a ledger row.
