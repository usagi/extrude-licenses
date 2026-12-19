//! Template-driven license formatter ("extruder"), direct Cargo/Node.js dependency license scanner,
//! built-in attribution presets, and CI license policy auditor.
//!
//! ## Key Capabilities (`v2.0+`)
//!
//! 1. **Direct Project Scanning (No External Tools Needed)**:
//!    - [`collect_project`], [`collect_cargo_project`] (via `cargo metadata`), and [`collect_node_project`]
//!      (via `node_modules` across npm, pnpm, yarn, and bun), automatically loading full `LICENSE*` / `COPYING*` /
//!      `NOTICE*` texts into [`LicenseRecord::license_text`].
//! 2. **Multi-Format JSON Parsing & Cross-Shell UTF-8/UTF-16 BOM Support**:
//!    - [`parse_licenses_bytes`] and [`parse_licenses_json`] auto-detect `cargo-license -j`, `fold-license --format json`,
//!      `license-checker --json`, and `pnpm licenses list --json`, seamlessly decoding UTF-8, UTF-8 BOM, and Windows
//!      PowerShell UTF-16LE/BE BOM streams.
//! 3. **Block Templates, Pipe Filters & Built-in Presets**:
//!    - [`Template`] supports `{{#each}} ... {{/each}}` (including multiple loops in one document),
//!      `{{#if field}} ... {{/if}}` / `{{#unless field}} ... {{/unless}}`, and context-aware filters
//!      (`{authors|md}`, `{license_text|html}`, `{description|json}`, `{name|csv}`), plus [`Preset`] for zero-config
//!      `md-table`, `notices-md`, `notices-txt`, `html`, `json`, `csv`, and `rust` outputs.
//! 4. **CI License Policy Gate**:
//!    - [`audit_licenses`] validates records against [`PolicyOptions`] (`allow_license`, `deny_license`,
//!      `fail_on_missing_license`, `fail_on_missing_text`).
//!
//! ## Quick Library Example
//!
//! ```rust
//! use extrude_licenses::{
//!     ExtrudeOptions, FilterOptions, PolicyOptions, Preset, audit_licenses, filter_and_sort_records,
//!     parse_licenses_json,
//! };
//!
//! let json = r#"[
//!     {"name": "anstyle", "version": "1.0.4", "authors": null, "license": "Apache-2.0 OR MIT"},
//!     {"name": "serde", "version": "1.0.230", "authors": "Erick Tryzelaar|David Tolnay", "license": "Apache-2.0 OR MIT"}
//! ]"#;
//!
//! let raw = parse_licenses_json(json).unwrap();
//! let records = filter_and_sort_records(&raw, &FilterOptions::default()).unwrap();
//! audit_licenses(&records, &PolicyOptions {
//!     deny_license: Some(String::from(r"(?i)\bA?GPL\b")),
//!     fail_on_missing_license: true,
//!     ..PolicyOptions::default()
//! }).unwrap();
//!
//! let markdown = Preset::MdTable.render(&records, ExtrudeOptions::default()).unwrap();
//! assert!(markdown.contains("| anstyle | 1.0.4 | Apache-2.0 OR MIT |  |"));
//! assert!(markdown.contains("| serde | 1.0.230 | Apache-2.0 OR MIT | Erick Tryzelaar, David Tolnay |"));
//! ```

mod encoding;
mod model;
mod preset;
pub mod review;
mod source;
pub mod supplements;
mod template;

use std::collections::BTreeMap;

use regex::Regex;

pub use crate::{
	encoding::decode_text_bytes,
	model::{ExtrudeError, LicenseRecord, normalize_authors_str},
	preset::Preset,
	source::{
		CargoScan, ScanOptions, collect_cargo_project, collect_node_project, collect_project, collect_project_scoped,
		collect_project_with_cargo, parse_licenses_bytes, parse_licenses_bytes_with_base_dir, parse_licenses_json, split_npm_package_key,
	},
	template::{
		ExtrudeOptions, Template, TemplateParts, escape_csv_field, escape_html, escape_json_str, escape_markdown_cell, extrude_record,
	},
};

/// Regex filtering and deduplication options applied before auditing and template extrusion.
#[derive(Debug, Clone, Default)]
pub struct FilterOptions {
	/// Optional regex pattern tested against [`LicenseRecord::name`].
	pub match_name: Option<String>,
	/// Invert `match_name` matching result.
	pub match_name_invert: bool,
	/// Optional regex pattern tested against [`LicenseRecord::license`].
	pub match_license: Option<String>,
	/// Invert `match_license` matching result.
	pub match_license_invert: bool,
	/// Deduplicate records sharing the same `(name, version)` pair (merging non-empty metadata fields).
	pub dedup: bool,
}

/// CI license compliance rules checked by [`audit_licenses`].
#[derive(Debug, Clone, Default)]
pub struct PolicyOptions {
	/// If set, every non-empty package `license` must match this regex.
	pub allow_license: Option<String>,
	/// If set, any package whose `license` matches this regex fails the audit (e.g. `"(?i)\\bA?GPL\\b"`).
	pub deny_license: Option<String>,
	/// Fail if any package has an empty `license` field.
	pub fail_on_missing_license: bool,
	/// Fail if any package has an empty `license_text` field.
	pub fail_on_missing_text: bool,
}

