//! Offline notice supplements pinned to exact package versions and lockfile identities.
use crate::{ExtrudeError, LicenseRecord};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
	collections::{BTreeMap, BTreeSet},
	fs,
	path::{Component, Path},
};

pub(crate) fn bad(reason: impl Into<String>) -> ExtrudeError {
	ExtrudeError::ProjectScan(reason.into())
}

#[derive(Deserialize)]
struct CargoLock {
	package: Vec<Package>,
}
#[derive(Deserialize)]
struct Package {
	name: String,
	version: String,
	checksum: Option<String>,
	source: Option<String>,
}
#[derive(Deserialize)]
struct NodeLock {
	packages: BTreeMap<String, Node>,
}
#[derive(Deserialize)]
struct Node {
	name: Option<String>,
	version: Option<String>,
	integrity: Option<String>,
	resolved: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Group {
	files: BTreeMap<String, Text>,
	packages: BTreeMap<String, Pin>,
}
#[derive(Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub(crate) struct Text {
	pub(crate) file: String,
	pub(crate) sha256: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Pin {
	license: String,
	integrity: String,
}

type Ids = BTreeMap<String, BTreeSet<(Option<String>, Option<String>)>>;
pub(crate) fn identities(cargo: Option<&Path>, npm: Option<&Path>) -> Result<Ids, ExtrudeError> {
	let mut ids = Ids::new();
	if let Some(file) = cargo {
		let lock: CargoLock = toml::from_str(&fs::read_to_string(file)?).map_err(|e| bad(format!("invalid Cargo.lock: {e}")))?;
		for p in lock.package {
			ids.entry(format!("{}@{}", p.name, p.version))
				.or_default()
				.insert((p.checksum.or_else(|| p.source.clone()), p.source));
		}
	}
	if let Some(file) = npm {
		let lock: NodeLock = serde_json::from_slice(&fs::read(file)?).map_err(|e| bad(format!("invalid npm lock: {e}")))?;
		for (location, p) in lock.packages {
			if let (Some((_, folder)), Some(version)) = (location.rsplit_once("node_modules/"), p.version) {
				let name = p.name.as_deref().unwrap_or(folder);
				ids.entry(format!("{name}@{version}"))
					.or_default()
					.insert((p.integrity, p.resolved));
			}
		}
	}
	Ok(ids)
}

pub(crate) fn read_text(dir: &Path, ref_: &Text) -> Result<String, ExtrudeError> {
	let mut parts = Path::new(&ref_.file).components();
	if !matches!(parts.next(), Some(Component::Normal(_))) || parts.next().is_some() || ref_.file.contains(['\\', '/', ':']) {
		return Err(bad("expected a sibling license file"));
	}
	let path = dir.join(&ref_.file);
	if !path.symlink_metadata()?.is_file() {
		return Err(bad("expected a regular license file"));
	}
	let data = fs::read(path)?;
	if format!("{:x}", Sha256::digest(&data)) != ref_.sha256 {
		return Err(bad(format!("license digest mismatch: {}", ref_.file)));
	}
	let text = std::str::from_utf8(&data)
		.map_err(|e| bad(e.to_string()))?
		.trim_start_matches('\u{feff}');
	if text.trim().is_empty() || text.contains('\0') {
		return Err(bad("empty or invalid license text"));
	}
	Ok(text.to_owned())
}

/// Maps package names with versions to their verified supplement origins.
pub type Origins = BTreeMap<String, String>;

/// Fill missing texts only. Pass lockfiles belonging to the scanned projects.
/// Each key must identify one locked artifact across all supplied inputs.
///
/// # Errors
/// Invalid files, conflicting mappings or mismatched pins fail before any record changes.
pub fn supplement(records: &mut [LicenseRecord], index: &Path, cargo: Option<&Path>, npm: Option<&Path>) -> Result<Origins, ExtrudeError> {
	let ids = identities(cargo, npm)?;
	let groups: BTreeMap<String, Group> =
		serde_json::from_slice(&fs::read(index)?).map_err(|e| bad(format!("invalid supplement index: {e}")))?;
	let mut entries = BTreeMap::new();
	for (source, group) in groups {
		if !source.starts_with("https://") || source.contains(char::is_whitespace) || group.files.is_empty() {
			return Err(bad("expected an HTTPS origin and nonempty file list"));
		}
		let mut texts = Vec::new();
		for (name, file) in group.files {
			let text = read_text(index.parent().unwrap_or(Path::new(".")), &file)?;
			let text = text.trim();
			texts.push(format!("{source}{name}\n\n{text}"));
		}
		let text = texts.join("\n\n");
		for (key, pin) in group.packages {
			if entries.insert(key.clone(), (pin, source.clone(), text.clone())).is_some() {
				return Err(bad(format!("duplicate supplement for {key}")));
			}
		}
	}
	let mut origins = Origins::new();
	let mut pending = Vec::new();
	for (i, r) in records.iter().enumerate() {
		if !r.license_text.trim().is_empty() {
			continue;
		}
		let key = format!("{}@{}", r.name, r.version);
		if let Some((pin, source, text)) = entries.get(&key) {
			if pin.license.is_empty()
				|| pin.license != r.license.trim()
				|| pin.integrity.is_empty()
				|| !ids
					.get(&key)
					.is_some_and(|set| set.len() == 1 && set.first().and_then(|p| p.0.as_ref()) == Some(&pin.integrity))
			{
				return Err(bad(format!("license or locked source mismatch: {key}")));
			}
			origins.insert(key, source.clone());
			pending.push((i, text));
		}
	}
	for (i, text) in pending {
		records[i].license_text.clone_from(text);
	}
	Ok(origins)
}

/// Machine-readable findings without private paths or license text.
#[derive(Debug, Serialize)]
pub struct Audit<'a> {
	/// Number of filtered records.
	pub total: usize,
	/// Exact package versions with no full text after supplementation.
	pub missing: Vec<String>,
	/// Sources used for supplements.
	pub supplemented: &'a Origins,
}
/// Build an audit for the records after filtering and supplementation.
#[must_use]
pub fn report<'a>(records: &[LicenseRecord], origins: &'a Origins) -> Audit<'a> {
	let missing = records
		.iter()
		.filter(|r| r.license_text.trim().is_empty())
		.map(|r| format!("{}@{}", r.name, r.version))
		.collect();
	Audit {
		total: records.len(),
		missing,
		supplemented: origins,
	}
}
