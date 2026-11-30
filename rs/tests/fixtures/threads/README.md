# Threads fixtures

`login_shell_page.html` is a trimmed copy of what a plain, logged-out request to a post URL returned on
2026-11-29: Threads' "Log in" page, with no post data.

`post_page.html` and `text_only_page.html` are **synthetic**: a page that carries the video cannot be
recorded without a login or browser impersonation. yt-dlp has no Threads extractor to copy field names
from, so the fixture uses the Instagram post shape that yt-dlp's `instagram.py` documents
(`video_versions`, `image_versions2`, `caption.text`, `user`, `taken_at`), which Threads shares.

- `real_video_post_page.html` is a real answer (recorded 2026-11-30, post
  `@raphkg/post/DgVaoRyAUa_`) cut down to its `<meta>` tags and the one `data-sjs` script
  that carries the post, with the signed CDN query values (`oh`, `_nc_ohc`, `efg`) and
  tokens replaced by `REDACTED`. Threads only sends the post data when the request carries
  yt-dlp's standard headers (`Accept: text/html...`, `Accept-Language`, `Sec-Fetch-Mode`);
  with a bare request (`Accept: */*`) the page has the same markup but no post data.
