//! The embedded JavaScript engine (QuickJS) and the player challenge solver.
//!
//! The site protects stream URLs with two puzzles whose solutions live in the
//! obfuscated `base.js` player: the `signatureCipher` scrambling (`sig`) and
//! the `n` throttling parameter. yt-dlp solves both by running a public-domain
//! bundle, yt-dlp-ejs (`src/js/*.min.js`, see `src/js/NOTICE`), over the player
//! text in a JS runtime. [`Solver`] does the same in-process, in a sandboxed
//! QuickJS runtime with a memory limit and an execution deadline, and
//! [`ChallengeCache`] remembers solved answers on disk so a warm run never
//! needs the 2-3 MB player at all.
//!
//! One runtime lives for one [`Solver::solve`] call (an extraction makes one
//! call for all its challenges), on a dedicated big-stack thread so a hostile
//! player can neither blow the caller's stack nor outlive the deadline.
//!
//! This module exists only with the `js` cargo feature (on by default). Everything in it is
//! deterministic and offline: the video website extractor
//! downloads the player through [`Fetcher`](crate::http::Fetcher) and hands the text here. The
//! pieces are:
//!
//! - [`Solver`], the sandboxed runtime, and its request/response types ([`ChallengeRequest`],
//!   [`ChallengeKind`], [`ChallengeResponse`], [`Solution`], [`PlayerInput`]);
//! - [`parse_output`] / [`parse_solution`], the validation of what the bundle printed (public so
//!   tests and fuzzing can feed hostile output);
//! - [`ChallengeCache`] and the cache-directory functions ([`set_cache_dir`],
//!   [`default_cache_dir`]): solved answers and preprocessed players are cached on disk, keyed by
//!   player id, so only the first query per player version pays for the 2-3 MB download and the
//!   ~2 s parse;
//! - the memory and deadline limits ([`MEMORY_LIMIT`], [`DEFAULT_DEADLINE`],
//!   [`set_default_memory_limit`]).
//!
//! # Examples
//!
//! Solving needs a real video website player, so this example is not run; it shows the shape of a
//! call:
//!
//! ```no_run
//! use std::time::Duration;
//! use telluride::js::{ChallengeKind, ChallengeRequest, Solver};
//!
//! # fn main() -> telluride::Result<()> {
//! let player_js = std::fs::read_to_string("base.js")?; // downloaded from the video website
//! let request = ChallengeRequest {
//!     kind: ChallengeKind::N,
//!     challenges: vec!["abcdefghijklmnop".to_string()],
//! };
//! let responses = Solver::new()
//!     .with_deadline(Duration::from_secs(10))
//!     .solve(&player_js, &[request])?;
//! match &responses[0] {
//!     Ok(answers) => println!("{answers:?}"),
//!     Err(solver_error) => eprintln!("{solver_error}"),
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Validating the bundle's output is pure and runs anywhere:
//!
//! ```
//! use telluride::js::parse_output;
//!
//! let stdout = r#"{"type":"result","responses":[{"type":"result","data":{"in":"out"}}]}"#;
//! let responses = parse_output(stdout, 1).unwrap();
//! assert_eq!(responses[0].as_ref().unwrap()["in"], "out");
//! assert!(parse_output("garbage", 1).is_err());
//! ```

use crate::error::{Error, Result};
use rquickjs::{Context, Function, Object, Runtime};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const LIB: &str = include_str!("js/lib.min.js");
const CORE: &str = include_str!("js/core.min.js");

/// Version of the embedded yt-dlp-ejs bundle; part of the key of anything
/// cached that only that bundle can read (preprocessed players).
pub const SOLVER_VERSION: &str = "0.9.0";
/// Default ceiling of the JS heap on desktop: a safety valve, not a target.
/// Solving a raw player peaks around 140 MiB, a preprocessed one around 80 MiB.
/// Low-memory hosts lower it with [`set_default_memory_limit`] or
/// `TELLURIDE_JS_MEMORY_MB`; exceeding it is an [`Error::Js`], never an abort.
pub const MEMORY_LIMIT: usize = 256 * 1024 * 1024;

