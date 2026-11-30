#![no_main]
//! The two decisions made on the first bytes of an answer: what a media link really serves
//! (`probe::classify`) and whether a refusal is Cloudflare's bot check
//! (`http::is_cloudflare_challenge`). Arbitrary bytes, headers and statuses: never a panic.
use libfuzzer_sys::fuzz_target;
use std::collections::BTreeMap;
use telluride::http::{is_cloudflare_challenge, Response};
use telluride::probe::{classify, is_refusal};

fuzz_target!(|data: &[u8]| {
    let status = u16::from_le_bytes([data.first().copied().unwrap_or(0), data.get(1).copied().unwrap_or(0)]) % 600;
    let rest = data.get(2..).unwrap_or(&[]);
    let (ct, body) = rest.split_at(rest.len().min(rest.first().map_or(0, |b| (*b as usize) % 64)));
    let content_type = String::from_utf8_lossy(ct);
    let _ = classify(Some(&content_type), body);
    let _ = classify(None, body);
    let _ = is_refusal(status);
    let mut headers = BTreeMap::new();
    headers.insert("cf-mitigated".to_string(), content_type.to_string());
    let _ = is_cloudflare_challenge(&Response {
        status,
        final_url: String::new(),
        headers,
        body: body.to_vec(),
    });
});
