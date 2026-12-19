//! Offline, explicitly scoped reviews. Standard terms never replace package text.
use crate::{
	ExtrudeError, LicenseRecord,
	supplements::{Text, bad, identities, read_text},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
	collections::{BTreeMap, BTreeSet},
	fmt::Write,
	fs,
	path::{Path, PathBuf},
};

/// Require a minimal satisfying set of whole SPDX requirements, including exceptions.
/// An OR must not introduce unused choices.
///
/// # Errors
/// Reject invalid syntax, duplicate, incomplete or redundant choices.
pub fn validate_selection(declared: &str, selected: &[String]) -> Result<(), ExtrudeError> {
	let expr = spdx::Expression::parse(declared).map_err(|e| bad(format!("invalid SPDX expression: {e}")))?;
	let choices: BTreeSet<_> = selected.iter().map(String::as_str).collect();
	if choices.len() != selected.len() || !expr.evaluate(|atom| choices.contains(atom.to_string().as_str())) {
		return Err(bad(format!("incomplete or duplicate choice for {declared}")));
	}
	for omit in &choices {
		if expr.evaluate(|atom| {
			let key = atom.to_string();
			key != *omit && choices.contains(key.as_str())
		}) {
			return Err(bad(format!("unused or redundant choice: {omit}")));
		}
	}
	Ok(())
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Decision {
	Approved,
	NotDistributed,
	Pending,
	Rejected,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
enum Attribution {
	NotFound { evidence: String },
	Provided { files: Vec<Text> },
	Unchecked,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
	package: String,
	declared: String,
	integrity: String,
	locked_source: String,
	source: String,
	decision: Decision,
	reviewer: String,
	reason: String,
	selected: Vec<String>,
	authors: String,
	attribution: Attribution,
	#[serde(default)]
	existing_text_sha256: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Standard {
	origin: String,
	document: Text,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
	scope: String,
	standards: BTreeMap<String, Standard>,
	packages: Vec<Entry>,
	#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
	artifacts: BTreeMap<String, String>,
}

/// A validated policy and the remaining gaps. Use the serialized form for auditing.
#[derive(Debug, Serialize)]
pub struct Outcome {
	#[serde(flatten)]
	plan: Plan,
	/// Missing package texts without a selection or verified scope decision.
	pub unresolved: Vec<String>,
	/// Pending or rejected decisions. Do not distribute when nonempty.
	pub blocked: Vec<String>,
	/// Release appendix containing attribution and shared standard texts.
	#[serde(skip)]
	pub markdown: String,
}

fn fenced(out: &mut String, text: &str) {
	let fence = "~".repeat(
		3.max(
			text.lines()
				.map(|l| l.trim_start().chars().take_while(|&c| c == '~').count() + 1)
				.max()
				.unwrap_or_default(),
		),
	);
	writeln!(out, "\n{fence}text\n{text}\n{fence}\n").unwrap();
}
fn present(value: &str) -> bool {
	!value.trim().is_empty() && !value.contains(['\0', '\r', '\n'])
}
fn url(value: &str) -> bool {
	value.starts_with("https://") && value.len() > 8 && !value.contains(char::is_whitespace) && !value.contains(['<', '>'])
}

fn render_entry(out: &mut String, dir: &Path, entry: &Entry) -> Result<(), ExtrudeError> {
	let key = &entry.package;
	if !present(&entry.authors) {
		return Err(bad(format!("missing attribution: {key}")));
	}
	validate_selection(&entry.declared, &entry.selected).map_err(|e| bad(format!("{key}: {e}")))?;
	writeln!(
		out,
		"\n### {key}\n\n- Source: <{}>\n- Authors: {}\n- Declared: {}\n- Selected: {}\n",
		entry.source,
		entry.authors,
		entry.declared,
		entry.selected.join(" AND ")
	)
	.unwrap();
	match &entry.attribution {
		Attribution::Provided { files } if !files.is_empty() => {
			for file in files {
				fenced(out, &read_text(dir, file)?);
			}
		}
		Attribution::NotFound { evidence } if present(evidence) => {}
		_ => return Err(bad(format!("unverified package notices: {key}"))),
	}
	Ok(())
}

fn check_artifacts(plan: &Plan, paths: &[PathBuf]) -> Result<(), ExtrudeError> {
	let mut actual = BTreeMap::new();
	for path in paths {
		let name = path
			.file_name()
			.and_then(|s| s.to_str())
			.ok_or_else(|| bad("invalid artifact name"))?;
		if !path.symlink_metadata()?.is_file() || actual.contains_key(name) {
			return Err(bad(format!("invalid or duplicate artifact: {name}")));
		}
		let mut digest = Sha256::new();
		let size = std::io::copy(&mut fs::File::open(path)?, &mut digest)?;
		if size == 0 {
			return Err(bad(format!("empty artifact: {name}")));
		}
		actual.insert(name.to_owned(), format!("{:x}", digest.finalize()));
	}
	if actual != plan.artifacts || (actual.is_empty() && plan.packages.iter().any(|e| e.decision == Decision::NotDistributed)) {
		return Err(bad("review artifact set or digest mismatch; recheck distribution scope"));
	}
	Ok(())
}

/// Validate all scoped reviews against the inventory and its matching lockfiles.
/// The plan is trusted reviewer input. This does not authenticate input reports.
///
/// # Errors
/// Reject stale, ambiguous or invalid evidence. Inspect blocked and unresolved before release.
pub fn evaluate(
	records: &[LicenseRecord],
	file: &Path,
	scope: &str,
	cargo: Option<&Path>,
	npm: Option<&Path>,
	artifacts: &[PathBuf],
) -> Result<Outcome, ExtrudeError> {
	let plan: Plan = serde_json::from_slice(&fs::read(file)?).map_err(|e| bad(format!("invalid review: {e}")))?;
	if plan.scope != scope || !present(scope) || plan.packages.is_empty() {
		return Err(bad("missing reviews or wrong scope"));
	}
	check_artifacts(&plan, artifacts)?;
	let dir = file.parent().unwrap_or(Path::new("."));
	let ids = identities(cargo, npm)?;
	let mut seen = BTreeSet::new();
	let mut blocked = Vec::new();
	let mut used = BTreeSet::new();
	let mut unresolved: BTreeSet<_> = records
		.iter()
		.filter(|r| r.license_text.trim().is_empty())
		.map(|r| format!("{}@{}", r.name, r.version))
		.collect();
	let mut markdown = format!(
		"\n## License selections for {scope}\n\nThe following selections apply to this distribution. Original package expressions are retained. Standard texts are listed once below.\n"
	);
	for entry in &plan.packages {
		let key = &entry.package;
		if !seen.insert(key) || !url(&entry.source) || !present(&entry.reviewer) || !present(&entry.reason) {
			return Err(bad(format!("duplicate or incomplete review: {key}")));
		}
		let mut matches = records.iter().filter(|r| format!("{}@{}", r.name, r.version) == *key);
		let r = matches.next().ok_or_else(|| bad(format!("reviewed package absent: {key}")))?;
		let hash = (!r.license_text.trim().is_empty()).then(|| format!("{:x}", Sha256::digest(r.license_text.as_bytes())));
		if matches.next().is_some()
			|| entry.declared != r.license.trim()
			|| entry.integrity.is_empty()
			|| !present(&entry.locked_source)
			|| !ids.get(key).is_some_and(|s| {
				s.len() == 1
					&& s.first()
						.is_some_and(|(pin, src)| pin.as_ref() == Some(&entry.integrity) && src.as_ref() == Some(&entry.locked_source))
			})
			|| entry.existing_text_sha256 != hash
		{
			return Err(bad(format!("review no longer matches inventory: {key}")));
		}
		if entry.decision == Decision::NotDistributed {
			if !entry.selected.is_empty() || !matches!(entry.attribution, Attribution::Unchecked) || !present(&entry.authors) {
				return Err(bad(format!("invalid distribution scope decision: {key}")));
			}
			unresolved.remove(key);
			continue;
		}
		if entry.decision != Decision::Approved {
			blocked.push(key.clone());
			continue;
		}
		render_entry(&mut markdown, dir, entry)?;
		used.extend(entry.selected.iter().cloned());
		unresolved.remove(key);
	}
	for id in used {
		let standard = plan.standards.get(&id).ok_or_else(|| bad(format!("missing standard text: {id}")))?;
		if !url(&standard.origin) {
			return Err(bad(format!("invalid standard origin: {id}")));
		}
		writeln!(markdown, "\n### {id}\n\n<{}>", standard.origin).unwrap();
		fenced(&mut markdown, &read_text(dir, &standard.document)?);
	}
	Ok(Outcome {
		plan,
		blocked,
		unresolved: unresolved.into_iter().collect(),
		markdown,
	})
}
