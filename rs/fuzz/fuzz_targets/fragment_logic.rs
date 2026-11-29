#![no_main]
//! The parts of fragment downloading that read untrusted bytes: AES-128-CBC
//! decryption with PKCS#7 unpadding, `Content-Range` values, and turning any
//! parsed media playlist into a fragment plan. None may panic.
use libfuzzer_sys::fuzz_target;
use telluride::download::fragments::decrypt_aes128_cbc;
use telluride::download::hls::jobs_of;
use telluride::download::transfer::parse_content_range;
use telluride::formats::m3u8::parse_media;
use telluride::url::Url;

fuzz_target!(|data: &[u8]| {
    if data.len() >= 32 {
        let key: [u8; 16] = data[..16].try_into().unwrap();
        let iv: [u8; 16] = data[16..32].try_into().unwrap();
        let body = data[32..].to_vec();
        let n = body.len();
        if let Ok(plain) = decrypt_aes128_cbc(body, &key, &iv) {
            assert!(plain.len() < n, "unpadding always removes at least one byte");
        }
    }
    let text = String::from_utf8_lossy(data);
    let _ = parse_content_range(&text);
    if let Ok(base) = Url::parse("https://fuzz.example/dir/pl.m3u8") {
        if let Ok(pl) = parse_media(&text, &base) {
            let _ = jobs_of(&pl);
        }
    }
});
