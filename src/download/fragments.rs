//! Fragment engine shared by the HLS and DASH downloaders: fetches a list of
//! segments in order, decrypts AES-128 ones, appends them to `<file>.part`,
//! retries each fragment, resumes by fragment index and reports yt-dlp's
//! fragment-style progress (`of ~12.30MiB ... (frag 5/20)`).
//!
//! Mirrors `yt_dlp/downloader/fragment.py` and the AES step of `hls.py`.

use super::progress::Reporter;
use super::transfer::{
    already_downloaded, backoff_for, http_failure, len_of, part_path, TransferConfig, BUFFER_SIZE,
};
use crate::error::{Error, Result};
use crate::formats::ByteRange;
use crate::http::{Fetcher, Request};
use aes::Aes128;
use cbc::cipher::generic_array::GenericArray;
use cbc::cipher::{BlockDecryptMut, KeyIvInit};
use std::collections::{BTreeMap, HashMap};
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

/// Largest single fragment held in memory (a hostile server cannot make us
/// buffer more).
pub const MAX_FRAGMENT_BYTES: u64 = 256 * 1024 * 1024;

/// AES-128-CBC parameters of one fragment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decrypt {
    /// Absolute URL of the 16-byte key.
    pub key_url: String,
    /// Initialization vector.
    pub iv: [u8; 16],
}

/// One piece of the output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FragmentJob {
    /// Absolute URL.
    pub url: String,
    /// Sub-range of the resource.
    pub byte_range: Option<ByteRange>,
    /// Decryption, when the fragment is encrypted.
    pub decrypt: Option<Decrypt>,
    /// An initialization section (its loss is fatal).
    pub is_init: bool,
}

impl FragmentJob {
    /// A plain, unencrypted media fragment.
    pub fn plain(url: impl Into<String>) -> Self {
        FragmentJob {
            url: url.into(),
            byte_range: None,
            decrypt: None,
            is_init: false,
        }
    }
}

/// Removes PKCS#7 padding; `None` when it is malformed.
fn unpad(data: &mut Vec<u8>) -> Option<()> {
    let pad = usize::from(*data.last()?);
    if pad == 0
        || pad > 16
        || pad > data.len()
        || data[data.len() - pad..]
            .iter()
            .any(|&b| usize::from(b) != pad)
    {
        return None;
    }
    data.truncate(data.len() - pad);
    Some(())
}

/// AES-128-CBC decrypt with PKCS#7 padding (RFC 8216 section 4.3.2.4).
///
/// # Errors
/// [`Error::Download`] when the length is not a multiple of 16 or the padding
/// is wrong (usually the wrong key).
pub fn decrypt_aes128_cbc(mut data: Vec<u8>, key: &[u8; 16], iv: &[u8; 16]) -> Result<Vec<u8>> {
    let bad = || {
        Error::Download("unable to download video data: could not decrypt a fragment (wrong key or truncated data)".into())
    };
    if data.is_empty() || data.len() % 16 != 0 {
        return Err(bad());
    }
    let mut dec = cbc::Decryptor::<Aes128>::new(key.into(), iv.into());
    for chunk in data.chunks_exact_mut(16) {
        dec.decrypt_block_mut(GenericArray::from_mut_slice(chunk));
    }
    unpad(&mut data).ok_or_else(bad)?;
    Ok(data)
}

/// Whether a failed fragment may be skipped (yt-dlp's default
/// `skip_unavailable_fragments`) instead of failing the download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnMissing {
    /// Skip 404/410 media fragments with a warning, like yt-dlp.
    Skip,
    /// Fail on the first missing fragment.
    Fail,
}

enum FragFail {
    Retry(String),
    Fatal(Error),
    Missing(u16),
}

