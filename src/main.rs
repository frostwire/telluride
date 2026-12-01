//! `telluride [-a|-m|-p] URL`

use std::io::Write;

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let insecure = telluride::cli::parse(&argv).no_check_certificate;
    let fetcher = telluride::http::UreqFetcher::new(insecure);
    let stdout = std::io::stdout();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let code = telluride::app::run(&argv, &fetcher, &mut out);
    let _ = out.flush();
    std::process::exit(code);
}
