//! Core data types and error definitions for `extrude-licenses`.

use std::{cmp::Ordering, fmt, io};

use serde::{Deserialize, Deserializer, Serialize};

/// Normalized license metadata record across Rust (`Cargo.toml`) and Node.js (`package.json`) ecosystems.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LicenseRecord {
	/// Package or crate name (for example `"serde"` or `"@types/node"`).
	pub name: String,
	/// Semantic version string (may be empty for unversioned local/git dependencies).
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	pub version: String,
	/// Author(s) or publisher string (normalized to `, `-separated form).
	#[serde(default, deserialize_with = "deserialize_authors")]
	pub authors: String,
	/// Source repository or homepage URL.
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	pub repository: String,
	/// SPDX license expression or comma-joined license list.
	#[serde(default, deserialize_with = "deserialize_string_or_vec_comma")]
	pub license: String,
	/// Relative or absolute license file path, if reported.
	#[serde(default, alias = "licenseFile", deserialize_with = "deserialize_nullable_string")]
	pub license_file: String,
	/// Full license and notice text (`LICENSE*` / `COPYING*` / `NOTICE*`), when available.
	#[serde(default, alias = "licenseText", deserialize_with = "deserialize_nullable_string")]
	pub license_text: String,
	/// Package summary description, if reported.
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	pub description: String,
	/// Source workspace / manifest label (populated by project scanners or `fold-license`).
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	pub from: String,
}

impl Ord for LicenseRecord {
	fn cmp(&self, other: &Self) -> Ordering {
		(
			&self.name,
			&self.version,
			&self.license,
			&self.from,
			&self.authors,
			&self.repository,
			&self.license_file,
			&self.description,
			&self.license_text,
		)
			.cmp(&(
				&other.name,
				&other.version,
				&other.license,
				&other.from,
				&other.authors,
				&other.repository,
				&other.license_file,
				&other.description,
				&other.license_text,
			))
	}
}

impl PartialOrd for LicenseRecord {
	fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
		Some(self.cmp(other))
	}
}

impl LicenseRecord {
	/// Merges non-empty fields from `other` into `self` when deduplicating `(name, version)` records.
	pub fn merge_missing_from(&mut self, other: &Self) {
		if self.authors.is_empty() && !other.authors.is_empty() {
			self.authors.clone_from(&other.authors);
		}
		if self.repository.is_empty() && !other.repository.is_empty() {
			self.repository.clone_from(&other.repository);
		}
		if self.license.is_empty() && !other.license.is_empty() {
			self.license.clone_from(&other.license);
		}
		if self.license_file.is_empty() && !other.license_file.is_empty() {
			self.license_file.clone_from(&other.license_file);
		}
		if self.license_text.is_empty() && !other.license_text.is_empty() {
			self.license_text.clone_from(&other.license_text);
		}
		if self.description.is_empty() && !other.description.is_empty() {
			self.description.clone_from(&other.description);
		}
		if self.from.is_empty() && !other.from.is_empty() {
			self.from.clone_from(&other.from);
		}
	}
}

/// Errors returned while scanning projects, decoding/parsing inputs, auditing policies, or rendering templates.
#[derive(Debug)]
pub enum ExtrudeError {
	/// I/O failure reading input/template or writing output.
	Io(io::Error),
	/// Input bytes could not be decoded as UTF-8 or UTF-16 (with BOM).
	Encoding(String),
	/// Input JSON is syntactically invalid or does not match a supported license report schema.
	JsonParse(String),
	/// Direct project scan (`cargo metadata` or `node_modules`) failed.
	ProjectScan(String),
	/// Malformed block directive (`{{#each}}`, `{{#if}}`, `{{#unless}}`) in template.
	TemplateSyntax(String),
	/// Header + footer line counts exceed total lines in legacy line-sliced template mode.
	TemplateBounds {
		/// Number of lines in the template file.
		total_lines: usize,
		/// Requested header line count.
		header_lines: usize,
		/// Requested footer line count.
		footer_lines: usize,
	},
	/// Invalid regular expression passed to filter or policy flags.
	InvalidRegex {
		/// Flag or field name (`match-name`, `match-license`, `allow-license`, `deny-license`).
		field: &'static str,
		/// Underlying `regex` compile error.
		source: regex::Error,
	},
	/// One or more packages violated license audit policy rules.
	PolicyViolation {
		/// Packages matching `--deny-license` or failing `--allow-license`.
		disallowed: Vec<String>,
		/// Packages missing an SPDX license expression when `--fail-on-missing-license` is active.
		missing_license: Vec<String>,
		/// Packages missing full license text when `--fail-on-missing-text` is active.
		missing_text: Vec<String>,
	},
}

