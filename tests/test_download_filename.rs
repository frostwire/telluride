//! Output file names against yt-dlp itself: `sanitize.tsv` holds, per row,
//! title, id, ext and the name `YoutubeDL.prepare_filename` produced with
//! `restrictfilenames=True, trim_file_name=200` (see
//! `tools/gen_sanitize_corpus.py`).

mod common;
use common::fixture;
use telluride::download::filename::{
    output_filename, prepend_extension, replace_extension, sanitize_filename,
};

fn corpus() -> Vec<[String; 4]> {
    fixture("download/sanitize.tsv")
        .lines()
        .map(|line| {
            let cols: Vec<String> = line
                .split('\t')
                .map(|c| serde_json::from_str::<String>(c).expect("json column"))
                .collect();
            [
                cols[0].clone(),
                cols[1].clone(),
                cols[2].clone(),
                cols[3].clone(),
            ]
        })
        .collect()
}

/// Every row of the Python-generated corpus is reproduced byte for byte.
#[test]
fn test_filenames_match_yt_dlp_over_the_corpus() {
    let rows = corpus();
    assert!(rows.len() > 400, "corpus went missing: {}", rows.len());
    let mut bad = Vec::new();
    for [title, id, ext, expected] in &rows {
        let got = output_filename(title, id, ext);
        if &got != expected {
            bad.push(format!(
                "{title:?} {id:?} {ext:?}: got {got:?} want {expected:?}"
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "{} mismatches:\n{}",
        bad.len(),
        bad[..bad.len().min(10)].join("\n")
    );
}

#[test]
fn test_sanitize_known_examples() {
    assert_eq!(sanitize_filename(""), "");
    assert_eq!(sanitize_filename(" "), "_");
    assert_eq!(sanitize_filename("  -hello: world?  "), "hello_-_world");
    assert_eq!(sanitize_filename("12:30:45 time"), "12_30_45_time");
    assert_eq!(sanitize_filename("日本語"), "_");
    assert_eq!(sanitize_filename("Café Æsop"), "Cafe_AEsop");
    assert_eq!(sanitize_filename("a/b\\c|d"), "a_b_c_d");
}

#[test]
fn test_output_is_always_ascii_without_separators_or_spaces() {
    for [title, id, ext, _] in corpus() {
        let name = output_filename(&title, &id, &ext);
        assert!(name.is_ascii(), "{name:?}");
        assert!(!name.contains(['/', '\\', ' ', '\0']), "{name:?}");
    }
}

#[test]
fn test_long_titles_are_trimmed_to_200_characters_before_the_extension() {
    let name = output_filename(&"x".repeat(500), "abc", "mp4");
    assert_eq!(name, format!("{}.mp4", "x".repeat(200)));
}

#[test]
fn test_empty_title_and_id_become_na() {
    assert_eq!(output_filename("", "", "mp4"), "NA-[NA].mp4");
}

#[test]
fn test_extension_helpers() {
    assert_eq!(prepend_extension("a-[x].mp4", "f137"), "a-[x].f137.mp4");
    assert_eq!(prepend_extension("noext", "f1"), "noext.f1");
    assert_eq!(replace_extension("a-[x].webm", "mp3"), "a-[x].mp3");
    assert_eq!(replace_extension("noext", "mp3"), "noext.mp3");
}

#[test]
fn test_format_tags_are_safe_filename_components() {
    assert_eq!(prepend_extension("a.mp4", "fhls-720"), "a.fhls-720.mp4");
    for tag in ["fv/../../x", r"fa\..\x", "fdrive:name"] {
        assert!(!prepend_extension("a.mp4", tag).contains(['/', '\\', ':']));
    }
}