/// FNV-1a over the job list: identifies the fragment sequence on resume.
fn signature(jobs: &[FragmentJob]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for &b in bytes {
            h = (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    for j in jobs {
        feed(j.url.as_bytes());
        if let Some(r) = j.byte_range {
            feed(&r.offset.to_le_bytes());
            feed(&r.length.to_le_bytes());
        }
        feed(&[0]);
    }
    h
}

fn state_path(part: &Path) -> PathBuf {
    let mut s = part.as_os_str().to_os_string();
    s.push(".frag");
    PathBuf::from(s)
}

/// `(next fragment index, bytes of .part that belong to finished fragments)`.
fn read_state(part: &Path, sig: u64, count: usize) -> Option<(usize, u64)> {
    let text = std::fs::read_to_string(state_path(part)).ok()?;
    let mut it = text.split_whitespace();
    let (s, n, idx, len) = (
        it.next()?.parse::<u64>().ok()?,
        it.next()?.parse::<usize>().ok()?,
        it.next()?.parse::<usize>().ok()?,
        it.next()?.parse::<u64>().ok()?,
    );
    (s == sig && n == count && idx <= count && len_of(part) >= len).then_some((idx, len))
}

fn write_state(part: &Path, sig: u64, count: usize, idx: usize, len: u64) {
    let _ = std::fs::write(state_path(part), format!("{sig} {count} {idx} {len}\n"));
}

struct Engine<'a> {
    fetcher: &'a dyn Fetcher,
    headers: &'a BTreeMap<String, String>,
    keys: HashMap<String, [u8; 16]>,
}

impl Engine<'_> {
    fn key(&mut self, url: &str) -> std::result::Result<[u8; 16], FragFail> {
        if let Some(k) = self.keys.get(url) {
            return Ok(*k);
        }
        let mut req = Request::get(url);
        req.headers = self.headers.clone();
        let resp = self
            .fetcher
            .fetch(&req)
            .map_err(|e| FragFail::Retry(e.to_string()))?;
        if resp.status >= 500 {
            return Err(FragFail::Retry(format!("HTTP Error {}", resp.status)));
        }
        if resp.status != 200 {
            return Err(FragFail::Fatal(Error::Download(format!(
                "unable to download video data: could not fetch the AES key (HTTP Error {}: {})",
                resp.status,
                super::transfer::reason(resp.status)
            ))));
        }
        let key: [u8; 16] = resp.body.as_slice().try_into().map_err(|_| {
            FragFail::Fatal(Error::Download(
                "unable to download video data: the AES key is not 16 bytes".into(),
            ))
        })?;
        self.keys.insert(url.to_string(), key);
        Ok(key)
    }

    /// Fetches one fragment into memory (decrypted).
    fn fetch(
        &mut self,
        job: &FragmentJob,
        done: u64,
        estimate: Option<u64>,
        rep: &mut Reporter<'_>,
    ) -> std::result::Result<Vec<u8>, FragFail> {
        let mut req = Request::get(&job.url);
        req.headers = self.headers.clone();
        req.headers.retain(|k, _| {
            !k.eq_ignore_ascii_case("range") && !k.eq_ignore_ascii_case("accept-encoding")
        });
        req.headers
            .insert("Accept-Encoding".into(), "identity".into());
        if let Some(r) = job.byte_range {
            let end = r.offset.saturating_add(r.length.max(1)) - 1;
            req.headers
                .insert("Range".into(), format!("bytes={}-{end}", r.offset));
        }
        let mut stream = self
            .fetcher
            .open(&req)
            .map_err(|e| FragFail::Retry(e.to_string()))?;
        match stream.status {
            200 | 206 => {}
            404 | 410 => return Err(FragFail::Missing(stream.status)),
            s if s >= 500 => {
                return Err(FragFail::Retry(format!(
                    "HTTP Error {s}: {}",
                    super::transfer::reason(s)
                )))
            }
            s => return Err(FragFail::Fatal(http_failure(s))),
        }
        // A server that ignored Range sends the whole resource: cut our piece.
        let (mut skip, limit) = match (job.byte_range, stream.status) {
            (Some(r), 200) => (r.offset, Some(r.length)),
            (Some(r), _) => (0, Some(r.length)),
            _ => (0, None),
        };
        let mut data = Vec::new();
        let mut buf = vec![0u8; BUFFER_SIZE];
        loop {
            let n = match stream.reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(FragFail::Retry(format!("read error: {}", e.kind()))),
            };
            let mut chunk = &buf[..n];
            if skip > 0 {
                let cut = skip.min(chunk.len() as u64) as usize;
                chunk = &chunk[cut..];
                skip -= cut as u64;
            }
            let room = limit.map_or(u64::MAX, |l| l.saturating_sub(data.len() as u64));
            let take = chunk.len().min(room.min(usize::MAX as u64) as usize);
            data.extend_from_slice(&chunk[..take]);
            if data.len() as u64 > MAX_FRAGMENT_BYTES {
                return Err(FragFail::Fatal(Error::Download(
                    "unable to download video data: a fragment is larger than 256 MiB".into(),
                )));
            }
            rep.update(done + data.len() as u64, None, estimate);
            if take < chunk.len() {
                break;
            }
        }
        if let Some(l) = limit {
            if (data.len() as u64) < l {
                return Err(FragFail::Retry(format!(
                    "incomplete fragment ({} of {l} bytes)",
                    data.len()
                )));
            }
        }
        match &job.decrypt {
            None => Ok(data),
            Some(d) => {
                let key = self.key(&d.key_url)?;
                decrypt_aes128_cbc(data, &key, &d.iv).map_err(FragFail::Fatal)
            }
        }
    }
}

