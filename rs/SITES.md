# Sites worth supporting (telluride-rs)

Generated from: Tranco top-1M (list id fetched 2026-11-29), yt-dlp 2026.11.23 extractor sources (`_VALID_URL`/`_BASE_URL` domains of 940+ extractor files), and the maintainer's knowledge of which links FrostWire users paste. Order: first the hand-curated block (most-pasted video/audio services, in porting priority), then every other yt-dlp-covered site by Tranco rank of its best domain. `Rank` is the Tranco rank of the site's domain (blank when the domain is not in the top 1M or is a service domain).

Approach classes: A direct page/og/JSON-LD; B simple JSON API; C needs JS, obfuscation or a token dance; D HLS/DASH-only; E fragile anti-bot. Effort: S under ~150 lines of yt-dlp, M under ~450, L above (curated rows are hand-estimated). HLS/DASH column: which parser (`formats::m3u8` / `formats::mpd`) the site needs to expand renditions; a single manifest-URL format works without them.

Batch 1 (in `rs/PORTED.tsv`) is marked in the Notes column of the table as it lands.

| # | Site | yt-dlp file(s) | Tranco rank | Class | Effort | HLS/DASH | Notes |
|---|---|---|---|---|---|---|---|
| 1 | YouTube (`youtube.com`) | `youtube/*.py` | 10 | C | L | m3u8,mpd | owned by the youtube worker (player JS challenge, PO tokens) |
| 2 | Vimeo (`vimeo.com`) | `vimeo.py` | 82 | B | M | m3u8,mpd | player config JSON; progressive + HLS; batch 1; **PORTED batch 1: rs/src/extractor/vimeo** |
| 3 | Dailymotion (`dailymotion.com`) | `dailymotion.py` | 444 | B | M | m3u8 | metadata API + HLS master; batch 1 |
| 4 | SoundCloud (`soundcloud.com`) | `soundcloud.py` | 190 | B | M | m3u8 | api-v2 + client_id scraped from site JS; batch 1; **PORTED batch 1: rs/src/extractor/soundcloud** |
| 5 | Bandcamp (`bandcamp.com`) | `bandcamp.py` | 703 | A | M | - | data-tralbum JSON in the page; batch 1; **PORTED batch 1: rs/src/extractor/bandcamp** |
| 6 | X / Twitter (`x.com`) | `twitter.py` | 45 | E | L | m3u8 | **PORTED (social worker): rs/src/extractor/twitter + twitter_broadcast.** Works logged-out against the real service (guest token + GraphQL; syndication fallback on 429). Needs a login for NSFW/protected tweets (fails with yt-dlp's wording). The GraphQL query id is hard-coded like yt-dlp's and will rotate: see telluride-extractor-sync |
| 7 | Facebook (`facebook.com`) | `facebook.py` | 4 | E | L | mpd | public videos only; fragile; **PORTED batch 3: rs/src/extractor/facebook** (watch, videos, posts, reels, share links; works logged-out for public videos) |
| 8 | Instagram (`instagram.com`) | `instagram.py` | 13 | E | L | mpd | **PORTED (page route): rs/src/extractor/instagram.** Public posts and reels work logged out: the page carries the media when the request has yt-dlp's standard headers (`Request::page`); a bare `Accept: */*` request gets an empty shell (that looked like a login wall). yt-dlp's logged-out GraphQL needs a CSRF/LSD session plus Chrome TLS impersonation, which we do not do. Private/login-only content fails with yt-dlp's 'empty media response' wording. Live: reel `Chunk8-jurw` extracts and downloads (h264 720x1280; that reel has `has_audio:false`). Most media-page fixtures are synthetic: rs/tests/fixtures/instagram/README.md |
| 9 | TikTok (`tiktok.com`) | `tiktok.py` | 64 | E | L | - | anti-bot, signed API; **PORTED batch 3: rs/src/extractor/tiktok** (web page route only; works logged-out with a plain client today) |
| 10 | Reddit (`reddit.com`) | `reddit.py` | 112 | B | M | m3u8,mpd | post JSON + v.redd.it DASH; **PORTED batch 3: rs/src/extractor/reddit** (posts need a session on blocked networks; bare v.redd.it links always work) |
| 11 | Twitch (`twitch.tv`) | `twitch.py` | 233 | B | L | m3u8 | GraphQL access tokens, usher HLS; clips are class B; **PORTED batch 1: rs/src/extractor/twitch_clips + twitch_vod** |
| 12 | Bilibili (`bilibili.com`) | `bilibili.py` | 352 | B | L | - | playurl API with WBI signing |
| 13 | Streamable (`streamable.com`) | `streamable.py` | 5183 | B | S | - | public JSON API; batch 1; **PORTED batch 1: rs/src/extractor/streamable** |
| 14 | Imgur (`imgur.com`) | `imgur.py` | 806 | A | S | m3u8 | page meta + JSON; batch 1; **PORTED batch 1: rs/src/extractor/imgur** |
| 15 | Internet Archive (`archive.org`) | `archiveorg.py` | 144 | B | M | - | metadata API; batch 1; **PORTED batch 1: rs/src/extractor/archiveorg** |
| 16 | Mixcloud (`mixcloud.com`) | `mixcloud.py` | 2331 | C | M | - | XOR-obfuscated stream urls; batch 1 candidate; **PORTED batch 1: rs/src/extractor/mixcloud** |
| 17 | Rumble (`rumble.com`) | `rumble.py` | 2623 | B | M | - | embedJS API; batch 1; **PORTED batch 1: rs/src/extractor/rumble** |
| 18 | Odysee / LBRY (`odysee.com`) | `lbry.py` | 9614 | B | M | m3u8 | JSON-RPC resolve + stream urls |
| 19 | BitChute (`bitchute.com`) | `bitchute.py` | 7485 | A | S | - | page scrape; batch 1; **PORTED batch 1: rs/src/extractor/bitchute** |
| 20 | PeerTube (`joinpeertube.org`) | `peertube.py` | 28844 | B | M | m3u8 | instance API (many hosts, tail of known hosts); **PORTED batch 1: rs/src/extractor/peertube** |
| 21 | VK (`vk.com`) | `vk.py` | 165 | C | M | m3u8 | needs cookies for most; public videos via al_video |
| 22 | OK.ru (`ok.ru`) | `odnoklassniki.py` | 353 | A | S | m3u8 | data-options JSON; batch 1; **PORTED batch 1: rs/src/extractor/okru** |
| 23 | Niconico (`nicovideo.jp`) | `niconico.py` | 3151 | C | L | m3u8 | login for many; domand HLS |
| 24 | 9GAG (`9gag.com`) | `ninegag.py` | 5754 | B | S | - | post JSON; batch 1 |
| 25 | RedGifs (`redgifs.com`) | `redgifs.py` | 6520 | B | S | m3u8 | public API with temporary token; batch 1 candidate |
| 26 | Coub (`coub.com`) | `coub.py` | 10221 | B | S | - | coub API; batch 1; **PORTED batch 1: rs/src/extractor/coub** |
| 27 | Tumblr (`tumblr.com`) | `tumblr.py` | 149 | A | M | - | player iframe/og; some need login |
| 28 | Flickr (`flickr.com`) | `flickr.py` | 180 | B | S | - | API key from page; **PORTED batch 1: rs/src/extractor/flickr** |
| 29 | Audiomack (`audiomack.com`) | `audiomack.py` | 4723 | B | S | - | OAuth1-signed API; batch 1 candidate |
| 30 | Kick (`kick.com`) | `kick.py` | 685 | B | M | m3u8 | clip/VOD API behind Cloudflare |
| 31 | TED (`ted.com`) | `ted.py` | 849 | A | M | m3u8 | page __NEXT_DATA__; batch 1 candidate; **PORTED batch 1: rs/src/extractor/ted** |
| 32 | Vevo (`vevo.com`) | `vevo.py` | 31005 | B | M | m3u8,mpd | music videos; often geo |
| 33 | IMDb (`imdb.com`) | `imdb.py` | 268 | B | S | m3u8 | trailers; batch 1 candidate |
| 34 | Telegram (`t.me`) | `telegram.py` | 101 | A | S | - | public channel posts |
| 35 | VidLii (`vidlii.com`) | `vidlii.py` | 161690 | A | S | - | page scrape; **PORTED batch 1: rs/src/extractor/vidlii** |
| 36 | Dumpert (`dumpert.nl`) | `dumpert.py` | 42697 | B | S | m3u8 | api |
| 37 | Naver (`naver.com`) | `naver.py` | 348 | B | M | m3u8 | public videos |
| 38 | Loom (`loom.com`) | `loom.py` | 2779 | B | S | m3u8 | GraphQL |
| 39 | Pinterest (`pinterest.com`) | `pinterest.py` | 54 | B | S | m3u8 | pin API; **PORTED batch 1: rs/src/extractor/pinterest** |
| 40 | LinkedIn (`linkedin.com`) | `linkedin.py` | 16 | E | M | m3u8 | public posts need page scrape; login walls |
| 41 | Medal.tv (`medal.tv`) | `medaltv.py` | 2043 | A | S | - | page scrape; **PORTED batch 1: rs/src/extractor/medal** |
| 42 | Newgrounds (`newgrounds.com`) | `newgrounds.py` | 4740 | B | M | - | json api |
| 43 | Wistia (`wistia.com`) | `wistia.py` | 3654 | B | S | m3u8 | embed JSON, used by many sites |
| 44 | Brightcove (`brightcove.com`) | `brightcove.py` | 3145 | B | M | m3u8 | embeds on thousands of sites |
| 45 | JW Player embeds (`jwplayer.com`) | `jwplatform.py` | 2294 | B | S | m3u8 | embeds on many sites |
| 46 | Apple Podcasts (`podcasts.apple.com`) | `applepodcasts.py` |  | A | S | - | public rss/page |
| 47 | Acast (`acast.com`) | `acast.py` | 4701 | B | S | - | api |
| 48 | Audioboom (`audioboom.com`) | `audioboom.py` | 16279 | A | S | - | page; **PORTED batch 1: rs/src/extractor/audioboom** |
| 49 | Libsyn (`libsyn.com`) | `libsyn.py` | 3100 | A | S | - | page |
| 50 | Likee (`likee.video`) | `likee.py` | 6899 | B | S | - | api |
| 51 | Snapchat (`snapchat.com`) | `snapchat.py` | 171 | A | S | - | spotlight pages |
| 52 | Threads (`threads.net`, `threads.com`) | (none in yt-dlp) | 1792 | E | M | - | **PORTED: rs/src/extractor/threads, our own.** yt-dlp has no Threads extractor. Works logged out with no GraphQL call: the post page carries the post's `video_versions` (and DASH manifest) in its `data-sjs` JSON when the request has yt-dlp's standard headers (`Request::page`); with a bare `Accept: */*` request the same URL returns the markup without the post data. Matching is by the post's own `code`: a text/image post or a reply says 'No video could be found in this post' and never borrows a related post's video; a carousel gives its first video. Live: `@raphkg/post/DgVaoRyAUa_` extracts (1916x1078 VP9 + AAC, merged download plays) and so do several other public posts. Fixture: `real_video_post_page.html` (trimmed real recording, tokens redacted) |
| 53 | Bluesky (`bsky.app`) | `bluesky.py` | 355 | B | S | m3u8 | public API, video.bsky.app HLS; **PORTED batch 1: rs/src/extractor/bluesky** |
| 54 | mailru (`mail.ru`) | `mailru.py` | 21 | B | M | - |  |
| 55 | zoom (`zoom.us`) | `zoom.py` | 59 | B | M | m3u8 |  |
| 56 | qqmusic (`qq.com`) | `qqmusic.py` | 86 | B | L | - | login paths exist |
| 57 | baidu (`baidu.com`) | `baidu.py` | 87 | B | S | - |  |
| 58 | msn (`msn.com`) | `msn.py` | 99 | B | M | m3u8,mpd |  |
| 59 | tonline (`t-online.de`) | `tonline.py` | 103 | B | S | - |  |
| 60 | yandexvideo (`yandex.ru`) | `yandexvideo.py` | 107 | B | M | m3u8,mpd |  |
| 61 | europa (`europa.eu`) | `europa.py` | 108 | B | M | m3u8 |  |
| 62 | dropbox (`dropbox.com`) | `dropbox.py` | 130 | B | S | m3u8 |  |
| 63 | nytimes (`nytimes.com`) | `nytimes.py` | 153 | B | M | m3u8 |  |
| 64 | cnn (`cnn.com`) | `cnn.py` | 161 | C | M | m3u8 |  |
| 65 | theguardian (`theguardian.com`) | `theguardian.py` | 191 | A | S | - |  |
| 66 | ebay (`ebay.com`) | `ebay.py` | 197 | D | S | m3u8,mpd |  |
| 67 | unity (`unity3d.com`) | `unity.py` | 199 | A | S | - |  |
| 68 | wikimedia (`wikimedia.org`) | `wikimedia.py` | 203 | B | S | - | **PORTED batch 1: rs/src/extractor/wikimedia** |
| 69 | bbc (`bbc.com`) | `bbc.py` | 214 | B | L | m3u8,mpd |  |
| 70 | theweatherchannel (`weather.com`) | `theweatherchannel.py` | 224 | B | S | m3u8 |  |
| 71 | mit (`mit.edu`) | `mit.py` | 235 | A | S | - |  |
| 72 | reuters (`reuters.com`) | `reuters.py` | 286 | B | S | m3u8 |  |
| 73 | steam (`steampowered.com`) | `steam.py` | 295 | B | M | m3u8,mpd |  |
| 74 | espn (`espn.com`) | `espn.py` | 329 | B | M | m3u8 | login paths exist |
| 75 | wsj (`wsj.com`) | `wsj.py` | 331 | B | S | m3u8 |  |
| 76 | weibo (`weibo.com`) | `weibo.py` | 332 | B | M | - |  |
| 77 | chzzk (`naver.com`) | `chzzk.py` | 348 | B | M | m3u8,mpd |  |
| 78 | unitednations (`un.org`) | `unitednations.py` | 367 | A | S | - |  |
| 79 | alibaba (`alibaba.com`) | `alibaba.py` | 372 | A | S | - |  |
| 80 | abcnews (`go.com`) | `abcnews.py` | 400 | D | M | m3u8 |  |
| 81 | bloomberg (`bloomberg.com`) | `bloomberg.py` | 401 | B | S | m3u8 |  |
| 82 | washingtonpost (`washingtonpost.com`) | `washingtonpost.py` | 407 | A | S | - |  |
| 83 | aliexpress (`aliexpress.com`) | `aliexpress.py` | 416 | D | S | m3u8 |  |
| 84 | neteasemusic (`163.com`) | `neteasemusic.py` | 423 | C | L | - | login paths exist |
| 85 | sina (`sina.com.cn`) | `sina.py` | 485 | B | S | - |  |
| 86 | cnbc (`cnbc.com`) | `cnbc.py` | 486 | A | S | - |  |
| 87 | onet (`businessinsider.com`) | `onet.py` | 497 | B | M | m3u8,mpd |  |
| 88 | foxnews (`foxnews.com`) | `foxnews.py` | 499 | D | M | m3u8 |  |
| 89 | npr (`npr.org`) | `npr.py` | 514 | B | S | m3u8 |  |
| 90 | blogger (`blogger.com`) | `blogger.py` | 522 | A | S | - |  |
| 91 | sohu (`sohu.com`) | `sohu.py` | 560 | B | M | - |  |
| 92 | caltrans (`ca.gov`) | `caltrans.py` | 571 | D | S | m3u8 |  |
| 93 | slideshare (`slideshare.net`) | `slideshare.py` | 585 | A | S | - |  |
| 94 | uol (`uol.com.br`) | `uol.py` | 588 | C | S | m3u8 |  |
| 95 | libraryofcongress (`loc.gov`) | `libraryofcongress.py` | 645 | B | S | m3u8 |  |
| 96 | usatoday (`usatoday.com`) | `usatoday.py` | 649 | A | S | - |  |
| 97 | elpais (`elpais.com`) | `elpais.py` | 667 | B | S | - |  |
| 98 | amazonminitv (`amazon.in`) | `amazonminitv.py` | 674 | B | M | m3u8,mpd |  |
| 99 | xhamster (`xhamster.com`) | `xhamster.py` | 680 | C | L | m3u8 | requested by the maintainer; **PORTED batch 3: rs/src/extractor/xhamster** |
| 100 | cbsnews (`cbsnews.com`) | `cbsnews.py` | 682 | B | M | m3u8 |  |
| 101 | stripchat (`stripchat.com`) | `stripchat.py` | 693 | D | S | m3u8 |  |
| 102 | lemonde (`lemonde.fr`) | `lemonde.py` | 696 | A | S | - |  |
| 103 | bild (`bild.de`) | `bild.py` | 756 | B | S | m3u8 |  |
| 104 | dailymail (`dailymail.co.uk`) | `dailymail.py` | 759 | B | S | m3u8 |  |
| 105 | wppilot (`wp.pl`) | `wppilot.py` | 773 | B | M | m3u8,mpd |  |
| 106 | livejournal (`livejournal.com`) | `livejournal.py` | 828 | A | S | - |  |
| 107 | nintendo (`nintendo.com`) | `nintendo.py` | 832 | B | S | m3u8 |  |
| 108 | seznamzpravy (`seznam.cz`) | `seznamzpravy.py` | 845 | B | M | m3u8,mpd |  |
| 109 | discogs (`discogs.com`) | `discogs.py` | 847 | B | S | - |  |
| 110 | xvideos (`xvideos.com`) | `xvideos.py` | 859 | D | M | m3u8 | requested by the maintainer; **PORTED batch 3: rs/src/extractor/xvideos** |
| 111 | myspace (`myspace.com`) | `myspace.py` | 875 | D | M | m3u8 |  |
| 112 | rcs (`corriere.it`) | `rcs.py` | 923 | B | M | m3u8 |  |
| 113 | genius (`genius.com`) | `genius.py` | 935 | A | S | - |  |
| 114 | ntvde (`n-tv.de`) | `ntvde.py` | 981 | D | S | m3u8,mpd |  |
| 115 | xiaohongshu (`xiaohongshu.com`) | `xiaohongshu.py` | 999 | A | S | - |  |
| 116 | nationalgeographic (`nationalgeographic.com`) | `nationalgeographic.py` | 1013 | A | S | - |  |
| 117 | eporner (`eporner.com`) | `eporner.py` | 1045 | B | S | m3u8 | **PORTED: rs/src/extractor/eporner** (page hash + /xhr/video, plain MP4 + AV1 siblings, probed) |
| 118 | aparat (`aparat.com`) | `aparat.py` | 1099 | D | S | m3u8 |  |
| 119 | plutotv (`pluto.tv`) | `plutotv.py` | 1148 | B | M | m3u8 |  |
| 120 | kickstarter (`kickstarter.com`) | `kickstarter.py` | 1154 | A | S | - |  |
| 121 | tbsjp (`tbs.co.jp`) | `tbsjp.py` | 1157 | A | M | - |  |
| 122 | spankbang (`spankbang.com`) | `spankbang.py` | 1217 | B | M | m3u8,mpd | adult site, deprioritized |
| 123 | rutube (`rutube.ru`) | `rutube.py` | 1233 | B | L | m3u8 | **PORTED batch 1: rs/src/extractor/rutube** |
| 124 | kakao (`kakao.com`) | `kakao.py` | 1256 | B | M | - |  |
| 125 | youporn (`youporn.com`) | `youporn.py` | 1279 | B | L | m3u8 | **PORTED: rs/src/extractor/youporn** (video + category/channel/collection/tag/pornstar lists) |
| 126 | ndtv (`ndtv.com`) | `ndtv.py` | 1284 | A | S | - |  |
| 127 | noodlemagazine (`noodlemagazine.com`) | `noodlemagazine.py` | 1302 | D | S | m3u8 |  |
| 128 | zhihu (`zhihu.com`) | `zhihu.py` | 1312 | B | S | - |  |
| 129 | redtube (`redtube.com`) | `redtube.py` | 1319 | B | S | m3u8 | **PORTED: rs/src/extractor/redtube** |
| 130 | thisvid (`thisvid.com`) | `thisvid.py` | 1327 | A | M | - | login paths exist |
| 131 | youjizz (`youjizz.com`) | `youjizz.py` | 1332 | D | S | m3u8 |  |
| 132 | dbtv (`dagbladet.no`) | `dbtv.py` | 1350 | A | S | - |  |
| 133 | mlb (`mlb.com`) | `mlb.py` | 1380 | B | L | m3u8 | login paths exist |
| 134 | rule34video (`rule34video.com`) | `rule34video.py` | 1384 | A | S | - |  |
| 135 | dw (`dw.com`) | `dw.py` | 1388 | A | S | - |  |
| 136 | iltalehti (`iltalehti.fi`) | `iltalehti.py` | 1391 | A | S | - |  |
| 137 | fc2 (`fc2.com`) | `fc2.py` | 1464 | B | M | m3u8 |  |
| 138 | varzesh3 (`varzesh3.com`) | `varzesh3.py` | 1473 | A | S | - |  |
| 139 | huffpost (`huffingtonpost.com`) | `huffpost.py` | 1623 | B | S | m3u8 |  |
| 140 | daum (`daum.net`) | `daum.py` | 1801 | B | M | - |  |
| 141 | buzzfeed (`buzzfeed.com`) | `buzzfeed.py` | 1817 | A | S | - |  |
| 142 | sky (`sky.com`) | `sky.py` | 1947 | A | S | - |  |
| 143 | vice (`vice.com`) | `vice.py` | 1956 | C | M | m3u8 |  |
| 144 | tagesschau (`tagesschau.de`) | `tagesschau.py` | 1998 | D | M | m3u8 |  |
| 145 | lego (`lego.com`) | `lego.py` | 2097 | B | S | m3u8 |  |
| 146 | nba (`nba.com`) | `nba.py` | 2110 | B | M | m3u8 |  |
| 147 | photobucket (`photobucket.com`) | `photobucket.py` | 2151 | A | S | - |  |
| 148 | nest (`nest.com`) | `nest.py` | 2213 | B | S | m3u8 |  |
| 149 | mirrorcouk (`mirror.co.uk`) | `mirrorcouk.py` | 2244 | A | S | - |  |
| 150 | lefigaro (`lefigaro.fr`) | `lefigaro.py` | 2253 | B | S | - |  |
| 151 | iheart (`iheart.com`) | `iheart.py` | 2293 | B | S | - |  |
| 152 | lastfm (`last.fm`) | `lastfm.py` | 2427 | A | S | - |  |
| 153 | senategov (`senate.gov`) | `senategov.py` | 2440 | D | M | m3u8 |  |
| 154 | inc (`inc.com`) | `inc.py` | 2470 | A | S | - |  |
| 155 | heise (`heise.de`) | `heise.py` | 2518 | D | M | m3u8 |  |
| 156 | rockstargames (`rockstargames.com`) | `rockstargames.py` | 2592 | B | S | - |  |
| 157 | ccc (`ccc.de`) | `ccc.py` | 2598 | B | S | - |  |
| 158 | hollywoodreporter (`hollywoodreporter.com`) | `hollywoodreporter.py` | 2608 | D | S | m3u8 |  |
| 159 | fifa (`fifa.com`) | `fifa.py` | 2640 | C | S | m3u8 |  |
| 160 | olympics (`olympics.com`) | `olympics.py` | 2659 | B | M | m3u8 |  |
| 161 | faz (`faz.net`) | `faz.py` | 2776 | A | S | - |  |
| 162 | rtnews (`rt.com`) | `rtnews.py` | 2831 | D | M | m3u8 |  |
| 163 | gamespot (`gamespot.com`) | `gamespot.py` | 2860 | D | S | m3u8,mpd |  |
| 164 | toutiao (`toutiao.com`) | `toutiao.py` | 2896 | C | S | - | login paths exist |
| 165 | alura (`alura.com.br`) | `alura.py` | 3003 | B | M | m3u8 |  |
| 166 | rottentomatoes (`rottentomatoes.com`) | `rottentomatoes.py` | 3024 | D | S | m3u8 |  |
| 167 | aenetworks (`history.com`) | `aenetworks.py` | 3049 | B | L | m3u8 |  |
| 168 | nfl (`nfl.com`) | `nfl.py` | 3138 | C | M | m3u8 | login paths exist |
| 169 | tmz (`tmz.com`) | `tmz.py` | 3166 | A | M | - |  |
| 170 | rtve (`rtve.es`) | `rtve.py` | 3240 | C | M | m3u8,mpd |  |
| 171 | nobelprize (`nobelprize.org`) | `nobelprize.py` | 3268 | A | S | - |  |
| 172 | lenta (`lenta.ru`) | `lenta.py` | 3300 | A | S | - |  |
| 173 | laracasts (`laracasts.com`) | `laracasts.py` | 3331 | A | S | - | login paths exist |
| 174 | formula1 (`formula1.com`) | `formula1.py` | 3350 | A | S | - |  |
| 175 | cbssports (`cbssports.com`) | `cbssports.py` | 3367 | B | S | m3u8 |  |
| 176 | orf (`orf.at`) | `orf.py` | 3379 | B | L | m3u8,mpd |  |
| 177 | nzherald (`nzherald.co.nz`) | `nzherald.py` | 3397 | B | S | - |  |
| 178 | ndr (`ndr.de`) | `ndr.py` | 3462 | B | L | m3u8 |  |
| 179 | berufetv (`arbeitsagentur.de`) | `berufetv.py` | 3508 | B | S | m3u8 |  |
| 180 | nate (`nate.com`) | `nate.py` | 3521 | B | S | - |  |
| 181 | mux (`mux.com`) | `mux.py` | 3577 | D | S | m3u8 |  |
| 182 | nosnl (`nos.nl`) | `nosnl.py` | 3695 | D | S | m3u8 |  |
| 183 | ustream (`ustream.tv`) | `ustream.py` | 3733 | B | M | m3u8 |  |
| 184 | redbulltv (`redbull.com`) | `redbulltv.py` | 3780 | B | M | m3u8 |  |
| 185 | bostonglobe (`bostonglobe.com`) | `bostonglobe.py` | 3836 | A | S | - |  |
| 186 | tubitv (`tubitv.com`) | `tubitv.py` | 3866 | D | M | m3u8,mpd | adult site, deprioritized |
| 187 | rte (`rte.ie`) | `rte.py` | 3867 | B | M | m3u8 |  |
| 188 | francaisfacile (`rfi.fr`) | `francaisfacile.py` | 3876 | A | S | - |  |
| 189 | udn (`udn.com`) | `udn.py` | 3948 | D | S | m3u8 |  |
| 190 | tass (`tass.ru`) | `tass.py` | 3962 | A | S | - |  |
| 191 | rbgtum (`tum.de`) | `rbgtum.py` | 4019 | B | S | m3u8 |  |
| 192 | ixigua (`ixigua.com`) | `ixigua.py` | 4024 | A | S | - |  |
| 193 | radiofrance (`radiofrance.fr`) | `radiofrance.py` | 4061 | B | L | m3u8 |  |
| 194 | thestar (`thestar.com`) | `thestar.py` | 4095 | D | S | m3u8 |  |
| 195 | skyit (`sky.it`) | `skyit.py` | 4208 | B | M | m3u8 |  |
| 196 | spreaker (`spreaker.com`) | `spreaker.py` | 4388 | B | M | - | **PORTED batch 1: rs/src/extractor/spreaker** |
| 197 | huya (`huya.com`) | `huya.py` | 4454 | B | M | m3u8 |  |
| 198 | kompas (`kompas.com`) | `kompas.py` | 4511 | A | S | - |  |
| 199 | vrt (`vrt.be`) | `vrt.py` | 4657 | B | L | m3u8,mpd | login paths exist |
| 200 | foxsports (`foxsports.com`) | `foxsports.py` | 4680 | B | S | m3u8 |  |
| 201 | telegraaf (`telegraaf.nl`) | `telegraaf.py` | 4734 | B | S | m3u8,mpd |  |
| 202 | tunein (`tunein.com`) | `tunein.py` | 4751 | B | M | m3u8 |  |
| 203 | drbonanza (`dr.dk`) | `drbonanza.py` | 4769 | D | S | m3u8 |  |
| 204 | arte (`arte.tv`) | `arte.py` | 4848 | B | M | m3u8 |  |
| 205 | cbs (`cbs.com`) | `cbs.py` | 4879 | D | M | m3u8 | adult site, deprioritized |
| 206 | twentymin (`20min.ch`) | `twentymin.py` | 4911 | B | S | - |  |
| 207 | afreecatv (`sooplive.com`) | `afreecatv.py` | 4917 | B | L | m3u8 | login paths exist |
| 208 | ntvcojp (`ntv.co.jp`) | `ntvcojp.py` | 4934 | A | S | - |  |
| 209 | musescore (`musescore.com`) | `musescore.py` | 5047 | B | S | - |  |
| 210 | mediaset (`mediaset.it`) | `mediaset.py` | 5058 | B | M | m3u8 |  |
| 211 | sejmpl (`redcdn.pl`) | `sejmpl.py` | 5063 | C | M | - |  |
| 212 | tf1 (`tf1.fr`) | `tf1.py` | 5127 | B | S | m3u8 |  |
| 213 | lecture2go (`uni-hamburg.de`) | `lecture2go.py` | 5199 | D | S | m3u8 |  |
| 214 | allocine (`allocine.fr`) | `allocine.py` | 5207 | B | S | - |  |
| 215 | peloton (`onepeloton.com`) | `peloton.py` | 5262 | B | M | m3u8 | login paths exist |
| 216 | reverbnation (`reverbnation.com`) | `reverbnation.py` | 5315 | B | S | - |  |
| 217 | breitbart (`breitbart.com`) | `breitbart.py` | 5366 | D | S | m3u8 |  |
| 218 | hgtv (`hgtv.com`) | `hgtv.py` | 5381 | A | S | - |  |
| 219 | bundestag (`bundestag.de`) | `bundestag.py` | 5400 | B | S | m3u8 |  |
| 220 | bleacherreport (`bleacherreport.com`) | `bleacherreport.py` | 5486 | B | S | - |  |
| 221 | mgtv (`mgtv.com`) | `mgtv.py` | 5505 | B | M | m3u8 |  |
| 222 | rtlnl (`rtl.nl`) | `rtlnl.py` | 5517 | B | M | m3u8 |  |
| 223 | nzz (`nzz.ch`) | `nzz.py` | 5599 | A | S | - |  |
| 224 | cam4 (`cam4.com`) | `cam4.py` | 5639 | B | S | m3u8 |  |
| 225 | groupon (`groupon.com`) | `groupon.py` | 5727 | A | S | - |  |
| 226 | redbee (`rtbf.be`) | `redbee.py` | 5817 | B | M | m3u8,mpd | login paths exist |
| 227 | megaphone (`megaphone.fm`) | `megaphone.py` | 5887 | A | S | - |  |
| 228 | skylinewebcams (`skylinewebcams.com`) | `skylinewebcams.py` | 5895 | D | S | m3u8 |  |
| 229 | cgtn (`cgtn.com`) | `cgtn.py` | 5899 | D | S | m3u8 |  |
| 230 | bandlab (`bandlab.com`) | `bandlab.py` | 5941 | B | M | - | **PORTED batch 1: rs/src/extractor/bandlab** |
| 231 | epoch (`theepochtimes.com`) | `epoch.py` | 6032 | D | S | m3u8 |  |
| 232 | firsttv (`1tv.ru`) | `firsttv.py` | 6111 | B | M | m3u8,mpd |  |
| 233 | camsoda (`camsoda.com`) | `camsoda.py` | 6176 | B | S | m3u8 |  |
| 234 | theplatform (`theplatform.com`) | `theplatform.py` | 6202 | C | M | m3u8 |  |
| 235 | telecinco (`telecinco.es`) | `telecinco.py` | 6300 | B | M | m3u8 |  |
| 236 | ivoox (`ivoox.com`) | `ivoox.py` | 6366 | B | S | - |  |
| 237 | anvato (`lura.live`) | `anvato.py` | 6447 | C | M | m3u8 |  |
| 238 | theintercept (`theintercept.com`) | `theintercept.py` | 6625 | A | S | - |  |
| 239 | truth (`truthsocial.com`) | `truth.py` | 6657 | B | S | - |  |
| 240 | kth (`kth.se`) | `kth.py` | 6658 | A | S | - |  |
| 241 | onefootball (`onefootball.com`) | `onefootball.py` | 6787 | D | S | m3u8 |  |
| 242 | gazeta (`gazeta.ru`) | `gazeta.py` | 6790 | A | S | - |  |
| 243 | ivideon (`ivideon.com`) | `ivideon.py` | 6832 | A | S | - |  |
| 244 | pornoxo (`pornoxo.com`) | `pornoxo.py` | 6849 | A | S | - | adult site, deprioritized |
| 245 | matchtv (`matchtv.ru`) | `matchtv.py` | 6873 | D | S | m3u8 |  |
| 246 | videa (`videa.hu`) | `videa.py` | 7022 | A | M | - |  |
| 247 | beatport (`beatport.com`) | `beatport.py` | 7044 | A | S | - |  |
| 248 | simplecast (`simplecast.com`) | `simplecast.py` | 7216 | B | M | - | **PORTED batch 1: rs/src/extractor/simplecast** |
| 249 | museai (`muse.ai`) | `museai.py` | 7230 | D | S | m3u8,mpd |  |
| 250 | gopro (`gopro.com`) | `gopro.py` | 7377 | B | S | - |  |
| 251 | vidyard (`vidyard.com`) | `vidyard.py` | 7413 | B | M | m3u8 | **PORTED batch 1: rs/src/extractor/vidyard** |
| 252 | twitcasting (`twitcasting.tv`) | `twitcasting.py` | 7414 | B | M | m3u8 | login paths exist |
| 253 | yandexdisk (`yadi.sk`) | `yandexdisk.py` | 7564 | B | S | m3u8 |  |
| 254 | tube8 (`tube8.com`) | `tube8.py` | 7625 | C | M | - | **skipped:** yt-dlp marks `Tube8IE._WORKING = False` (site broken upstream, last touched in a bulk change) |
| 255 | eroprofile (`eroprofile.com`) | `eroprofile.py` | 7664 | A | S | - | login paths exist |
| 256 | kenh14 (`kenh14.vn`) | `kenh14.py` | 7688 | B | M | m3u8,mpd |  |
| 257 | boosty (`boosty.to`) | `boosty.py` | 7953 | B | M | m3u8,mpd | login paths exist |
| 258 | n1 (`nova.rs`) | `n1.py` | 7998 | D | M | m3u8 |  |
| 259 | tvp (`tvp.pl`) | `tvp.py` | 8137 | B | L | m3u8,mpd |  |
| 260 | tviplayer (`iol.pt`) | `tviplayer.py` | 8190 | D | S | m3u8 |  |
| 261 | embedly (`embedly.com`) | `embedly.py` | 8347 | A | S | - |  |
| 262 | metacritic (`metacritic.com`) | `metacritic.py` | 8475 | A | S | - |  |
| 263 | zeenews (`india.com`) | `zeenews.py` | 8493 | D | S | m3u8 |  |
| 264 | ilpost (`ilpost.it`) | `ilpost.py` | 8953 | B | S | - |  |
| 265 | cspan (`c-span.org`) | `cspan.py` | 9299 | B | M | m3u8 |  |
| 266 | ntvru (`ntv.ru`) | `ntvru.py` | 9460 | D | M | m3u8,mpd |  |
| 267 | motorsport (`motorsport.com`) | `motorsport.py` | 9469 | A | S | - |  |
| 268 | tweakers (`tweakers.net`) | `tweakers.py` | 10278 | B | S | - |  |
| 269 | omnyfm (`omny.fm`) | `omnyfm.py` | 10334 | B | M | - |  |
| 270 | infoq (`infoq.com`) | `infoq.py` | 10395 | C | S | - |  |
| 271 | netapp (`netapp.com`) | `netapp.py` | 10449 | B | S | - |  |
| 272 | r7 (`r7.com`) | `r7.py` | 10634 | B | S | m3u8 |  |
| 273 | liputan6 (`liputan6.com`) | `liputan6.py` | 10705 | A | S | - |  |
| 274 | getcourseru (`getcourse.ru`) | `getcourseru.py` | 10991 | C | M | m3u8 |  |
| 275 | bitmovin (`bitmovin.com`) | `bitmovin.py` | 11306 | B | S | m3u8 |  |
| 276 | eplus (`eplus.jp`) | `eplus.py` | 11350 | B | M | m3u8 | login paths exist |
| 277 | unistra (`unistra.fr`) | `unistra.py` | 11405 | A | S | - |  |
| 278 | democracynow (`democracynow.org`) | `democracynow.py` | 11454 | A | S | - |  |
| 279 | golem (`golem.de`) | `golem.py` | 11475 | A | S | - |  |
| 280 | ccma (`3cat.cat`) | `ccma.py` | 11706 | B | M | mpd |  |
| 281 | gamejolt (`gamejolt.com`) | `gamejolt.py` | 11761 | B | L | m3u8,mpd |  |
| 282 | bundesliga (`bundesliga.com`) | `bundesliga.py` | 11796 | A | S | - |  |
| 283 | agora (`wyborcza.pl`) | `agora.py` | 11831 | C | M | mpd |  |
| 284 | mediastream (`mdstrm.com`) | `mediastream.py` | 11878 | D | M | m3u8,mpd |  |
| 285 | screen9 (`su.se`) | `screen9.py` | 11883 | D | S | m3u8 |  |
| 286 | comedycentral (`cc.com`) | `comedycentral.py` | 11913 | D | S | m3u8 |  |
| 287 | bpb (`bpb.de`) | `bpb.py` | 12000 | A | M | - |  |
| 288 | aeonco (`aeon.co`) | `aeonco.py` | 12126 | A | S | - |  |
| 289 | freesound (`freesound.org`) | `freesound.py` | 12137 | A | S | - |  |
| 290 | rtp (`rtp.pt`) | `rtp.py` | 12199 | B | M | m3u8,mpd |  |
| 291 | playerfm (`player.fm`) | `playerfm.py` | 12271 | B | S | - |  |
| 292 | peekvids (`playvids.com`) | `peekvids.py` | 12425 | B | M | - |  |
| 293 | fancode (`fancode.com`) | `fancode.py` | 12428 | B | M | - | login paths exist |
| 294 | ceskatelevize (`ceskatelevize.cz`) | `ceskatelevize.py` | 12453 | B | M | m3u8,mpd |  |
| 295 | iwara (`iwara.tv`) | `iwara.py` | 12471 | B | M | - | login paths exist |
| 296 | bfi (`bfi.org.uk`) | `bfi.py` | 12801 | A | S | - |  |
| 297 | nascar (`nascar.com`) | `nascar.py` | 12815 | D | S | m3u8 |  |
| 298 | nfhsnetwork (`nfhsnetwork.com`) | `nfhsnetwork.py` | 13019 | B | S | m3u8 |  |
| 299 | art19 (`art19.com`) | `art19.py` | 13125 | B | M | - |  |
| 300 | mediaite (`mediaite.com`) | `mediaite.py` | 13241 | B | S | - |  |
| 301 | lrt (`lrt.lt`) | `lrt.py` | 13328 | B | M | m3u8 |  |
| 302 | tv24ua (`24tv.ua`) | `tv24ua.py` | 13408 | D | S | m3u8 |  |
| 303 | kuwo (`kuwo.cn`) | `kuwo.py` | 13649 | A | M | - |  |
| 304 | screencastify (`screencastify.com`) | `screencastify.py` | 13659 | B | S | m3u8,mpd |  |
| 305 | cda (`cda.pl`) | `cda.py` | 13798 | C | M | m3u8,mpd | login paths exist |
| 306 | manyvids (`manyvids.com`) | `manyvids.py` | 14020 | B | S | m3u8 |  |
| 307 | packtpub (`packtpub.com`) | `packtpub.py` | 14112 | B | M | - | login paths exist |
| 308 | err (`err.ee`) | `err.py` | 14113 | B | M | m3u8,mpd |  |
| 309 | tubetugraz (`tugraz.at`) | `tubetugraz.py` | 14187 | B | M | m3u8,mpd |  |
| 310 | gab (`gab.com`) | `gab.py` | 14192 | B | S | - |  |
| 311 | sverigesradio (`sverigesradio.se`) | `sverigesradio.py` | 14207 | B | S | - |  |
| 312 | gotostage (`gotostage.com`) | `gotostage.py` | 14286 | B | S | - |  |
| 313 | rts (`rts.ch`) | `rts.py` | 14357 | B | M | m3u8 |  |
| 314 | npo (`npo.nl`) | `npo.py` | 14569 | B | L | m3u8,mpd |  |
| 315 | podomatic (`podomatic.com`) | `podomatic.py` | 14681 | A | S | - |  |
| 316 | tv5mondeplus (`tv5monde.com`) | `tv5mondeplus.py` | 14740 | B | M | m3u8,mpd |  |
| 317 | podchaser (`podchaser.com`) | `podchaser.py` | 15004 | B | S | - |  |
| 318 | wwe (`wwe.com`) | `wwe.py` | 15046 | D | S | m3u8 |  |
| 319 | myvidster (`myvidster.com`) | `myvidster.py` | 15176 | A | S | - |  |
| 320 | elonet (`finna.fi`) | `elonet.py` | 15216 | D | S | m3u8,mpd |  |
| 321 | maariv (`maariv.co.il`) | `maariv.py` | 15220 | B | S | m3u8 |  |
| 322 | walla (`walla.co.il`) | `walla.py` | 15345 | A | S | - |  |
| 323 | subsplash (`subsplash.com`) | `subsplash.py` | 15438 | B | M | m3u8 |  |
| 324 | visir (`visir.is`) | `visir.py` | 15518 | D | S | m3u8 |  |
| 325 | rentv (`ren.tv`) | `rentv.py` | 15683 | D | S | m3u8 |  |
| 326 | sbscokr (`sbs.co.kr`) | `sbscokr.py` | 15763 | B | M | m3u8 |  |
| 327 | pgatour (`pgatour.com`) | `pgatour.py` | 15842 | D | S | m3u8 |  |
| 328 | canalc2 (`u-strasbg.fr`) | `canalc2.py` | 16233 | A | S | - |  |
| 329 | weverse (`weverse.io`) | `weverse.py` | 16335 | C | L | m3u8 |  |
| 330 | cracked (`cracked.com`) | `cracked.py` | 16358 | A | S | - |  |
| 331 | gettr (`gettr.com`) | `gettr.py` | 16452 | B | M | m3u8 |  |
| 332 | giantbomb (`giantbomb.com`) | `giantbomb.py` | 16521 | D | S | m3u8 |  |
| 333 | listennotes (`listennotes.com`) | `listennotes.py` | 16553 | A | S | - |  |
| 334 | lifenews (`life.ru`) | `lifenews.py` | 16562 | D | M | m3u8 |  |
| 335 | voxmedia (`recode.net`) | `voxmedia.py` | 16614 | D | M | m3u8 |  |
| 336 | fivetv (`5-tv.ru`) | `fivetv.py` | 16683 | A | S | - |  |
| 337 | tvanouvelles (`tvanouvelles.ca`) | `tvanouvelles.py` | 16863 | A | S | - |  |
| 338 | moviepilot (`moviepilot.de`) | `moviepilot.py` | 17203 | A | S | - |  |
| 339 | thisoldhouse (`thisoldhouse.com`) | `thisoldhouse.py` | 17277 | C | M | - | login paths exist |
| 340 | polskieradio (`polskieradio.pl`) | `polskieradio.py` | 17668 | B | L | m3u8,mpd |  |
| 341 | arnes (`arnes.si`) | `arnes.py` | 17719 | B | S | - |  |
| 342 | jamendo (`jamendo.com`) | `jamendo.py` | 17737 | B | M | - | **PORTED batch 1: rs/src/extractor/jamendo** |
| 343 | iprima (`iprima.cz`) | `iprima.py` | 17787 | B | M | m3u8,mpd | login paths exist |
| 344 | nick (`nick.com`) | `nick.py` | 17804 | D | S | m3u8 |  |
| 345 | clipchamp (`clipchamp.com`) | `clipchamp.py` | 17867 | D | S | m3u8,mpd |  |
| 346 | ina (`ina.fr`) | `ina.py` | 17936 | B | S | - |  |
| 347 | showroomlive (`showroom-live.com`) | `showroomlive.py` | 18007 | B | S | m3u8 |  |
| 348 | jove (`jove.com`) | `jove.py` | 18114 | A | S | - |  |
| 349 | novaplay (`nova.bg`) | `novaplay.py` | 18260 | B | S | m3u8 |  |
| 350 | fathom (`fathom.video`) | `fathom.py` | 18320 | D | S | m3u8 |  |
| 351 | screencast (`screencast.com`) | `screencast.py` | 18490 | A | S | - |  |
| 352 | skynewsarabia (`skynewsarabia.com`) | `skynewsarabia.py` | 18598 | B | S | - |  |
| 353 | drtuber (`drtuber.com`) | `drtuber.py` | 18619 | B | S | - | adult site, deprioritized |
| 354 | epidemicsound (`epidemicsound.com`) | `epidemicsound.py` | 18840 | B | S | - |  |
| 355 | soundgasm (`soundgasm.net`) | `soundgasm.py` | 18964 | A | S | - |  |
| 356 | dfb (`dfb.de`) | `dfb.py` | 19014 | D | S | m3u8 |  |
| 357 | clubic (`clubic.com`) | `clubic.py` | 19125 | A | S | - |  |
| 358 | lsm (`lsm.lv`) | `lsm.py` | 19133 | D | M | m3u8 |  |
| 359 | txxx (`porntop.com`) | `txxx.py` | 19445 | B | M | - | adult site, deprioritized |
| 360 | megatvcom (`megatv.com`) | `megatvcom.py` | 19592 | D | M | m3u8 |  |
| 361 | israelnationalnews (`israelnationalnews.com`) | `israelnationalnews.py` | 19636 | B | S | - |  |
| 362 | glomex (`glomex.com`) | `glomex.py` | 19765 | B | M | m3u8 |  |
| 363 | ninenews (`9news.com.au`) | `ninenews.py` | 19911 | A | S | - |  |
| 364 | wykop (`wykop.pl`) | `wykop.py` | 20392 | B | M | - |  |
| 365 | adultswim (`adultswim.com`) | `adultswim.py` | 20622 | B | M | m3u8 |  |
| 366 | thisamericanlife (`thisamericanlife.org`) | `thisamericanlife.py` | 21026 | D | S | m3u8 |  |
| 367 | startv (`startv.com.tr`) | `startv.py` | 21136 | B | S | m3u8 |  |
| 368 | mir24tv (`mir24.tv`) | `mir24tv.py` | 21236 | D | S | m3u8 |  |
| 369 | vgtv (`bt.no`) | `vgtv.py` | 21484 | B | M | m3u8 |  |
| 370 | stv (`stv.tv`) | `stv.py` | 21635 | B | S | - |  |
| 371 | trtworld (`trtworld.com`) | `trtworld.py` | 22166 | D | S | m3u8 |  |
| 372 | pinkbike (`pinkbike.com`) | `pinkbike.py` | 22555 | A | S | - |  |
| 373 | ebaumsworld (`ebaumsworld.com`) | `ebaumsworld.py` | 22914 | A | S | - |  |
| 374 | taptap (`taptap.cn`) | `taptap.py` | 22948 | B | M | m3u8 |  |
| 375 | rozhlas (`rozhlas.cz`) | `rozhlas.py` | 23235 | B | M | m3u8,mpd |  |
| 376 | allstar (`allstar.gg`) | `allstar.py` | 23261 | B | M | - |  |
| 377 | telewebion (`telewebion.ir`) | `telewebion.py` | 23264 | B | S | m3u8 |  |
| 378 | melonvod (`melon.com`) | `melonvod.py` | 23898 | B | S | m3u8 |  |
| 379 | dvtv (`aktualne.cz`) | `dvtv.py` | 24143 | D | M | m3u8,mpd |  |
| 380 | c56 (`56.com`) | `c56.py` | 24152 | B | S | - |  |
| 381 | presstv (`presstv.ir`) | `presstv.py` | 24286 | A | S | - |  |
| 382 | angel (`angel.com`) | `angel.py` | 24318 | D | S | m3u8 |  |
| 383 | newspicks (`newspicks.com`) | `newspicks.py` | 24428 | D | S | m3u8 |  |
| 384 | veo (`veo.co`) | `veo.py` | 24471 | B | S | - |  |
| 385 | dreisat (`3sat.de`) | `dreisat.py` | 24528 | B | S | - |  |
| 386 | radiko (`radiko.jp`) | `radiko.py` | 24859 | D | M | m3u8 |  |
| 387 | noz (`noz.de`) | `noz.py` | 24927 | D | S | m3u8 |  |
| 388 | viu (`viu.com`) | `viu.py` | 24992 | B | L | m3u8 | login paths exist |
| 389 | webcaster (`webcaster.pro`) | `webcaster.py` | 25411 | D | S | m3u8 |  |
| 390 | bunnycdn (`bunnycdn.com`) | `bunnycdn.py` | 25470 | D | M | m3u8 |  |
| 391 | wimbledon (`wimbledon.com`) | `wimbledon.py` | 26057 | B | S | - |  |
| 392 | dhm (`dhm.de`) | `dhm.py` | 26403 | A | S | - |  |
| 393 | hearthisat (`hearthis.at`) | `hearthisat.py` | 26618 | B | S | - |  |
| 394 | fczenit (`fc-zenit.ru`) | `fczenit.py` | 26758 | B | S | - |  |
| 395 | internazionale (`internazionale.it`) | `internazionale.py` | 26838 | D | S | m3u8,mpd |  |
| 396 | vocaroo (`vocaroo.com`) | `vocaroo.py` | 27084 | A | S | - | **PORTED batch 1: rs/src/extractor/vocaroo** |
| 397 | telemundo (`telemundo.com`) | `telemundo.py` | 27738 | D | S | m3u8 |  |
| 398 | startrek (`startrek.com`) | `startrek.py` | 27874 | A | S | - |  |
| 399 | vtv (`vtv.vn`) | `vtv.py` | 29135 | D | S | m3u8 |  |
| 400 | hrefli (`href.li`) | `hrefli.py` | 29408 | A | S | - |  |
| 401 | hotnewhiphop (`hotnewhiphop.com`) | `hotnewhiphop.py` | 29603 | B | S | - |  |
| 402 | scrolller (`scrolller.com`) | `scrolller.py` | 29672 | B | S | - |  |
| 403 | skynewsau (`skynews.com.au`) | `skynewsau.py` | 30315 | B | S | - |  |
| 404 | performgroup (`performgroup.com`) | `performgroup.py` | 30329 | B | S | m3u8 |  |
| 405 | bet (`bet.com`) | `bet.py` | 30553 | C | S | m3u8 |  |
| 406 | ruv (`ruv.is`) | `ruv.py` | 30561 | B | M | m3u8 |  |
| 407 | fox9 (`fox9.com`) | `fox9.py` | 31123 | A | S | - |  |
| 408 | tv4 (`tv4.se`) | `tv4.py` | 31449 | B | S | m3u8,mpd |  |
| 409 | hrti (`hrt.hr`) | `hrti.py` | 31666 | B | M | m3u8 | login paths exist |
| 410 | radiozet (`radiozet.pl`) | `radiozet.py` | 32015 | B | S | - |  |
| 411 | digiteka (`ultimedia.com`) | `digiteka.py` | 32356 | B | S | m3u8 |  |
| 412 | vh1 (`vh1.com`) | `vh1.py` | 32360 | D | S | m3u8 |  |
| 413 | hytale (`hytale.com`) | `hytale.py` | 32382 | A | S | - |  |
| 414 | hypergryph (`hypergryph.com`) | `hypergryph.py` | 32681 | B | S | - |  |
| 415 | atresplayer (`atresplayer.com`) | `atresplayer.py` | 32874 | B | M | m3u8,mpd | login paths exist |
| 416 | ninenow (`9now.com.au`) | `ninenow.py` | 33264 | A | S | - |  |
| 417 | europeantour (`europeantour.com`) | `europeantour.py` | 33778 | A | S | - |  |
| 418 | viddler (`viddler.com`) | `viddler.py` | 34011 | B | S | - |  |
| 419 | viqeo (`viqeo.tv`) | `viqeo.py` | 34729 | A | S | - |  |
| 420 | tennistv (`tennistv.com`) | `tennistv.py` | 35069 | B | M | m3u8 | login paths exist |
| 421 | screencastomatic (`screencast-o-matic.com`) | `screencastomatic.py` | 35803 | A | S | - |  |
| 422 | crooksandliars (`crooksandliars.com`) | `crooksandliars.py` | 36337 | A | S | - |  |
| 423 | vtm (`vtm.be`) | `vtm.py` | 36362 | A | S | - | login paths exist |
| 424 | pr0gramm (`pr0gramm.com`) | `pr0gramm.py` | 36644 | B | M | - | login paths exist |
| 425 | teamtreehouse (`teamtreehouse.com`) | `teamtreehouse.py` | 36842 | A | S | - |  |
| 426 | trueid (`trueid.net`) | `trueid.py` | 36866 | B | S | m3u8,mpd |  |
| 427 | indavideo (`indavideo.hu`) | `indavideo.py` | 37723 | B | S | - |  |
| 428 | nts (`nts.live`) | `nts.py` | 37844 | D | S | m3u8 |  |
| 429 | threeqsdn (`3qsdn.com`) | `threeqsdn.py` | 38450 | B | M | m3u8,mpd |  |
| 430 | platzi (`platzi.com`) | `platzi.py` | 38514 | D | M | m3u8,mpd |  |
| 431 | bigo (`bigo.tv`) | `bigo.py` | 38667 | B | S | m3u8 |  |
| 432 | markiza (`markiza.sk`) | `markiza.py` | 39591 | B | S | m3u8 |  |
| 433 | acfun (`acfun.cn`) | `acfun.py` | 39605 | D | M | m3u8 |  |
| 434 | joj (`joj.sk`) | `joj.py` | 39746 | A | S | - |  |
| 435 | tele13 (`t13.cl`) | `tele13.py` | 40292 | D | S | m3u8 |  |
| 436 | abcotvs (`abcotvs.com`) | `abcotvs.py` | 40626 | B | S | m3u8 |  |
| 437 | sibnet (`sibnet.ru`) | `sibnet.py` | 40812 | A | S | - |  |
| 438 | nrl (`nrl.com`) | `nrl.py` | 40949 | D | S | m3u8 |  |
| 439 | caracoltv (`caracoltv.com`) | `caracoltv.py` | 41861 | B | S | m3u8 |  |
| 440 | pornbox (`pornbox.com`) | `pornbox.py` | 42137 | B | S | - | adult site, deprioritized; login paths exist |
| 441 | parler (`parler.com`) | `parler.py` | 42385 | B | S | - |  |
| 442 | lumni (`lumni.fr`) | `lumni.py` | 42477 | A | S | - |  |
| 443 | rcti (`rctiplus.com`) | `rcti.py` | 42702 | B | M | m3u8 |  |
| 444 | fourtube (`4tube.com`) | `fourtube.py` | 42732 | B | M | - | adult site, deprioritized |
| 445 | ku6 (`ku6.com`) | `ku6.py` | 43512 | B | S | - |  |
| 446 | tvc (`tvc.ru`) | `tvc.py` | 43875 | B | S | - |  |
| 447 | rds (`rds.ca`) | `rds.py` | 43962 | A | S | - |  |
| 448 | radioradicale (`radioradicale.it`) | `radioradicale.py` | 44508 | D | S | m3u8 |  |
| 449 | usanetwork (`usanetwork.com`) | `usanetwork.py` | 45848 | D | S | m3u8 |  |
| 450 | blerp (`blerp.com`) | `blerp.py` | 46488 | B | M | - |  |
| 451 | sexu (`sexu.com`) | `sexu.py` | 46492 | A | S | - | adult site, deprioritized |
| 452 | younow (`younow.com`) | `younow.py` | 46669 | B | M | m3u8 |  |
| 453 | podbayfm (`podbay.fm`) | `podbayfm.py` | 47100 | B | S | - |  |
| 454 | piksel (`baltimorecity.gov`) | `piksel.py` | 47585 | B | M | m3u8 |  |
| 455 | samplefocus (`samplefocus.com`) | `samplefocus.py` | 47810 | A | S | - |  |
| 456 | byutv (`byutv.org`) | `byutv.py` | 47845 | B | S | m3u8,mpd |  |
| 457 | mave (`mave.digital`) | `mave.py` | 48333 | B | M | - |  |
| 458 | sunporno (`sunporno.com`) | `sunporno.py` | 48821 | A | S | - | adult site, deprioritized |
| 459 | philharmoniedeparis (`philharmoniedeparis.fr`) | `philharmoniedeparis.py` | 50170 | B | S | m3u8 |  |
| 460 | cellebrite (`cellebrite.com`) | `cellebrite.py` | 51342 | A | S | - |  |
| 461 | craftsy (`craftsy.com`) | `craftsy.py` | 51924 | A | S | - | login paths exist |
| 462 | pornflip (`pornflip.com`) | `pornflip.py` | 52709 | D | S | mpd | adult site, deprioritized |
| 463 | rtl2 (`rtl2.de`) | `rtl2.py` | 53072 | B | S | m3u8 |  |
| 464 | meipai (`meipai.com`) | `meipai.py` | 54163 | D | S | m3u8 |  |
| 465 | mbn (`mbn.co.kr`) | `mbn.py` | 54870 | B | S | m3u8 |  |
| 466 | tv2hu (`tv2play.hu`) | `tv2hu.py` | 55087 | B | S | m3u8 |  |
| 467 | dropout (`dropout.tv`) | `dropout.py` | 55338 | A | M | - | login paths exist |
| 468 | ctsnews (`cts.com.tw`) | `ctsnews.py` | 56103 | B | S | - |  |
| 469 | alphaporno (`alphaporno.com`) | `alphaporno.py` | 57079 | A | S | - | adult site, deprioritized |
| 470 | wat (`wat.tv`) | `wat.py` | 58488 | B | S | m3u8,mpd |  |
| 471 | amara (`amara.org`) | `amara.py` | 60115 | B | S | - |  |
| 472 | eltrecetv (`eltrecetv.com.ar`) | `eltrecetv.py` | 60424 | D | S | m3u8 |  |
| 473 | umg (`universal-music.de`) | `umg.py` | 60559 | D | S | m3u8 |  |
| 474 | whowatch (`whowatch.tv`) | `whowatch.py` | 60870 | B | S | m3u8 |  |
| 475 | damtomo (`clubdam.com`) | `damtomo.py` | 61131 | D | S | m3u8 |  |
| 476 | audius (`audius.co`) | `audius.py` | 62508 | B | M | - | **PORTED batch 1: rs/src/extractor/audius** |
| 477 | goodgame (`goodgame.ru`) | `goodgame.py` | 62961 | B | S | m3u8 |  |
| 478 | godtube (`godtube.com`) | `godtube.py` | 64373 | A | S | - |  |
| 479 | nubilesporn (`nubiles-porn.com`) | `nubilesporn.py` | 64416 | A | S | - | adult site, deprioritized |
| 480 | slideslive (`slideslive.com`) | `slideslive.py` | 64486 | B | L | m3u8,mpd |  |
| 481 | qingting (`qtfm.cn`) | `qingting.py` | 65028 | A | S | - |  |
| 482 | folketinget (`ft.dk`) | `folketinget.py` | 65553 | A | S | - |  |
| 483 | sevenplus (`7plus.com.au`) | `sevenplus.py` | 65717 | B | S | - |  |
| 484 | ruutu (`nelonenmedia.fi`) | `ruutu.py` | 66576 | D | M | m3u8,mpd |  |
| 485 | safari (`safaribooksonline.com`) | `safari.py` | 66660 | B | M | - |  |
| 486 | shemaroome (`shemaroome.com`) | `shemaroome.py` | 68606 | C | S | m3u8 |  |
| 487 | teamcoco (`teamcoco.com`) | `teamcoco.py` | 68820 | B | M | m3u8 |  |
| 488 | tvo (`tvo.org`) | `tvo.py` | 69242 | B | M | - |  |
| 489 | thechosen (`thechosen.tv`) | `thechosen.py` | 70351 | B | S | m3u8,mpd |  |
| 490 | zaiko (`zaiko.io`) | `zaiko.py` | 70455 | B | S | m3u8 | login paths exist |
| 491 | idagio (`idagio.com`) | `idagio.py` | 71380 | B | M | - |  |
| 492 | charlierose (`charlierose.com`) | `charlierose.py` | 72598 | D | S | m3u8 |  |
| 493 | kukululive (`erinn.biz`) | `kukululive.py` | 72673 | D | S | m3u8 |  |
| 494 | xinpianchang (`xinpianchang.com`) | `xinpianchang.py` | 73125 | B | S | m3u8,mpd |  |
| 495 | s4c (`s4c.cymru`) | `s4c.py` | 73465 | B | S | m3u8 |  |
| 496 | lnk (`lnk.lt`) | `lnk.py` | 73959 | B | S | m3u8 |  |
| 497 | movingimage (`nls.uk`) | `movingimage.py` | 73971 | D | S | m3u8 |  |
| 498 | nowness (`nowness.com`) | `nowness.py` | 73988 | B | S | - |  |
| 499 | rudovideo (`rudo.video`) | `rudovideo.py` | 74287 | B | S | m3u8 |  |
| 500 | sportdeutschland (`sporteurope.tv`) | `sportdeutschland.py` | 74805 | B | M | m3u8 |  |
| 501 | puhutv (`puhutv.com`) | `puhutv.py` | 76062 | B | M | m3u8 |  |
| 502 | lcp (`lcp.fr`) | `lcp.py` | 78096 | D | S | m3u8 |  |
| 503 | toggle (`mewatch.sg`) | `toggle.py` | 78666 | B | M | m3u8,mpd |  |
| 504 | audimedia (`audi-mediacenter.com`) | `audimedia.py` | 79430 | B | S | m3u8 |  |
| 505 | digitalconcerthall (`digitalconcerthall.com`) | `digitalconcerthall.py` | 80465 | B | M | m3u8,mpd | login paths exist |
| 506 | brilliantpala (`brilliantpala.org`) | `brilliantpala.py` | 80471 | B | S | m3u8 | login paths exist |
| 507 | kankanews (`kankanews.com`) | `kankanews.py` | 80912 | C | S | - |  |
| 508 | screenrec (`screenrec.com`) | `screenrec.py` | 82509 | D | S | m3u8 |  |
| 509 | roosterteeth (`roosterteeth.com`) | `roosterteeth.py` | 83486 | B | M | m3u8 | login paths exist |
| 510 | clyp (`clyp.it`) | `clyp.py` | 83874 | B | S | - |  |
| 511 | btvplus (`btvplus.bg`) | `btvplus.py` | 84272 | B | S | m3u8 |  |
| 512 | gdcvault (`gdcvault.com`) | `gdcvault.py` | 84318 | A | M | - |  |
| 513 | masters (`masters.com`) | `masters.py` | 84647 | B | S | m3u8 |  |
| 514 | medialaan (`mychannels.video`) | `medialaan.py` | 90710 | B | M | m3u8 |  |
| 515 | hypem (`hypem.com`) | `hypem.py` | 95605 | B | S | - |  |
| 516 | academicearth (`academicearth.org`) | `academicearth.py` | 96019 | A | S | - |  |
| 517 | openrec (`openrec.tv`) | `openrec.py` | 96147 | B | L | m3u8 | login paths exist |
| 518 | filmon (`filmon.com`) | `filmon.py` | 96654 | B | M | m3u8 |  |
| 519 | la7 (`la7play.it`) | `la7.py` | 96694 | B | M | m3u8,mpd |  |
| 520 | adn (`animationdigitalnetwork.com`) | `adn.py` | 96778 | C | M | m3u8 | login paths exist |

## Skipped

Sites yt-dlp supports that do not suit a no-login download tool. Reasons come from yt-dlp's own flags (`_GEO_COUNTRIES`, login/DRM handling) plus manual review. They can be revisited if FrostWire adds cookie support.

| yt-dlp file | Tranco rank | Reason |
|---|---|---|
| `yahoo.py` | 462 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `ivi.py` | 737 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `nbc.py` | 867 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `patreon.py` | 925 | login/paywall |
| `youku.py` | 946 | login/geo |
| `cbc.py` | 1100 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `abc.py` | 1257 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `iqiyi.py` | 1960 | geo/login |
| `udemy.py` | 1969 | login/DRM |
| `itv.py` | 2847 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `dplay.py` | 2979 | geo broadcaster/login |
| `kinopoisk.py` | 3058 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `yle_areena.py` | 3314 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `wdr.py` | 3347 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `zdf.py` | 3439 | geo/login-gated |
| `ard.py` | 3484 | geo/login-gated |
| `hbo.py` | 4022 | pay-TV |
| `hotstar.py` | 4067 | DRM/geo |
| `nrk.py` | 4139 | geo/login-gated |
| `mdr.py` | 4302 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `drtv.py` | 4769 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `ximalaya.py` | 5282 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `svt.py` | 5429 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `tv2.py` | 5535 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `eurosport.py` | 5551 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `sonyliv.py` | 5839 | login/geo |
| `mtv.py` | 5898 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `radiocanada.py` | 6015 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `vidio.py` | 6047 | login/DRM |
| `rai.py` | 6122 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `rtvslo.py` | 6172 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `sbs.py` | 6400 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `smotrim.py` | 6502 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `abematv.py` | 6504 | login/geo pay TV |
| `pbs.py` | 6577 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `francetv.py` | 7784 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `mxplayer.py` | 8043 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `hse.py` | 11543 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `southpark.py` | 11913 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `tver.py` | 11946 | geo |
| `pluralsight.py` | 12997 | login |
| `canalplus.py` | 15938 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `ninecninemedia.py` | 22243 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `gaia.py` | 27248 | subscription |
| `litv.py` | 34306 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `jtbc.py` | 39925 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `vbox7.py` | 40019 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `streaks.py` | 42798 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `srgssr.py` | 48487 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `leeco.py` | 50718 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `ondemandkorea.py` | 51546 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `curiositystream.py` | 61890 | subscription |
| `fptplay.py` | 69559 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `bibeltv.py` | 78200 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `kika.py` | 80887 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `tvigle.py` | 95604 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `hungama.py` | 115666 | login/geo |
| `floatplane.py` | 186997 | subscription |
| `netzkino.py` | 227690 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `zan.py` | 242788 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `tfo.py` | 274384 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `tv5unis.py` | 568334 | geo-locked broadcaster (_GEO_COUNTRIES) |
| `croatianfilm.py` |  | geo-locked broadcaster (_GEO_COUNTRIES) |
| `hrfensehen.py` |  | geo-locked broadcaster (_GEO_COUNTRIES) |
| `nebula.py` |  | subscription |
| `nfb.py` |  | geo-locked broadcaster (_GEO_COUNTRIES) |
| `nhk.py` |  | geo-locked broadcaster (_GEO_COUNTRIES) |
| `tenplay.py` |  | geo-locked broadcaster (_GEO_COUNTRIES) |
| `zingmp3.py` |  | geo-locked broadcaster (_GEO_COUNTRIES) |

Also skipped by policy: Netflix, Disney+, Hulu, Amazon Prime Video, Spotify tracks, Apple Music (DRM, subscription). Mastodon instances are not in yt-dlp core.


## Batch 1 status (2026-11-29)

Landed in `rs/src/extractor/` (15 extractors, all with fixtures, offline tests and an `#[ignore]` live test): streamable, coub, bitchute, imgur, rumble, archiveorg, bandcamp, ted, okru, twitch_clips, mixcloud, bluesky, vimeo, medal, vidlii.

Checked and **not** ported in batch 1 because they do not work from a plain client today (reproduced with Python yt-dlp 2026.11.23 on the same machine):

| Site | Why |
|---|---|
| Reddit | `.json` answers 403 without a browser session (yt-dlp itself: "Account authentication is required") |
| 9GAG | Cloudflare challenge on `/v1/post` (needs TLS impersonation) |
| Dailymotion | The metadata endpoint (`player/metadata/video/ID`) works with a plain client, but the only stream is an HLS master on `cdndirector.dailymotion.com` that answers 403. What yt-dlp sends for it (`_extract_dailymotion_m3u8_formats_and_subtitles`): no Referer, no cookies, no special parameters; just 2 to 8 randomly named headers with random values (`_generate_blockbuster_headers`, documented as "randomize our HTTP header fingerprint in an attempt to bust HTTP Error 403 blockage"), and when that fails a retry with Chrome then Firefox TLS impersonation. So the 403 is a fingerprint block, not a missing header; working around it means evading bot detection, which is a maintainer decision, so it is not implemented (the extractor would only fall back to the bare manifest URL) |
| SoundCloud | client_id scraping works, but current tracks are HLS-only; goes with the m3u8 parser |
| Dumpert | `api-live.dumpert.nl` answers 403 to plain clients; yt-dlp's current route differs from the clone |
| Wistia / Newgrounds / IMDb / Audiomack / Telegram | yt-dlp's own live test failed on the sampled URLs (changed pages or 403) |

APIs that sit behind Cloudflare and reject browser User-Agents without a browser TLS fingerprint (Rumble embedJS, Mixcloud GraphQL) are called with `User-Agent: Telluride/49`, which works where Python yt-dlp currently gets 403.

## Batch 2 status (2026-11-29)

Also landed: soundcloud (tracks, sets, user pages: all, tracks, albums, sets, reposts, likes, spotlight; works with a plain client today although yt-dlp impersonates Chrome for them), peertube (videos, channels, accounts, playlists; 1290 instances), flickr, pinterest, rutube, twitch_vod (VODs, channel video lists), wikimedia, vidyard, jamendo, audius (tracks, playlists, profiles), bandlab, audioboom, spreaker (episodes, shows), simplecast, vocaroo. HLS/DASH manifests are expanded with `formats::m3u8/mpd` everywhere yt-dlp does.

Checked and not ported in batch 2 (reproduced with Python yt-dlp where noted):

| Site | Why |
|---|---|
| Dailymotion | the HLS master answers 403 to plain clients; yt-dlp works around it with randomised browser headers or TLS impersonation, which is bot-detection evasion we do not copy |
| Bilibili | needs request signing plus synthetic browser-fingerprint parameters (`dm_img_*`) and MD5; skipped for the same reason |
| Reddit | 403 without a browser session (yt-dlp too) |
| Odysee / LBRY | the `get` API call times out from this network (yt-dlp too) |
| Kick, Tumblr, Newgrounds, Gettr, Naver | 403, 404 or changed pages in yt-dlp's own live check |
| RedGifs | works, but adult-only; deprioritised on policy |
| Loom, Dropbox, CNN | need session POSTs, protobuf-style page decoding or per-request tokens; queued |
| Telegram, IMDb, Audiomack, 9GAG, Wistia, Dumpert, Likee | yt-dlp's own live check failed or Cloudflare |

## Batch 3 queue (in order)

1. Loom, Dropbox, CNN, Vevo-like publisher embeds (JW Player, Brightcove, Wistia once Wistia answers again)
2. Libsyn embeds, Reverbnation, hearthis.at, Acast, Megaphone (audio hosts FrostWire users meet)
3. Kick and Tumblr once their pages answer plain clients again
4. YouTube-adjacent aggregators (Invidious/Piped instances) only if the maintainer wants them
5. TikTok, Instagram, Facebook, X/Twitter stay last (class E)

## Batch 2 queue (kept for the record)

1. Dailymotion, SoundCloud, Reddit (needs cookies) once `formats::m3u8`/`mpd` are in `telluride-rs`; then expand the manifest-only formats of vimeo, ted, bluesky, medal, okru, mixcloud, rumble to real renditions
2. Twitch VODs and live (GraphQL access token + usher HLS)
3. Bilibili (WBI signing), Odysee/LBRY (JSON-RPC), PeerTube (instance API), Kick, Loom, Naver, Flickr, Tumblr, Pinterest
4. Wistia and Brightcove / JW Player embeds (they unlock hundreds of publisher sites)
5. TikTok, Instagram, Facebook, X/Twitter (class E, last)

## Batch 3 (2026-11-29, maintainer request)

xvideos (+ `#quickies`), xnxx, xhamster (+ embeds): `rs/src/extractor/xvideos`, `xnxx`, `xhamster` (xvideos and xnxx share the player parsing in `scrape::js_call_arg`; xhamster's URL cipher is cross-checked against yt-dlp by `tools/gen_xhamster_fixture.py`). xnxx is not in the ranked table: it is a sibling of xvideos in yt-dlp (`xnxx.py`, Tranco top 1000).
PornHub (user request, 2026-11-29): **PORTED: rs/src/extractor/pornhub** (videos, `-p` listings and playlists). The earlier 'geo/login-gated' skip was wrong: public videos extract with a plain client.

## KVS tube sites (2026-11-30, maintainer request)

JustPorn (`justporn.com/video/ID/slug/`, `/embed/ID`) was "Unsupported URL": its page's JSON-LD `contentUrl` has no extension and redirects to `/static/ip-limit.mp4`. The page runs KVS's `kt_player`, and so do hundreds of tube sites. **PORTED: rs/src/kvs.rs**, called first by the generic extractor: any page with `kt_player.js?v=` or the `kt_player.swf?v=` call gets its `flashvars` streams (`video_url`, `video_alt_url*`, `function/0/` links decoded with `license_code`). Verified live on justporn.com; the obfuscated path is verified against yt-dlp on a synthetic page only (no live site with `function/0/` links was at hand).
