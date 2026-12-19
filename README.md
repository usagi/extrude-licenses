[![github]](https://github.com/usagi/extrude-licenses)&ensp;[![crates-io]](https://crates.io/crates/extrude-licenses)&ensp;[![docs-rs]](https://docs.rs/extrude-licenses)&ensp;[![ci]](https://github.com/usagi/extrude-licenses/actions/workflows/ci.yml)

[github]: https://img.shields.io/badge/github-8da0cb?style=for-the-badge&labelColor=555555&logo=github
[crates-io]: https://img.shields.io/badge/crates.io-fc8d62?style=for-the-badge&labelColor=555555&logo=rust
[docs-rs]: https://img.shields.io/badge/docs.rs-66c2a5?style=for-the-badge&labelColor=555555&logo=docs.rs
[ci]: https://img.shields.io/github/actions/workflow/status/usagi/extrude-licenses/ci.yml?style=for-the-badge&labelColor=555555&logo=githubactions&label=CI

**English** | [日本語 (README.ja.md)](https://github.com/usagi/extrude-licenses/blob/main/README.ja.md)

# `extrude-licenses`

**One-command OSS license scanner, policy auditor, and attribution generator for Rust (`Cargo.toml`), Node.js (`package.json` / `node_modules`), and hybrid monorepos.**

Shipping a binary, desktop app (Tauri / Electron / egui / wgpu), web bundle, or game requires more than listing `"MIT"` in a table: permissive licenses (`MIT`, `BSD-*`, `Apache-2.0`, `ISC`) require bundling the **actual copyright and license notice texts**, often across **both** Rust and JavaScript/TypeScript dependencies, while ensuring no unexpected copyleft or unlicensed dependency slipped into the build.

`extrude-licenses` handles the entire workflow in a single standalone binary (and embeddable Rust library) — **without** installing `cargo-license` or `license-checker`.

---

## 10-Second Recipes

```sh
cargo install extrude-licenses

# Limit Cargo resolution to Windows x64. Prepare Cargo.lock and the dependency cache first.
extrude-licenses --target x86_64-pc-windows-msvc --frozen -P notices-md -o windows-licenses.md

# 1. Generate a legally complete THIRD_PARTY_LICENSES.md (summary table + collapsible full texts):
extrude-licenses -P notices-md -o THIRD_PARTY_LICENSES.md

# 2. Merge a Rust backend + Frontend (npm / pnpm / yarn / bun) into one searchable HTML credits page:
extrude-licenses -p . -p ./web -P html -o dist/licenses.html

# 3. Generate a static Rust module (`pub const THIRD_PARTY_LICENSES`) for an in-app About / Credits UI:
extrude-licenses -P rust -o src/bundled_licenses.rs

# 4. Enforce a license policy gate in CI (exit code != 0 on GPL or missing license metadata):
extrude-licenses --check-only --deny-license "(?i)\bA?GPL\b" --fail-on-missing-license
```

Running `extrude-licenses` with **no arguments** scans the current project directory (`.` — excluding Cargo `[dev-dependencies]` and `[build-dependencies]` by default so test/build-only tools don't pollute release notices) and prints a Markdown summary table to `STDOUT`.

---

## How It Compares

| Capability | `extrude-licenses` (`v2.0`) | `cargo-license` | `cargo-about` | `license-checker` (npm) |
| --- | :---: | :---: | :---: | :---: |
| Direct Rust (`Cargo.toml`) scan | **Yes** (`cargo metadata`) | Yes | Yes | No |
| Direct Node.js (`npm` / `pnpm` / `yarn` / `bun`) scan | **Yes** (`node_modules`) | No | No | npm flat `node_modules` |
| Hybrid Rust + Web merge & deduplication in one run | **Yes** (`-p . -p ./web`) | No | No | No |
| Auto-collects full `LICENSE*` / `COPYING*` / `NOTICE*` texts | **Yes** (local disk, offline) | No | Yes (Handlebars required) | Path only |
| Zero-config built-in presets (`MD`, `TXT`, `HTML`, `JSON`, `CSV`, `Rust`) | **Yes (`7` presets)** | Text / JSON / TSV | No (requires config + `.hbs`) | CSV / JSON |
| Custom templates with context-aware escaping (`\|html`, `\|md`, `\|json`, `\|csv`) | **Yes** | No | Handlebars | Custom format JSON |
| CI policy gate (`--deny-license`, `--allow-license`, `--fail-on-missing-*`) | **Yes** | No | Yes (`about.toml`) | `--onlyAllow` / `--exclude` |
| Accepts existing `cargo-license` / `fold-license` / `license-checker` / `pnpm` JSON & `STDIN` | **Yes** (UTF-8 & UTF-16 BOM) | — | No | — |

---

## Built-in Presets (`-P`, `--preset`)

No template file is required for standard attribution workflows:

| Preset | Typical Target | Output |
| --- | --- | --- |
| `md-table` | `README` / Wiki *(default)* | Linked Markdown summary table (`Package`, `Version`, `License`, `Authors`). |
| `notices-md` | `THIRD_PARTY_LICENSES.md` | Summary table + per-package `<details>` blocks containing full `{license_text}`. |
| `notices-txt` | `THIRD_PARTY_NOTICES.txt` | Plain-text notice index + `====`-delimited full license texts for `.zip` / installer bundles. |
| `html` | `licenses.html` / WebView | Self-contained dark/light responsive HTML page with instant client-side filter & collapsible texts. |
| `json` | Web / Desktop UI assets | Pretty-printed JSON array of normalized `LicenseRecord` objects (including `license_text`). |
| `csv` | Spreadsheet / audit review | RFC 4180 CSV (`name,version,license,authors,repository`). |
| `rust` | `src/bundled_licenses.rs` | Zero-dependency Rust source defining `BundledLicense` and `pub const THIRD_PARTY_LICENSES`. |

### Output Preview: `--preset html`

Generated directly from `extrude-licenses --include-root -P html -o licenses.html` (zero external CSS/JS dependencies, automatic `prefers-color-scheme: light dark`):

![extrude-licenses --preset html dark mode preview](https://raw.githubusercontent.com/usagi/extrude-licenses/main/docs/preset_html_dark.png)

### Output Preview: `--preset rust` (In-App Credits Screen)

```rust
// @generated by `extrude-licenses --preset rust`

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundledLicense {
	pub name: &'static str,
	pub version: &'static str,
	pub license: &'static str,
	pub authors: &'static str,
	pub repository: &'static str,
	pub license_text: &'static str,
}

pub const THIRD_PARTY_LICENSES: &[BundledLicense] = &[
	BundledLicense {
		name: "clap",
		version: "4.6.10",
		license: "MIT OR Apache-2.0",
		authors: "",
		repository: "https://github.com/clap-rs/clap",
		license_text: "--- LICENSE-APACHE ---\n...\n\n--- LICENSE-MIT ---\n...",
	},
	// ...
];
```

---

## Practical Integration Recipes

### 1. GitHub Actions: CI License Audit + Release Artifact Generation

```yaml
- name: Audit dependency licenses & generate THIRD_PARTY_LICENSES.md
  run: |
    cargo install extrude-licenses --locked
    extrude-licenses \
      -p . \
      -P notices-md \
      --deny-license "(?i)\bA?GPL\b" \
      --fail-on-missing-license \
      --fail-on-missing-text \
      -o THIRD_PARTY_LICENSES.md
```

### 2. `build.rs` or Library API: Compile-Time License Bundling

Using `extrude_licenses` as a `[build-dependencies]` library inside `build.rs` avoids shelling out at build time:

```rust
// build.rs
use std::{env, path::Path, path::PathBuf};
use extrude_licenses::{
	ExtrudeOptions, FilterOptions, Preset, ScanOptions, collect_cargo_project, filter_and_sort_records,
};

fn main() {
	println!("cargo:rerun-if-changed=Cargo.lock");
	let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
	let raw = collect_cargo_project(&manifest_dir, ScanOptions::default()).unwrap();
	let records = filter_and_sort_records(&raw, &FilterOptions { dedup: true, ..Default::default() }).unwrap();
	let rust_code = Preset::Rust.render(&records, ExtrudeOptions::default()).unwrap();

	let out_file = Path::new(&env::var("OUT_DIR").unwrap()).join("bundled_licenses.rs");
	std::fs::write(out_file, rust_code).unwrap();
}
```

### 3. Piping Existing JSON Tools (`cargo-license`, `fold-license`, `license-checker`, `pnpm`)

`extrude-licenses` also works as a pure formatter for JSON streams (`-i <FILE>` or `-i -` for `STDIN`), automatically handling `null` fields and UTF-8 / Windows PowerShell UTF-16LE/BE BOM encodings:

```sh
cargo-license -j | extrude-licenses -i - -P notices-md -o THIRD_PARTY_LICENSES.md
pnpm licenses list --json | extrude-licenses -i - -P csv -o licenses.csv
```

---

## Custom Templates (`-t`, `--template-file`)

When built-in presets aren't enough (for example, generating a custom React `.tsx` component, LaTeX appendix, or company-styled HTML page), supply a template file with `-t`:

### Block Directives

- `{{#each}} ... {{/each}}` (or `{{#each licenses}} ... {{/each}}`): Repeats for every matched package. **Multiple `{{#each}}` blocks** can appear in one document (e.g. a summary index at the top and full texts below).
- `{{#if <field>}} ... {{/if}}` / `{{#unless <field>}} ... {{/unless}}`: Renders inner content only when `<field>` is non-empty / empty.
- Unrecognized `{...}` sequences (such as CSS `{ margin: 0; }` or JSX `style={{ color: "#fff" }}`) are preserved verbatim without escaping.
- Single-line templates without `{{#each}}` (such as [`examples/template-1.csv`](examples/template-1.csv)) repeat the line per package automatically.

### Placeholders & Pipe Escaping Filters

- **Fields**: `{name}`, `{version}`, `{authors}`, `{repository}`, `{license}`, `{license_file}`, `{license_text}`, `{description}`, `{from}`, `{index}` (0-based), `{number}` (1-based), `{count}` (total matched packages, usable anywhere in the document).
- **Filters** (chainable, e.g. `{license_text|json|html}`):
  - `|html` — Escapes `&`, `<`, `>`, `"`, `'` for HTML text and attributes
  - `|md` — Escapes `|`, `<`, `>`, and line breaks (`<br>`) so Markdown table cells never break
  - `|json` — Escapes `\`, `"`, `\n`, `\r`, `\t`, and control characters for JSON / JS / TSX / Rust `"..."` literals
  - `|csv` — RFC 4180 CSV quoting whenever `,`, `"`, or line breaks appear
  - `|raw` — Raw unescaped value

Example custom React `.tsx` template:

```tsx
export interface CreditsItem { name: string; version: string; license: string; url?: string; }

export const OPEN_SOURCE_CREDITS: CreditsItem[] = [
{{#each}}
  { name: "{name|json}", version: "{version|json}", license: "{license|json}"{{#if repository}}, url: "{repository|json}"{{/if}} },
{{/each}}
];
```

---

## 2.2.0 — Offline supplements and audits

Review the source documents and store them locally beside a JSON index. Match the exact package name, version, license expression and Cargo.lock checksum (source for Git dependencies) or npm lock v2/v3 integrity. Existing text is preserved. Use the lockfiles for the scanned projects. The input report itself is not authenticated.

```json
{
  "https://example.org/project/blob/COMMIT/": {
    "files": {"LICENSE": {"file": "project-LICENSE.txt", "sha256": "LOWERCASE_SHA256"}},
    "packages": {"project@1.0.0": {"license": "MIT", "integrity": "LOCKFILE_VALUE"}}
  }
}
```

```sh
extrude-licenses -p . --frozen --supplements index.json --cargo-lock Cargo.lock --audit-json audit.json -P notices-md -o notices.md
```

For npm use `--npm-lock package-lock.json`. Both locks can be supplied. Only regular UTF-8 sibling files are read. Origin URLs are never fetched. The audit JSON is created after filtering and supplementation, before policy checks, and lists origins and missing texts. For comparison, `--exclude-proc-macros` skips dependency paths through procedural macros in direct Cargo scans. It cannot determine feature unification, generated code or final linkage.

## SPDX selections and review records

Use a trusted review file to create a distribution appendix alongside the ordinary inventory. Include both in the package. Use new output files. Place standard texts and package-specific notices beside the review JSON, pinned by SHA-256 of their original bytes. Human reviewers decide which terms apply.

```sh
extrude-licenses -p . --frozen --cargo-lock Cargo.lock --review review.json --review-scope "Example Windows x86_64" --audit-json audit.json --review-notices appendix.md -P notices-md -o inventory.md
```

```json
{
  "scope": "Example Windows x86_64",
  "standards": {
    "Apache-2.0": {
      "origin": "https://www.apache.org/licenses/LICENSE-2.0.txt",
      "document": {
        "file": "Apache-2.0.txt",
        "sha256": "cfc7749b96f63bd31c3c42b5c471bf756814053e847c10f3eb003417bc523d30"
      }
    }
  },
  "packages": [
    {
      "package": "example@1.0.0",
      "declared": "MIT OR Apache-2.0",
      "integrity": "LOCKFILE_CHECKSUM",
      "locked_source": "registry+https://github.com/rust-lang/crates.io-index",
      "source": "https://example.org/project/tree/COMMIT",
      "decision": "approved",
      "reviewer": "REVIEWER",
      "reason": "Document the review here",
      "authors": "Example authors",
      "selected": [
        "Apache-2.0"
      ],
      "attribution": {
        "status": "provided",
        "files": [
          {
            "file": "NOTICE",
            "sha256": "SHA256_OF_NOTICE"
          }
        ]
      }
    }
  ]
}
```

Select a minimal set satisfying the SPDX expression. AND requires both sides, OR permits a choice, WITH is one whole requirement including its exception. Slash syntax is not guessed. Pin one standard document per requirement, including any exception text.

- locked_source matches Cargo.lock source or npm resolved. Use the same integrity value as for supplements. An existing text requires existing_text_sha256 over its UTF-8 bytes. Supply matching trusted inventory and locks.
- attribution.status is provided (files required), not_found (evidence required), or unchecked. Approval requires one of the first two.
- decision is approved, pending or rejected. The latter two write the audit and stop. Stale reviews fail. Every reviewed version must appear in the filtered inventory.
- For a build-only dependency reviewed as `not_distributed`, record the reviewer, reason and authors, use `selected: []` and `attribution: {"status":"unchecked"}`. Pin a nonempty top-level `artifacts` map of filenames to SHA-256 hex digests. Repeat `--review-artifact PATH` for every file. The set and digests must match. The caller checks archive coverage and evidence of absence. This decision adds no terms to the appendix.
- missing preserves all text gaps after supplements. review.unresolved lists the unapproved subset. Use `--fail-on-unreviewed` for the latter, or `--fail-on-missing-text` for all gaps including approved selections. Filters still operate on upstream declarations.

## CLI Reference

| Option | Description |
| --- | --- |
| `-p`, `--project <PATH>...` | Scan Cargo (`Cargo.toml`) and/or Node.js (`package.json` / `node_modules`) project(s). Defaults to `.` when no `-p` or `-i` is given. |
| `-i`, `--input-file <PATH\|->...` | Load JSON report(s) (`cargo-license`, [`fold-license`](https://crates.io/crates/fold-license), `license-checker`, `pnpm`), or `-` for `STDIN`. |
| `-P`, `--preset <PRESET>` | Use a built-in preset (`md-table`, `notices-md`, `notices-txt`, `html`, `json`, `csv`, `rust`). |
| `-t`, `--template-file <PATH>` | Render using a custom template file. |
| `-o`, `--output-file <PATH>` | Write output to `<PATH>` (creates parent directories automatically; writes to `STDOUT` if omitted). |
| `--target <TRIPLE>` / `--frozen` | Select Cargo target dependencies and/or require offline, locked Cargo metadata. Node scans are unchanged. |
| `--include-dev` / `--include-build` / `--include-root` | Include Cargo `[dev-dependencies]`, `[build-dependencies]`, or workspace root crate(s) during `-p` scans. |
| `--match-name <REGEX>` / `--match-name-invert` | Filter (or exclude) packages by name regex. |
| `--match-license <REGEX>` / `--match-license-invert` | Filter (or exclude) packages by license regex. |
| `--dedup` | Deduplicate `(name, version)` records (enabled automatically when multiple `-p` / `-i` sources are merged). |
| `--allow-license <REGEX>` / `--deny-license <REGEX>` | CI policy gate: require matching licenses and/or forbid matching licenses. |
| `--fail-on-missing-license` / `--fail-on-missing-text` | CI policy gate: fail if any package lacks an SPDX license expression or full `LICENSE*` text. |
| `--check-only` | Run collection, filtering, and policy checks without rendering output. |
| `-H`, `--header-lines <N>` / `-f`, `--footer-lines <N>` | Optional header/footer line counts for legacy templates without `{{#each}}`. |
| `-h`, `--help` / `-V`, `--version` | Show CLI help or version. |

---

## License

- [MIT](LICENSE)

## Author

- USAGI.NETWORK / Usagi Ito <https://usagi.network/>
