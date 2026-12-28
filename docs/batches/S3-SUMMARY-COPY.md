# S3 - Summary Page Copy Match Summary Button

## Branch
- `feat/summary-copy-button`

## Changes
- `crates/demosight-app/src/review/summary.rs`:
  - Added pure function `pub fn summary_text(game: &ReviewMatch, map: &str, only: Option<usize>) -> String` producing a shareable plain-text summary with:
    - Header: map label (`map_label`), score, and scope (`整场` or `第 N 回合`).
    - Team headers with team score and per-player rows: name, K/D/A, ADR, KAST%, opening kills/deaths, trades/traded, clutches won/total, flashed opponents and flashed teammates (counts and seconds).
  - Added `DemoSightApp::copy_summary` calling `demosight_platform::copy_text(&text)` and toasting `"战绩已复制"` (or `"战绩没有复制：{error}"` on failure).
  - Added quiet pill button `"复制战绩"` in `draw_result` to the left of the `整场 / 第 N 回合` toggle with `12.0` px spacing and `28.0` px total horizontal padding (`height = 34.0`, aligned to `middle - 17.0`) so it does not overlap at 1920x1080 or 1280x720.
  - Added unit tests `summary_text_formats_full_match` and `summary_text_formats_single_round`.
- `docs/batches/S3-SUMMARY-COPY.md`: this batch note.

## Verification
All commands run with `LOCALAPPDATA` isolated to `.demosight-local\worker-data`.

- `cargo fmt --all --check`: exited 0
- `cargo clippy -p demosight-app --all-targets -- -D warnings`: exited 0 (0 warnings)
- `cargo test -p demosight-app summary`: `6 passed; 0 failed; 0 ignored; 297 filtered out` (finished in 0.00s)
  - `summary_text_formats_full_match` ... ok
  - `summary_text_formats_single_round` ... ok
  - `teammate_flashes_show_their_count_and_seconds_only_when_present` ... ok
  - `the_side_header_counts_the_same_flashes_as_the_cell` ... ok
  - `equipment_values_are_written_with_commas_every_three_digits` ... ok
  - `diagnostic_summary_contains_basics_and_strips_paths` ... ok
- `cargo test -p demosight-app the_fonts_hold_the_characters_the_screens_use`: `1 passed; 0 failed; 0 ignored; 302 filtered out` (finished in 0.15s)

## Not Verified
- Visual screenshot / interactive clipboard check at 1920x1080 and 1280x720 was not run (layout spacing was verified arithmetically from `Layout::new` and button metrics).
