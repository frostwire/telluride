# Instagram fixtures

`app_shell_page.html` is a trimmed copy of what a plain, logged-out request to a post URL
returned on 2026-11-29: Instagram's client-rendered shell, with no media in it.

The other pages are **synthetic**. A logged-out answer that carries the media cannot be
recorded without TLS impersonation or an account, neither of which Telluride does. They follow the
field names read in yt-dlp's `instagram.py` (commit da452a5): `xig_polaris_media` ->
`if_not_gated_logged_out` -> `video_versions`, `video_dash_manifest`, `carousel_media`.
`pk` is the numeric id of the shortcode `Chunk8-jurw`.
