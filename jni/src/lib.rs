//! JNI glue for Android: `com.frostwire.android.core.TellurideNative`.
//!
//! ```java
//! package com.frostwire.android.core;
//! public final class TellurideNative {
//!     static { System.loadLibrary("telluride_jni"); }
//!     public static native String queryVideo(String pageUrl);     // JSON, error object, or null
//!     public static native String queryPlaylist(String pageUrl);  // JSON, error object on failure
//!     public static native String version();
//!     public static native void init(String cacheDir, long jsMemoryLimitMb);
//!     public static native String warmUp();                       // YouTube player id or null
//! }
//! ```
//!
//! Every entry point catches panics (this crate builds with `panic = "unwind"`) and answers `null` instead of killing the app.

use jni::errors::LogErrorAndDefault;
use jni::objects::{JClass, JString};
use jni::{Env, EnvUnowned};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::OnceLock;
use telluride::api;
use telluride::http::UreqFetcher;

fn fetcher() -> &'static UreqFetcher {
    static FETCHER: OnceLock<UreqFetcher> = OnceLock::new();
    FETCHER.get_or_init(|| UreqFetcher::new(false))
}

fn read_string(env: &Env<'_>, s: &JString<'_>) -> Option<String> {
    s.try_to_string(env).ok()
}

/// A Java string, or the null string when there is no text or it cannot be created.
fn to_jstring<'l>(env: &mut Env<'l>, text: Option<String>) -> JString<'l> {
    match text.and_then(|t| JString::from_str(env, t).ok()) {
        Some(s) => s,
        None => JString::null(),
    }
}

fn guarded<'l>(
    env: &mut Env<'l>,
    url: &JString<'_>,
    f: impl FnOnce(&str) -> Option<String>,
) -> JString<'l> {
    let result =
        read_string(env, url).and_then(|u| catch_unwind(AssertUnwindSafe(|| f(&u))).ok().flatten());
    to_jstring(env, result)
}

/// `static native String queryVideo(String pageUrl)`: the video's JSON, or an error object.
#[no_mangle]
pub extern "system" fn Java_com_frostwire_android_core_TellurideNative_queryVideo<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    page_url: JString<'l>,
) -> JString<'l> {
    // A failure answers `{"type":"error","message":...}` (as queryPlaylist does), so the app can
    // say why nothing was found; null is left for a panic or an unreadable URL.
    env.with_env(|env| -> jni::errors::Result<JString<'l>> {
        Ok(guarded(env, &page_url, |u| {
            Some(api::query_video_answer(fetcher(), u).unwrap_or_else(|m| api::error_json(&m)))
        }))
    })
    .resolve::<LogErrorAndDefault>()
}

/// `static native String queryPlaylist(String pageUrl)`
#[no_mangle]
pub extern "system" fn Java_com_frostwire_android_core_TellurideNative_queryPlaylist<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    page_url: JString<'l>,
) -> JString<'l> {
    env.with_env(|env| -> jni::errors::Result<JString<'l>> {
        Ok(guarded(env, &page_url, |u| {
            Some(api::query_playlist_json(fetcher(), u))
        }))
    })
    .resolve::<LogErrorAndDefault>()
}

/// `static native String version()`
#[no_mangle]
pub extern "system" fn Java_com_frostwire_android_core_TellurideNative_version<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
) -> JString<'l> {
    env.with_env(|env| -> jni::errors::Result<JString<'l>> {
        Ok(to_jstring(env, Some(api::version())))
    })
    .resolve::<LogErrorAndDefault>()
}

/// `static native void init(String cacheDir, long jsMemoryLimitMb)`: one call at startup, before
/// the first query. `cacheDir` is where solved YouTube challenges are kept (an app has no `HOME`;
/// null or empty keeps the default); `jsMemoryLimitMb` caps the QuickJS heap (0 restores the
/// default of 256 MiB). Exceeding the cap makes `queryVideo` answer null instead of aborting.
#[no_mangle]
pub extern "system" fn Java_com_frostwire_android_core_TellurideNative_init<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
    cache_dir: JString<'l>,
    js_memory_limit_mb: jni::sys::jlong,
) {
    let dir = env
        .with_env(|env| -> jni::errors::Result<Option<String>> {
            Ok(if cache_dir.is_null() {
                None
            } else {
                read_string(env, &cache_dir)
            })
        })
        .resolve::<LogErrorAndDefault>();
    // Preprocessing a raw YouTube player peaks near 140 MiB and fails below that, for every query:
    // a smaller cap from the host is raised to the least that works (0 keeps the default).
    const RAW_PLAYER_MIN: usize = 192 * 1024 * 1024;
    let bytes = usize::try_from(js_memory_limit_mb)
        .unwrap_or(0)
        .saturating_mul(1024 * 1024);
    let bytes = if bytes == 0 {
        0
    } else {
        bytes.max(RAW_PLAYER_MIN)
    };
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(dir) = dir {
            telluride::js::set_cache_dir(dir);
        }
        telluride::js::set_default_memory_limit(bytes);
    }));
}

/// `static native String warmUp()`: solves the current YouTube player once so the first real
/// query finds it cached (see `telluride::api::warm_up`). Blocks for seconds on a cold cache: call
/// it from a background thread. Answers the player id, or null.
#[no_mangle]
pub extern "system" fn Java_com_frostwire_android_core_TellurideNative_warmUp<'l>(
    mut env: EnvUnowned<'l>,
    _class: JClass<'l>,
) -> JString<'l> {
    let id = catch_unwind(AssertUnwindSafe(|| api::warm_up(fetcher())))
        .ok()
        .flatten();
    env.with_env(|env| -> jni::errors::Result<JString<'l>> { Ok(to_jstring(env, id)) })
        .resolve::<LogErrorAndDefault>()
}