/// Appends every fragment of `jobs` to `<dest>.part` and renames it to `dest`.
/// Returns the file size. Interrupted downloads resume at the first
/// unfinished fragment.
///
/// # Errors
/// [`Error::Download`] for refusals, missing first/init fragments (or any
/// missing fragment with [`OnMissing::Fail`]), bad keys, exhausted retries;
/// [`Error::Io`] for disk problems.
pub fn download_fragments(
    fetcher: &dyn Fetcher,
    jobs: &[FragmentJob],
    headers: &BTreeMap<String, String>,
    dest: &Path,
    cfg: &TransferConfig,
    on_missing: OnMissing,
    rep: &mut Reporter<'_>,
) -> Result<u64> {
    if let Some(existing) = already_downloaded(dest, rep) {
        return Ok(existing);
    }
    rep.line(&format!("[download] Destination: {}", dest.display()));
    let part = part_path(dest);
    let sig = signature(jobs);
    let (start, mut bytes) = read_state(&part, sig, jobs.len()).unwrap_or((0, 0));
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(&part)?;
    file.set_len(bytes)?;
    std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(bytes))?;
    rep.begin(bytes);
    let media_total = jobs.iter().filter(|j| !j.is_init).count();
    let mut media_done = jobs[..start].iter().filter(|j| !j.is_init).count();
    let mut engine = Engine {
        fetcher,
        headers,
        keys: HashMap::new(),
    };
    for (i, job) in jobs.iter().enumerate().skip(start) {
        rep.set_fragment(
            (media_done + 1).min(media_total.max(1)) as u64,
            Some(media_total as u64),
        );
        let estimate = (media_done > 0).then(|| {
            (u128::from(bytes) * media_total as u128 / media_done as u128).min(u128::from(u64::MAX))
                as u64
        });
        match fetch_with_retries(&mut engine, job, bytes, estimate, cfg, rep) {
            Ok(data) => {
                file.write_all(&data)?;
                file.flush()?;
                bytes += data.len() as u64;
            }
            Err(FragFail::Missing(status))
                if on_missing == OnMissing::Skip && !job.is_init && i > 0 =>
            {
                rep.line(&format!(
                    "WARNING: fragment {} not found (HTTP {status}), skipping it",
                    media_done + 1
                ));
            }
            Err(FragFail::Missing(status)) => return Err(http_failure(status)),
            Err(FragFail::Retry(msg)) => {
                return Err(Error::Download(format!(
                    "unable to download video data: {msg}"
                )))
            }
            Err(FragFail::Fatal(e)) => return Err(e),
        }
        if !job.is_init {
            media_done += 1;
        }
        write_state(&part, sig, jobs.len(), i + 1, bytes);
    }
    drop(file);
    std::fs::rename(&part, dest)?;
    let _ = std::fs::remove_file(state_path(&part));
    rep.finish(bytes);
    Ok(bytes)
}

fn fetch_with_retries(
    engine: &mut Engine<'_>,
    job: &FragmentJob,
    done: u64,
    estimate: Option<u64>,
    cfg: &TransferConfig,
    rep: &mut Reporter<'_>,
) -> std::result::Result<Vec<u8>, FragFail> {
    let mut failures = 0u32;
    loop {
        match engine.fetch(job, done, estimate, rep) {
            Err(FragFail::Retry(msg)) => {
                failures += 1;
                if failures > cfg.retries {
                    return Err(FragFail::Retry(msg));
                }
                rep.line(&format!(
                    "[download] Got error: {msg}. Retrying fragment ({failures}/{})...",
                    cfg.retries
                ));
                std::thread::sleep(backoff_for(cfg, failures));
            }
            other => return other,
        }
    }
}