static MEMORY_LIMIT_OVERRIDE: AtomicUsize = AtomicUsize::new(0);

/// Sets the process-wide default heap limit in bytes (0 restores the built-in
/// default). The JNI layer calls this once from the app's memory class.
pub fn set_default_memory_limit(bytes: usize) {
    MEMORY_LIMIT_OVERRIDE.store(bytes, Ordering::Relaxed);
}

/// The heap limit a new [`Solver`] gets: [`set_default_memory_limit`], else
/// `TELLURIDE_JS_MEMORY_MB`, else [`MEMORY_LIMIT`].
pub fn default_memory_limit() -> usize {
    let set = MEMORY_LIMIT_OVERRIDE.load(Ordering::Relaxed);
    if set > 0 {
        return set;
    }
    std::env::var("TELLURIDE_JS_MEMORY_MB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|mb| *mb > 0)
        .map_or(MEMORY_LIMIT, |mb| mb.saturating_mul(1024 * 1024))
}

/// How long a solve may run before the interpreter is interrupted.
pub const DEFAULT_DEADLINE: Duration = Duration::from_secs(30);
/// Native stack of the solver thread; meriyah (the JS parser in the bundle) recurses deeply on
/// big players, so the thread gets a generous stack of its own instead of the caller's.
const THREAD_STACK: usize = 64 * 1024 * 1024;
/// QuickJS's own JS stack limit, below [`THREAD_STACK`].
const JS_STACK: usize = 8 * 1024 * 1024;

/// Which puzzle a request carries: The site hides stream URLs behind two.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ChallengeKind {
    /// The `n` throttling parameter: left unsolved, the CDN throttles the download to a crawl.
    N,
    /// The `s` of a `signatureCipher`: without the solved signature the stream URL is refused.
    Sig,
}

impl ChallengeKind {
    /// The name the solver bundle uses (`n` / `sig`).
    ///
    /// # Examples
    ///
    /// ```
    /// use telluride::js::ChallengeKind;
    ///
    /// assert_eq!(ChallengeKind::N.as_str(), "n");
    /// assert_eq!(ChallengeKind::Sig.as_str(), "sig");
    /// ```
    pub fn as_str(self) -> &'static str {
        match self {
            ChallengeKind::N => "n",
            ChallengeKind::Sig => "sig",
        }
    }
}

/// A batch of challenges of one kind, answered together by one [`Solver::solve`] call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChallengeRequest {
    /// The kind of every challenge in the batch.
    pub kind: ChallengeKind,
    /// The challenge strings (for `sig`, `chr(0)..chr(len-1)`).
    pub challenges: Vec<String>,
}

/// What the solver answered for one [`ChallengeRequest`]: challenge -> answer,
/// or the solver's own error text. The outer [`Result`] of a solve covers the
/// *engine* failing; this one covers the *player* refusing a particular batch.
pub type ChallengeResponse = std::result::Result<BTreeMap<String, String>, String>;

/// The sandboxed solver. Cheap to build; holds only its limits.
///
/// Each [`solve`](Solver::solve) call starts a fresh QuickJS runtime on its own thread, with a
/// heap limit, a native-stack limit and an execution deadline enforced by an interrupt handler:
/// a hostile or broken player produces an [`Error::Js`], never a hang or an abort. The player
/// is evaluated with no I/O objects, only `console.log`.
#[derive(Debug, Clone)]
pub struct Solver {
    deadline: Duration,
    memory_limit: usize,
}

impl Default for Solver {
    fn default() -> Self {
        Solver {
            deadline: DEFAULT_DEADLINE,
            memory_limit: default_memory_limit(),
        }
    }
}

