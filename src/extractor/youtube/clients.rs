//! InnerTube client identities.
//!
//! The video website hands out different stream lists to different "clients" (the apps that talk to its
//! private InnerTube API). Most now demand a Proof-of-Origin token (PO token) that only a
//! real browser can mint; the two that still return plain downloadable URLs without a token
//! or a login are the ones yt-dlp enables by default and the ones we use:
//!
//! * `tv_samsung` (Samsung Tizen TV app): direct URLs, muxed itag 18, but every URL carries
//!   an `n` throttling challenge, so it needs the JS solver.
//! * `visionos` (Apple Vision Pro app): direct URLs with no `n` and no cipher, plus the HLS
//!   manifest; works with no JS engine at all.
//!
//! `web_embedded` is kept as the age-gate fallback, `ios_producer` (with it) for "made for
//! kids" videos, and `web` only for its page and listing continuations. Values (versions,
//! user agents, device fields) are ported from yt-dlp's `INNERTUBE_CLIENTS`
//! (`extractor/youtube/_base.py`); when the video website retires one the symptom is a client whose
//! answers are all `UNPLAYABLE` or 400, and the fix is a sync with yt-dlp.
//!
//! # Examples
//!
//! ```
//! use telluride::extractor::youtube::clients::{STREAM_CLIENTS, TV_SAMSUNG, VISIONOS};
//!
//! assert_eq!(STREAM_CLIENTS, &[VISIONOS, TV_SAMSUNG]);
//!
//! // A player request is a JSON POST carrying the client's identity.
//! let req = VISIONOS.player_request("dQw4w9WgXcQ", Some(20458), None);
//! assert!(req.url.starts_with("https://www.youtube.com/youtubei/v1/player"));
//! assert_eq!(req.headers.get("X-YouTube-Client-Name").map(String::as_str), Some("101"));
//! ```

use crate::http::{Request, USER_AGENT};
use serde_json::{json, Map, Value};

/// One InnerTube client identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Client {
    /// yt-dlp's name for it (`tv_samsung`), used in logs and `format_note`.
    pub name: &'static str,
    /// `clientName` of the context (`TVHTML5`).
    pub client_name: &'static str,
    /// `clientVersion` of the context.
    pub version: &'static str,
    /// Numeric client id sent as `X-YouTube-Client-Name`.
    pub id: u32,
    /// `userAgent`, when the client has its own.
    pub user_agent: Option<&'static str>,
    /// Extra `client` context fields (`deviceMake`, `osName`, ...).
    pub extra: &'static [(&'static str, &'static str)],
    /// Whether formats of this client may need the JS player (`n`/`sig`).
    pub needs_js_player: bool,
    /// Sends a third-party embed URL, as the embedded player does.
    pub embedded: bool,
}

/// Samsung Tizen TV: direct URLs, `n` challenge, no PO token.
pub const TV_SAMSUNG: Client = Client {
    name: "tv_samsung",
    client_name: "TVHTML5",
    version: "5.20260707",
    id: 7,
    user_agent: Some(
        "Mozilla/5.0 (SMART-TV; Linux; Tizen 2.4.0) AppleWebKit/538.1 (KHTML, like Gecko) \
         Version/2.4.0 TV Safari/538.1",
    ),
    extra: &[
        ("deviceMake", "Samsung"),
        ("deviceModel", "UKS9800"),
        ("osName", "Tizen"),
        ("osVersion", "2.4.0"),
    ],
    needs_js_player: true,
    embedded: false,
};

/// Apple Vision Pro: direct URLs, no `n`, no cipher, no PO token.
pub const VISIONOS: Client = Client {
    name: "visionos",
    client_name: "VISIONOS",
    version: "1.02",
    id: 101,
    user_agent: Some(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 15_7_3) AppleWebKit/605.1.15 (KHTML, like Gecko) \
         Version/26.0 Safari/605.1.15",
    ),
    extra: &[
        ("deviceMake", "Apple"),
        ("deviceModel", "RealityDevice17,1"),
        ("osName", "visionOS"),
        ("osVersion", "26.5.23O471"),
    ],
    needs_js_player: false,
    embedded: false,
};

/// The embedded player: the only client that may work for age-gated videos
/// without a login.
pub const WEB_EMBEDDED: Client = Client {
    name: "web_embedded",
    client_name: "WEB_EMBEDDED_PLAYER",
    version: "2.20260708.00.00",
    id: 56,
    user_agent: Some(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) \
         Version/15.5 Safari/605.1.15,gzip(gfe)",
    ),
    extra: &[],
    needs_js_player: true,
    embedded: true,
};