impl fmt::Display for ExtrudeError {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::Io(err) => write!(f, "I/O error: {err}"),
			Self::Encoding(msg) => write!(f, "text encoding error: {msg}"),
			Self::JsonParse(msg) => write!(f, "failed to parse license JSON: {msg}"),
			Self::ProjectScan(msg) => write!(f, "project scan failed: {msg}"),
			Self::TemplateSyntax(msg) => write!(f, "template syntax error: {msg}"),
			Self::TemplateBounds {
				total_lines,
				header_lines,
				footer_lines,
			} => write!(
				f,
				"template has {total_lines} line(s), which is fewer than header_lines ({header_lines}) + footer_lines ({footer_lines})"
			),
			Self::InvalidRegex { field, source } => write!(f, "invalid `{field}` regex pattern: {source}"),
			Self::PolicyViolation {
				disallowed,
				missing_license,
				missing_text,
			} => {
				write!(f, "license policy check failed:")?;
				if !disallowed.is_empty() {
					write!(f, " disallowed=[{}]", disallowed.join(", "))?;
				}
				if !missing_license.is_empty() {
					write!(f, " missing_license=[{}]", missing_license.join(", "))?;
				}
				if !missing_text.is_empty() {
					write!(f, " missing_license_text=[{}]", missing_text.join(", "))?;
				}
				Ok(())
			}
		}
	}
}

impl std::error::Error for ExtrudeError {
	fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
		match self {
			Self::Io(err) => Some(err),
			Self::InvalidRegex { source, .. } => Some(source),
			Self::Encoding(_)
			| Self::JsonParse(_)
			| Self::ProjectScan(_)
			| Self::TemplateSyntax(_)
			| Self::TemplateBounds { .. }
			| Self::PolicyViolation { .. } => None,
		}
	}
}

impl From<io::Error> for ExtrudeError {
	fn from(err: io::Error) -> Self {
		Self::Io(err)
	}
}

/// Normalizes pipe-separated author strings (as emitted by `cargo-license`, e.g. `"Alice|Bob"`)
/// into clean `", "`-separated lists so Markdown tables and prose are never broken by raw `|` characters.
#[must_use]
pub fn normalize_authors_str(raw: &str) -> String {
	let trimmed = raw.trim();
	if trimmed.is_empty() {
		return String::new();
	}
	if trimmed.contains('|') {
		trimmed
			.split('|')
			.map(str::trim)
			.filter(|s| !s.is_empty())
			.collect::<Vec<_>>()
			.join(", ")
	} else {
		trimmed.to_owned()
	}
}

pub(crate) fn deserialize_nullable_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
	D: Deserializer<'de>,
{
	let opt = Option::<String>::deserialize(deserializer)?;
	Ok(opt.unwrap_or_default())
}

#[derive(Deserialize)]
#[serde(untagged)]
enum StringOrVec {
	Str(String),
	Vec(Vec<String>),
}

pub(crate) fn deserialize_authors<'de, D>(deserializer: D) -> Result<String, D::Error>
where
	D: Deserializer<'de>,
{
	let opt = Option::<StringOrVec>::deserialize(deserializer)?;
	Ok(match opt {
		Some(StringOrVec::Str(s)) => normalize_authors_str(&s),
		Some(StringOrVec::Vec(v)) => v.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", "),
		None => String::new(),
	})
}

pub(crate) fn deserialize_string_or_vec_comma<'de, D>(deserializer: D) -> Result<String, D::Error>
where
	D: Deserializer<'de>,
{
	let opt = Option::<StringOrVec>::deserialize(deserializer)?;
	Ok(match opt {
		Some(StringOrVec::Str(s)) => s,
		Some(StringOrVec::Vec(v)) => v.join(", "),
		None => String::new(),
	})
}