impl Solver {
    /// A solver with the default 30 s deadline and heap limit ([`default_memory_limit`]).
    pub fn new() -> Self {
        Self::default()
    }

    /// Overrides the execution deadline (tests and fuzzing use short ones). The default is
    /// [`DEFAULT_DEADLINE`].
    pub fn with_deadline(mut self, deadline: Duration) -> Self {
        self.deadline = deadline;
        self
    }

    /// Overrides the heap limit in bytes. The default is [`default_memory_limit`]. Exceeding it is
    /// an [`Error::Js`].
    pub fn with_memory_limit(mut self, bytes: usize) -> Self {
        self.memory_limit = bytes;
        self
    }

    /// Runs the solver bundle over `player_js` for all `requests`.
    ///
    /// Returns one [`ChallengeResponse`] per request, in order.
    ///
    /// # Errors
    /// [`Error::Js`] when the engine cannot start, the deadline or memory
    /// limit is hit, the player cannot be parsed, or the answer is malformed.
    pub fn solve(
        &self,
        player_js: &str,
        requests: &[ChallengeRequest],
    ) -> Result<Vec<ChallengeResponse>> {
        self.solve_player(&PlayerInput::Raw(player_js), false, requests)
            .map(|s| s.responses)
    }

    /// Like [`Solver::solve`], but the player may be an already preprocessed
    /// one (see [`Solution::preprocessed_player`]) and the preprocessed form
    /// of a raw player can be asked back with `want_preprocessed`.
    ///
    /// Running a preprocessed player skips meriyah's parse of the 2-3 MB
    /// script, the dominant cost of a cold solve.
    ///
    /// # Errors
    /// Same as [`Solver::solve`].
    pub fn solve_player(
        &self,
        player: &PlayerInput<'_>,
        want_preprocessed: bool,
        requests: &[ChallengeRequest],
    ) -> Result<Solution> {
        let (kind, text) = match player {
            PlayerInput::Raw(js) => ("player", *js),
            PlayerInput::Preprocessed(pre) => ("preprocessed", *pre),
        };
        // Everything but the multi-megabyte player travels as small JSON; the
        // player itself goes into the JS heap as one string, never through JSON.
        let mut meta = json!({
            "type": kind,
            "requests": requests
                .iter()
                .map(|r| json!({"type": r.kind.as_str(), "challenges": r.challenges}))
                .collect::<Vec<_>>(),
        });
        if kind == "player" {
            meta["output_preprocessed"] = json!(want_preprocessed);
        }
        let meta = meta.to_string();
        let key = if kind == "player" {
            "player"
        } else {
            "preprocessed_player"
        };
        let (deadline, limit) = (self.deadline, self.memory_limit);
        let stdout = std::thread::scope(|s| {
            std::thread::Builder::new()
                .name("telluride-js".into())
                .stack_size(THREAD_STACK)
                .spawn_scoped(s, move || run_bundle(&meta, key, text, deadline, limit))
                .map_err(|e| Error::Js(format!("cannot start the JS thread: {e}")))?
                .join()
                .map_err(|_| Error::Js("the JS thread panicked".into()))?
        })?;
        parse_solution(&stdout, requests.len())
    }
}

/// The player text handed to [`Solver::solve_player`]: either the raw `base.js` or the solver's
/// preprocessed form of it, which runs much faster.
#[derive(Debug, Clone, Copy)]
pub enum PlayerInput<'a> {
    /// The downloaded `base.js`.
    Raw(&'a str),
    /// The solver's own preprocessed form of a player.
    Preprocessed(&'a str),
}

/// What a solve returned: one answer per request and, when asked for, the preprocessed player to
/// cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Solution {
    /// One response per request, in order.
    pub responses: Vec<ChallengeResponse>,
    /// The preprocessed player, when it was asked for.
    pub preprocessed_player: Option<String>,
}

