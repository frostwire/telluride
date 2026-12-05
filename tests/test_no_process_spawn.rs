//! Telluride needs no ffmpeg (or any other program): merging, rewrapping HLS and taking the audio
//! out of a file are pure Rust. This pins it: no library, binary or JNI source starts a process,
//! and nothing looks for an `ffmpeg` executable.

use std::path::{Path, PathBuf};

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn test_no_source_file_starts_a_process_or_looks_for_ffmpeg() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    rust_files(&root.join("src"), &mut files);
    rust_files(&root.join("jni/src"), &mut files);
    assert!(files.len() > 50, "found only {} source files", files.len());
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for line in text.lines() {
            let code = line.trim_start();
            if code.starts_with("//") {
                continue; // documentation may mention what was replaced
            }
            for banned in [
                "Command::new",
                "std::process::Command",
                "\"ffmpeg",
                "ffprobe",
            ] {
                assert!(
                    !code.contains(banned),
                    "{} starts a process or looks for ffmpeg: {line}",
                    file.display()
                );
            }
        }
    }
}
