package com.frostwire.android.core;

/** The JNI surface of libtelluride_jni (see rs/jni/src/lib.rs). Copy into the Android app unchanged. */
public final class TellurideNative {
    static {
        System.loadLibrary("telluride_jni");
    }

    private TellurideNative() {}

    /** Metadata of the video at pageUrl as JSON, or null when extraction fails. */
    public static native String queryVideo(String pageUrl);

    /** Up to 50 playlist/channel entries as JSON; {"type":"error",...} on failure. */
    public static native String queryPlaylist(String pageUrl);

    /** e.g. "telluride-rs 52.0.0 (build 52)". */
    public static native String version();

    /** Sets the cache directory and caps the QuickJS heap in MiB (0 = the default, 256). */
    public static native void init(String cacheDir, long jsMemoryLimitMb);
}
