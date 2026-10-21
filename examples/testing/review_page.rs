//! Writes a render review's page: compares the renders two test runs collected
//! with `lumina::testing::capture` and shows every scene that changed.
//! `scripts/review_renders.sh` runs it last.
//!
//! Usage: `cargo run --features testing --example review_page -- <review dir>`,
//! where `<review dir>` holds one run in `base/` and the other in `head/`.

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let Some(dir) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: review_page <review dir holding base/ and head/>");
        return ExitCode::from(2);
    };
    match lumina::testing::write_review_page(&dir) {
        Ok(review) => {
            println!("{review}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
