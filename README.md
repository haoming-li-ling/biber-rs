# biber-rs

`biber-rs` is a Rust implementation of the `biber` command-line workflow that uses [`typst/biblatex`](https://github.com/typst/biblatex) for BibLaTeX parsing.

Current status: compatibility-focused MVP with richer BBL emission and regression tests.

## What it does now

- Accepts a Biber-like invocation: `biber <jobname>` or `biber <controlfile.bcf>`.
- Parses the control file (`.bcf`) to discover data sources (`datasource`) and requested citekeys (`citekey`).
- Parses `.bib` files through the Rust `biblatex` crate.
- Selects cited entries (or all entries for `*` / empty citekey list).
- Reads section/datalist metadata from `.bcf` and emits matching entry datalists.
- Supports basic sorting schemes: `nty`, `nyt`, `ynt`, and `none`.
- Emits structured `\name`, `\list`, and `\field` records in generated `.bbl` output.
- Emits core derived metadata (`\strng{...}` hashes, `sortinit`, and `labelnamesource`) for better compatibility.
- Generates `<jobname>.bbl` and `<jobname>.blg` (or skips `.blg` with `--nolog`).

## CLI options

- `--input-directory <path>`
- `--output-directory <path>`
- `--output-file <path>`
- `--output-format bbl`
- `--sort <nty|nyt|ynt|none>`
- `--sortcase <true|false>`
- `--validate-datamodel`
- `--tool`
- `--nolog`
- `--debug`
- `--trace`
- `-q`, `--quiet`

## Build and run

```bash
cargo build --release
./target/release/biber mydoc
```

## Notes on drop-in compatibility

This implementation is designed as a practical drop-in starting point, but it does not yet implement the full Perl Biber feature set. In particular, advanced BCF sections/options, complete datamodel behavior, and byte-for-byte `.bbl` parity are still in progress.

## Testing

```bash
cargo test
```

Tests include:

- Control-file parsing coverage.
- BBL rendering checks for `\name` and `\list` blocks.
- Fixture-based end-to-end generation tests.
- Datalist/section emission checks from realistic `.bcf` structures.
- Optional comparison against Perl `biber` when it is installed locally.

The architecture is intentionally simple so these pieces can be extended incrementally.
