//! JNI glue for Android: `com.frostwire.android.core.TellurideNative`.
//!
//! ```java
//! package com.frostwire.android.core;
//! public final class TellurideNative {
//!     static { System.loadLibrary("telluride"); }
//!     public static native String queryVideo(String pageUrl);     // JSON or null
//!     public static native String queryPlaylist(String pageUrl);  // JSON, error object on failure
//!     public static native String version();
//! }
//! ```
//!
//! Every entry point catches panics (the Android build uses `panic = "unwind"`,
//! profile `android-release`) and answers `null` instead of killing the app.

use crate::api;
use crate::http::UreqFetcher;
use jni::objects::{JClass, JString};
use jni::sys::jstring;
use jni::JNIEnv;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::OnceLock;

fn fetcher() -> &'static UreqFetcher {
    static FETCHER: OnceLock<UreqFetcher> = OnceLock::new();
    FETCHER.get_or_init(|| UreqFetcher::new(false))
}

fn read_string(env: &mut JNIEnv<'_>, s: &JString<'_>) -> Option<String> {
    env.get_string(s).ok().map(Into::into)
}

fn to_jstring(env: &mut JNIEnv<'_>, text: Option<String>) -> jstring {
    match text.and_then(|t| env.new_string(t).ok()) {
        Some(s) => s.into_raw(),
        None => std::ptr::null_mut(),
    }
}

fn guarded(
    env: &mut JNIEnv<'_>,
    url: &JString<'_>,
    f: impl FnOnce(&str) -> Option<String>,
) -> jstring {
    let result =
        read_string(env, url).and_then(|u| catch_unwind(AssertUnwindSafe(|| f(&u))).ok().flatten());
    to_jstring(env, result)
}

/// `static native String queryVideo(String pageUrl)`
#[no_mangle]
pub extern "system" fn Java_com_frostwire_android_core_TellurideNative_queryVideo<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    page_url: JString<'l>,
) -> jstring {
    guarded(&mut env, &page_url, |u| api::query_video_json(fetcher(), u))
}

/// `static native String queryPlaylist(String pageUrl)`
#[no_mangle]
pub extern "system" fn Java_com_frostwire_android_core_TellurideNative_queryPlaylist<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
    page_url: JString<'l>,
) -> jstring {
    guarded(&mut env, &page_url, |u| {
        Some(api::query_playlist_json(fetcher(), u))
    })
}

/// `static native String version()`
#[no_mangle]
pub extern "system" fn Java_com_frostwire_android_core_TellurideNative_version<'l>(
    mut env: JNIEnv<'l>,
    _class: JClass<'l>,
) -> jstring {
    to_jstring(&mut env, Some(api::version()))
}