/// Filters, sorts deterministically by `(name, version, ...)`, and optionally deduplicates `records`.
///
/// # Errors
///
/// Returns [`ExtrudeError::InvalidRegex`] if `filter.match_name` or `filter.match_license` is invalid.
pub fn filter_and_sort_records(records: &[LicenseRecord], filter: &FilterOptions) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	let name_re = filter
		.match_name
		.as_deref()
		.map(|pat| {
			Regex::new(pat).map_err(|source| ExtrudeError::InvalidRegex {
				field: "match-name",
				source,
			})
		})
		.transpose()?;
	let license_re = filter
		.match_license
		.as_deref()
		.map(|pat| {
			Regex::new(pat).map_err(|source| ExtrudeError::InvalidRegex {
				field: "match-license",
				source,
			})
		})
		.transpose()?;

	let mut matched: Vec<LicenseRecord> = records
		.iter()
		.filter(|rec| {
			let name_ok = match &name_re {
				Some(re) => re.is_match(&rec.name) ^ filter.match_name_invert,
				None => !filter.match_name_invert,
			};
			if !name_ok {
				return false;
			}
			match &license_re {
				Some(re) => re.is_match(&rec.license) ^ filter.match_license_invert,
				None => !filter.match_license_invert,
			}
		})
		.cloned()
		.collect();

	matched.sort();

	if filter.dedup {
		let mut by_pkg: BTreeMap<(String, String), LicenseRecord> = BTreeMap::new();
		for rec in matched {
			by_pkg
				.entry((rec.name.clone(), rec.version.clone()))
				.and_modify(|existing| existing.merge_missing_from(&rec))
				.or_insert(rec);
		}
		matched = by_pkg.into_values().collect();
	}

	Ok(matched)
}

/// Audits `records` against [`PolicyOptions`] (`allow_license`, `deny_license`, `fail_on_missing_license`,
/// `fail_on_missing_text`).
///
/// # Errors
///
/// Returns [`ExtrudeError::InvalidRegex`] on malformed policy regexes, or [`ExtrudeError::PolicyViolation`]
/// listing all offending packages if any check fails.
pub fn audit_licenses(records: &[LicenseRecord], policy: &PolicyOptions) -> Result<(), ExtrudeError> {
	let allow_re = policy
		.allow_license
		.as_deref()
		.map(|pat| {
			Regex::new(pat).map_err(|source| ExtrudeError::InvalidRegex {
				field: "allow-license",
				source,
			})
		})
		.transpose()?;
	let deny_re = policy
		.deny_license
		.as_deref()
		.map(|pat| {
			Regex::new(pat).map_err(|source| ExtrudeError::InvalidRegex {
				field: "deny-license",
				source,
			})
		})
		.transpose()?;

	let mut disallowed = Vec::new();
	let mut missing_license = Vec::new();
	let mut missing_text = Vec::new();

	for rec in records {
		let pkg_label = if rec.version.is_empty() {
			rec.name.clone()
		} else {
			format!("{}@{}", rec.name, rec.version)
		};

		if rec.license.trim().is_empty() {
			if policy.fail_on_missing_license {
				missing_license.push(pkg_label.clone());
			}
		} else {
			let mut denied = false;
			if let Some(re) = &deny_re
				&& re.is_match(&rec.license)
			{
				denied = true;
			}
			if let Some(re) = &allow_re
				&& !re.is_match(&rec.license)
			{
				denied = true;
			}
			if denied {
				disallowed.push(format!("{pkg_label} ({})", rec.license));
			}
		}

		if policy.fail_on_missing_text && rec.license_text.trim().is_empty() {
			missing_text.push(pkg_label);
		}
	}

	if !disallowed.is_empty() || !missing_license.is_empty() || !missing_text.is_empty() {
		return Err(ExtrudeError::PolicyViolation {
			disallowed,
			missing_license,
			missing_text,
		});
	}

	Ok(())
}

/// Filters, sorts, optionally deduplicates, and renders `records` using a compiled [`Template`].
///
/// # Errors
///
/// Returns [`ExtrudeError`] if regex compilation or template rendering fails.
pub fn extrude_template(
	records: &[LicenseRecord],
	template: &Template,
	filter: &FilterOptions,
	options: ExtrudeOptions,
) -> Result<String, ExtrudeError> {
	let matched = filter_and_sort_records(records, filter)?;
	template.render(&matched, options)
}

/// Convenience helper rendering `records` against legacy [`TemplateParts`].
///
/// # Errors
///
/// Returns [`ExtrudeError`] if regex compilation or template rendering fails.
pub fn extrude_licenses(
	records: &[LicenseRecord],
	template_parts: &TemplateParts,
	filter: &FilterOptions,
	options: ExtrudeOptions,
) -> Result<String, ExtrudeError> {
	let tpl = Template::from(template_parts.clone());
	extrude_template(records, &tpl, filter, options)
}
