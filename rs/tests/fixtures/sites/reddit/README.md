Reddit fixtures

- `zv89llsvexdz_hls.m3u8` and `zv89llsvexdz_dash.mpd` are real answers from v.redd.it
  (recorded 2026-11-30 with a plain client; these manifests need no login).
- Everything else is hand-built to the shape of Reddit's `.json` post API as yt-dlp
  reads it (`reddit.py`, commit da452a56): www.reddit.com refuses logged-out clients
  from the recording machine ("blocked by network security", and yt-dlp itself answers
  "Account authentication is required"), so a real post answer could not be recorded.
  Re-record with `tools/record_fixture.sh` from a logged-in session when possible.