/// Evaluates the bundle in a fresh runtime and returns what it logged last (the bundle reports
/// by printing one JSON line). Distinguishes a deadline hit from other errors so the message tells
/// the user which limit was reached.
fn run_bundle(
    meta: &str,
    key: &str,
    player: &str,
    deadline: Duration,
    memory_limit: usize,
) -> Result<String> {
    let js = |e: rquickjs::Error| Error::Js(crate::util::truncate_for_log(&e.to_string(), 300));
    let rt = Runtime::new().map_err(js)?;
    rt.set_memory_limit(memory_limit);
    rt.set_max_stack_size(JS_STACK);
    let started = Instant::now();
    rt.set_interrupt_handler(Some(Box::new(move || started.elapsed() > deadline)));
    let ctx = Context::full(&rt).map_err(js)?;
    let logged: Rc<RefCell<Vec<String>>> = Rc::default();
    let sink = Rc::clone(&logged);
    let outcome: std::result::Result<(), String> = ctx.with(|ctx| {
        let cx = |e: rquickjs::Error| describe(&ctx, e);
        let console = Object::new(ctx.clone()).map_err(cx)?;
        let log = Function::new(ctx.clone(), move |line: String| {
            sink.borrow_mut().push(line);
        })
        .map_err(cx)?;
        console.set("log", log).map_err(cx)?;
        let globals = ctx.globals();
        globals.set("console", console).map_err(cx)?;
        globals.set("__telluride_meta", meta).map_err(cx)?;
        globals.set("__telluride_key", key).map_err(cx)?;
        globals.set("__telluride_player", player).map_err(cx)?;
        let script = format!(
            "{LIB}\n\
             function require(name) {{\n\
               const result = (lib?.lib ?? lib)[name];\n\
               if (!result) {{ throw `Missing library: ${{name}}`; }}\n\
               return result;\n\
             }}\n\
             if (typeof structuredClone !== \"function\") {{\n\
               globalThis.structuredClone = (x) => JSON.parse(JSON.stringify(x));\n\
             }}\n\
             {CORE}\n\
             const __parsed = JSON.parse(__telluride_meta);\n\
             __parsed[__telluride_key] = __telluride_player;\n\
             delete globalThis.__telluride_meta;\n\
             delete globalThis.__telluride_key;\n\
             delete globalThis.__telluride_player;\n\
             console.log(JSON.stringify(jsc.default(__parsed)));"
        );
        ctx.eval::<(), _>(script).map_err(cx)
    });
    let timed_out = started.elapsed() > deadline;
    match outcome {
        Ok(()) => logged
            .borrow()
            .last()
            .cloned()
            .ok_or_else(|| Error::Js("the solver printed nothing".into())),
        Err(_) if timed_out => Err(Error::Js(format!(
            "the solver exceeded its {} s deadline",
            deadline.as_secs_f32()
        ))),
        Err(m) => Err(Error::Js(crate::util::truncate_for_log(&m, 300))),
    }
}

/// An error's text, with the pending JS exception message when there is one.
fn describe(ctx: &rquickjs::Ctx<'_>, e: rquickjs::Error) -> String {
    if matches!(e, rquickjs::Error::Exception) {
        let caught = ctx.catch();
        if let Some(ex) = caught.as_exception() {
            return ex.message().unwrap_or_else(|| "JS exception".into());
        }
        if let Some(s) = caught.as_string().and_then(|s| s.to_string().ok()) {
            return s;
        }
    }
    e.to_string()
}

/// Turns the bundle's JSON answer into per-request responses (public so tests can feed it hostile output).
/// `expected` is the number of requests that were made; any other count is rejected so answers
/// can never be matched to the wrong request.
///
/// # Errors
/// [`Error::Js`] when the text is not the expected JSON, is an error object, or has the wrong shape.
pub fn parse_output(stdout: &str, expected: usize) -> Result<Vec<ChallengeResponse>> {
    parse_solution(stdout, expected).map(|s| s.responses)
}

