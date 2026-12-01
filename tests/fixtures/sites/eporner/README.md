Eporner fixtures

- `page.html`: the real head (title, meta), the ld+json blocks and the player script lines of
  https://www.eporner.com/video-YNSm41ldw8s/she-s-worth-the-stretch/ recorded 2026-11-30 with the
  plain client; the rest of the 150 KB page is cut.
- `xhr.json`: the real `/xhr/video/YNSm41ldw8s` answer for that page's hash. The recorder's IP in
  the CDN URLs is replaced by 203.0.113.7; the ad, speed-test and heat-map blocks are cut.
- `no_hash.html`, `xhr_unavailable.json`: hand-built failure shapes (a page without the player,
  and the `available: false` answer yt-dlp turns into "Eporner said: <message>").
