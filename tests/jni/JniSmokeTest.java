import com.frostwire.android.core.TellurideNative;

/** Exercises the real JNI library from a JVM. Exits non-zero on the first failed check. */
public final class JniSmokeTest {
    private static int failures = 0;

    private static void check(boolean ok, String what) {
        System.out.println((ok ? "ok   " : "FAIL ") + what);
        if (!ok) failures++;
    }

    public static void main(String[] args) {
        String version = TellurideNative.version();
        check(version != null && version.contains("build 50"), "version() names the build: " + version);

        String cache = System.getProperty("java.io.tmpdir") + "/telluride-jni-smoke-cache";
        TellurideNative.init(cache, 128);
        TellurideNative.init(null, 0);
        TellurideNative.init("", 0);
        check(true, "init accepts a directory, null and empty, and a heap cap of 0");

        // A direct media URL needs no network: deterministic.
        String json = TellurideNative.queryVideo("https://cdn.example.com/a/clip.mp4");
        check(json != null && json.contains("\"url\":\"https://cdn.example.com/a/clip.mp4\""), "queryVideo(direct link) returns the format url");
        check(json != null && json.contains("\"extractor_key\":\"Generic\""), "queryVideo reports the generic extractor");

        // Percent-encoded whole URL, as the old Python API accepted.
        String decoded = TellurideNative.queryVideo("https%3A%2F%2Fcdn.example.com%2Fa%2Fclip.mp4");
        check(decoded != null && decoded.contains("clip.mp4"), "queryVideo decodes a percent-encoded URL");

        // Failure paths: an error object for a link that finds nothing, null only for a null argument,
        // never an exception or a crash.
        String video = TellurideNative.queryVideo("not a url");
        check(video != null && video.contains("\"type\":\"error\""), "queryVideo(garbage) is an error object");
        check(TellurideNative.queryVideo(null) == null, "queryVideo(null) is null");
        String playlist = TellurideNative.queryPlaylist("not a url");
        check(playlist != null && playlist.contains("\"type\":\"error\""), "queryPlaylist(garbage) is an error object");
        check(TellurideNative.queryPlaylist(null) == null, "queryPlaylist(null) is null");

        // Unicode survives the round trip.
        String uni = TellurideNative.queryVideo("https://cdn.example.com/%E6%97%A5%E6%9C%AC%E8%AA%9E.mp3");
        check(uni != null && uni.contains("日本語"), "unicode ids survive the JNI string round trip");

        // Many calls from several threads (the courier uses background handler threads).
        Thread[] ts = new Thread[8];
        final boolean[] ok = new boolean[ts.length];
        for (int i = 0; i < ts.length; i++) {
            final int n = i;
            ts[i] = new Thread(() -> {
                boolean all = true;
                for (int k = 0; k < 200; k++) {
                    String r = TellurideNative.queryVideo("https://cdn.example.com/t" + n + "/" + k + ".mp4");
                    all &= r != null && r.contains("/t" + n + "/" + k + ".mp4");
                }
                ok[n] = all;
            });
            ts[i].start();
        }
        for (Thread t : ts) {
            try { t.join(); } catch (InterruptedException e) { throw new RuntimeException(e); }
        }
        boolean all = true;
        for (boolean b : ok) all &= b;
        check(all, "8 threads x 200 calls all correct");

        System.out.println(failures == 0 ? "ALL OK" : failures + " FAILED");
        System.exit(failures == 0 ? 0 : 1);
    }
}