/// [`parse_output`] plus the optional preprocessed player.
///
/// # Errors
/// Same as [`parse_output`].
pub fn parse_solution(stdout: &str, expected: usize) -> Result<Solution> {
    let v: Value = serde_json::from_str(stdout.trim())
        .map_err(|_| Error::Js("the solver answered with invalid JSON".into()))?;
    if v.get("type").and_then(Value::as_str) == Some("error") {
        let msg = v.get("error").and_then(Value::as_str).unwrap_or("unknown");
        return Err(Error::Js(crate::util::truncate_for_log(msg, 300)));
    }
    let responses = v
        .get("responses")
        .and_then(Value::as_array)
        .filter(|r| r.len() == expected)
        .ok_or_else(|| Error::Js("the solver returned the wrong number of responses".into()))?;
    Ok(Solution {
        responses: responses.iter().map(one_response).collect(),
        preprocessed_player: v
            .get("preprocessed_player")
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

/// One entry of `responses`: the solver's `data` map (non-string values are dropped) or its
/// own error text.
fn one_response(r: &Value) -> ChallengeResponse {
    if r.get("type").and_then(Value::as_str) == Some("error") {
        let msg = r.get("error").and_then(Value::as_str).unwrap_or("unknown");
        return Err(crate::util::truncate_for_log(msg, 300));
    }
    let data = r
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| "response without data".to_string())?;
    Ok(data
        .iter()
        .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
        .collect())
}

/// The directory set by [`set_cache_dir`]; a `Mutex` rather than an atomic because it is a path.
static CACHE_DIR_OVERRIDE: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Sets the process-wide cache directory, which wins over `$TELLURIDE_CACHE_DIR`
/// and the platform default; an empty path clears it. The JNI layer calls this
/// from the embedding app (FrostWire for Android), which has no `HOME`.
pub fn set_cache_dir(dir: impl Into<PathBuf>) {
    let dir = dir.into();
    let mut slot = CACHE_DIR_OVERRIDE.lock().unwrap_or_else(|e| e.into_inner());
    *slot = if dir.as_os_str().is_empty() {
        None
    } else {
        Some(dir)
    };
}

/// Where Telluride keeps its caches: [`set_cache_dir`] when called, else
/// `$TELLURIDE_CACHE_DIR` when set (the command line's way to name one), else
/// `~/.cache/telluride` on Linux,
/// `~/Library/Caches/com.frostwire.Telluride` on macOS and
/// `%LOCALAPPDATA%\Telluride\Cache` on Windows. `None` when no home exists.
pub fn default_cache_dir() -> Option<PathBuf> {
    if let Some(dir) = CACHE_DIR_OVERRIDE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        return Some(dir);
    }
    let var = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(dir) = var("TELLURIDE_CACHE_DIR") {
        Some(dir)
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Caches/com.frostwire.Telluride"))
    } else if cfg!(windows) {
        var("LOCALAPPDATA").map(|p| p.join("Telluride").join("Cache"))
    } else {
        var("XDG_CACHE_HOME")
            .or_else(|| var("HOME").map(|h| h.join(".cache")))
            .map(|p| p.join("telluride"))
    }
}

/// A tiny on-disk key/value store for solved challenges.
///
/// One small file per `(namespace, key)`, written through a temporary file and
/// an atomic rename so concurrent runs and crashes never leave a torn entry;
/// unreadable or corrupt entries read as misses. With no directory it is a
/// no-op, so a read-only home never breaks extraction.
///
/// Entries live in the cache directory, one JSON file per key, with `namespace` and `key` sanitized
/// to `[A-Za-z0-9._-]`, so a hostile player id cannot escape the directory.
///
/// # Examples
///
/// ```
/// use serde_json::json;
/// use telluride::js::ChallengeCache;
///
/// let dir = std::env::temp_dir().join(format!("telluride-doc-cache-{}", std::process::id()));
/// let cache = ChallengeCache::at(&dir);
/// assert_eq!(cache.load("n", "player123"), None);          // a miss
/// cache.store("n", "player123", &json!({"abc": "xyz"}));
/// assert_eq!(cache.load("n", "player123"), Some(json!({"abc": "xyz"})));
///
/// let off = ChallengeCache::disabled();                    // stores nothing, never fails
/// off.store("n", "k", &json!(1));
/// assert!(!off.contains("n", "k"));
/// # let _ = std::fs::remove_dir_all(&dir);
/// ```
#[derive(Debug, Clone, Default)]
pub struct ChallengeCache {
    dir: Option<PathBuf>,
}

/// Makes temporary file names unique within the process.
static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

impl ChallengeCache {
    /// A cache rooted at `dir`.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        ChallengeCache {
            dir: Some(dir.into()),
        }
    }

    /// The cache in the OS cache directory ([`default_cache_dir`]).
    pub fn system() -> Self {
        ChallengeCache {
            dir: default_cache_dir(),
        }
    }

    /// A cache that stores nothing.
    pub fn disabled() -> Self {
        Self::default()
    }

    /// The file of an entry, or `None` for a cache without a directory.
    fn path(&self, namespace: &str, key: &str) -> Option<PathBuf> {
        let dir = self.dir.as_ref()?;
        Some(
            dir.join("youtube")
                .join(sanitize(namespace))
                .join(format!("{}.json", sanitize(key))),
        )
    }

    /// The stored JSON value, or `None` on a miss or a corrupt entry.
    pub fn load(&self, namespace: &str, key: &str) -> Option<Value> {
        let bytes = std::fs::read(self.path(namespace, key)?).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Stores `value`; failures are ignored on purpose (a cache is optional).
    pub fn store(&self, namespace: &str, key: &str, value: &Value) {
        self.store_text(namespace, key, &value.to_string());
    }

    /// True when an entry exists (without reading it).
    pub fn contains(&self, namespace: &str, key: &str) -> bool {
        self.path(namespace, key).is_some_and(|p| p.is_file())
    }

    /// The stored text (a preprocessed player, megabytes long), or `None`.
    pub fn load_text(&self, namespace: &str, key: &str) -> Option<String> {
        std::fs::read_to_string(self.path(namespace, key)?).ok()
    }

    /// Stores raw text atomically; failures are ignored.
    pub fn store_text(&self, namespace: &str, key: &str, text: &str) {
        let Some(path) = self.path(namespace, key) else {
            return;
        };
        let _ = write_atomic(&path, text.as_bytes());
    }

    /// Deletes all but the `keep` most recently modified entries of a
    /// namespace, so big per-player entries do not pile up as players rotate.
    pub fn prune(&self, namespace: &str, keep: usize) {
        let Some(dir) = self
            .path(namespace, "x")
            .and_then(|p| p.parent().map(Path::to_path_buf))
        else {
            return;
        };
        let Ok(read) = std::fs::read_dir(&dir) else {
            return;
        };
        let mut files: Vec<_> = read
            .filter_map(std::result::Result::ok)
            .filter(|e| !e.file_name().to_string_lossy().starts_with(".tmp"))
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .collect();
        files.sort_by_key(|f| std::cmp::Reverse(f.0));
        for (_, path) in files.into_iter().skip(keep) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Keeps file names portable: `[A-Za-z0-9._-]`, everything else `_`, bounded.
fn sanitize(s: &str) -> String {
    let clean: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(120)
        .collect();
    if clean.is_empty() || clean.chars().all(|c| c == '.') {
        "_".into()
    } else {
        clean
    }
}

/// Writes through a uniquely named temporary file and renames it into place, so a reader sees
/// the old entry or the new one, never half of one, even across processes.
fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".tmp-{}-{}",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let result = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}