/// The iOS the video website Producer app: JS-free direct URLs (H.264 + AAC only). It is
/// yt-dlp's fallback for "made for kids" videos, which `visionos` refuses.
pub const IOS_PRODUCER: Client = Client {
    name: "ios_producer",
    client_name: "IOS_PRODUCER",
    version: "0.147.945",
    id: 92,
    user_agent: Some(
        "com.google.ios.youtubeproducer/0.147.945 (iPhone16,2; U; CPU iOS 18_3_2 like Mac OS X;)",
    ),
    extra: &[
        ("deviceMake", "Apple"),
        ("deviceModel", "iPhone16,2"),
        ("osName", "iPhone"),
        ("osVersion", "18.3.2.22D82"),
    ],
    needs_js_player: false,
    embedded: false,
};

/// The web client: used only for its page, never for streams (the video website now
/// serves it SABR-only, which needs a PO token).
pub const WEB: Client = Client {
    name: "web",
    client_name: "WEB",
    version: "2.20260708.00.00",
    id: 1,
    user_agent: None,
    extra: &[],
    needs_js_player: true,
    embedded: false,
};

/// The clients that produce downloadable formats, in priority order (the first to offer a
/// stream wins when several do).
pub const STREAM_CLIENTS: &[Client] = &[VISIONOS, TV_SAMSUNG];

/// Tried for age-gated videos.
pub const AGE_GATE_CLIENTS: &[Client] = &[WEB_EMBEDDED];

/// Tried for "made for kids" videos that the main clients refuse.
pub const KIDS_CLIENTS: &[Client] = &[IOS_PRODUCER, WEB_EMBEDDED];

/// Where API calls go.
pub const API_HOST: &str = "www.youtube.com";

impl Client {
    /// The `context` object of an InnerTube request: the client identity, English, UTC, and for
/// embedded clients a `thirdParty.embedUrl` (a placeholder host; the embedded player requires
/// some embedding page).
    pub fn context(&self) -> Value {
        let mut client = Map::new();
        client.insert("clientName".into(), json!(self.client_name));
        client.insert("clientVersion".into(), json!(self.version));
        for (k, v) in self.extra {
            client.insert((*k).into(), json!(v));
        }
        if let Some(ua) = self.user_agent {
            client.insert("userAgent".into(), json!(ua));
        }
        client.insert("hl".into(), json!("en"));
        client.insert("timeZone".into(), json!("UTC"));
        client.insert("utcOffsetMinutes".into(), json!(0));
        let mut ctx = Map::new();
        ctx.insert("client".into(), Value::Object(client));
        if self.embedded {
            ctx.insert(
                "thirdParty".into(),
                json!({ "embedUrl": "https://www.reddit.com/" }),
            );
        }
        Value::Object(ctx)
    }

    /// A POST to `youtubei/v1/<endpoint>` carrying this client's identity headers and, when known,
/// the visitor id the video website issued (which keeps requests out of bot checks).
    pub fn api_request(&self, endpoint: &str, body: &Value, visitor_data: Option<&str>) -> Request {
        let url = format!("https://{API_HOST}/youtubei/v1/{endpoint}?prettyPrint=false");
        let mut req = Request::post_json(url, &body.to_string())
            .header("X-YouTube-Client-Name", &self.id.to_string())
            .header("X-YouTube-Client-Version", self.version)
            .header("Origin", &format!("https://{API_HOST}"))
            .header("User-Agent", self.user_agent.unwrap_or(USER_AGENT))
            .header("Accept-Language", "en-US,en;q=0.5");
        if let Some(v) = visitor_data.filter(|v| !v.is_empty()) {
            req = req.header("X-Goog-Visitor-Id", v);
        }
        req
    }

    /// The `player` request for `video_id`.
    ///
    /// `sts` is the player's signature timestamp, so a cipher in the answer
    /// matches the player we will solve it with.
    pub fn player_request(
        &self,
        video_id: &str,
        sts: Option<u64>,
        visitor_data: Option<&str>,
    ) -> Request {
        let mut playback = Map::new();
        playback.insert("html5Preference".into(), json!("HTML5_PREF_WANTS"));
        if let Some(s) = sts {
            playback.insert("signatureTimestamp".into(), json!(s));
        }
        let body = json!({
            "context": self.context(),
            "videoId": video_id,
            "playbackContext": { "contentPlaybackContext": Value::Object(playback) },
            "contentCheckOk": true,
            "racyCheckOk": true,
        });
        self.api_request("player", &body, visitor_data)
    }
}
