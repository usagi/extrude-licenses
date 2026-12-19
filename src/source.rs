//! Multi-source license collectors: direct Cargo (`cargo metadata`) & Node.js (`node_modules`) project
//! scanners plus auto-detected JSON parsers (`cargo-license`, `fold-license`, `license-checker`, `pnpm`).

use std::{
	collections::{BTreeMap, HashMap, HashSet, VecDeque},
	env, fs,
	path::{Path, PathBuf},
	process::Command,
};

use serde::{Deserialize, Deserializer};
use strip_bom::StripBom;

use crate::{
	encoding::{collect_license_texts_in_dir, decode_text_bytes, read_text_file_lossy},
	model::{
		ExtrudeError, LicenseRecord, deserialize_authors, deserialize_nullable_string, deserialize_string_or_vec_comma,
		normalize_authors_str,
	},
};

/// Options controlling direct project scanning (`--project` / `-p`).
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, Copy, Default)]
pub struct ScanOptions {
	/// Include Cargo `[dev-dependencies]` (excluded by default so test-only crates do not pollute release notices).
	pub include_dev: bool,
	/// Include Cargo `[build-dependencies]` (excluded by default so build-script-only tools are omitted).
	pub include_build: bool,
	/// Include the workspace root package(s) themselves in the output.
	pub include_root: bool,
}

/// Scans a project directory or manifest path (`Cargo.toml` and/or `package.json` / `node_modules`),
/// automatically collecting Rust and/or Node.js dependencies and their full `LICENSE*` / `NOTICE*` texts.
///
/// If a directory contains **both** `Cargo.toml` and `package.json` (e.g. a Tauri or Rust + Web monorepo),
/// both ecosystems are collected in one pass.
///
/// # Errors
///
/// Returns [`ExtrudeError::ProjectScan`] if `path` does not exist, contains neither a Cargo nor a Node.js project,
/// or if `cargo metadata` fails.
pub fn collect_project(path: &Path, options: ScanOptions) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	collect_project_with_cargo(path, options, CargoScan::default())
}

/// Cargo metadata settings. Node scans are unaffected.
#[derive(Clone, Copy, Debug, Default)]
pub struct CargoScan<'a> {
	/// Target triple for cargo metadata --filter-platform.
	pub target: Option<&'a str>,
	/// Require an up-to-date lockfile and forbid network access.
	pub frozen: bool,
}

/// Scan a project with explicit Cargo resolution settings.
///
/// # Errors
/// Returns a project scan error for missing inputs or failed Cargo resolution.
pub fn collect_project_with_cargo(path: &Path, options: ScanOptions, cargo: CargoScan<'_>) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	collect_project_scoped(path, options, cargo, false)
}

/// Scan a project, optionally skipping paths through procedural macros.
/// Macro-generated code can remain in a product even when its generator is excluded.
///
/// # Errors
/// Returns an error on unavailable inputs or failed Cargo resolution.
pub fn collect_project_scoped(
	path: &Path,
	options: ScanOptions,
	cargo: CargoScan<'_>,
	exclude_proc_macros: bool,
) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	if !path.exists() {
		return Err(ExtrudeError::ProjectScan(format!("path does not exist: {}", path.display())));
	}

	if path.is_file() {
		let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or_default();
		if fname.eq_ignore_ascii_case("Cargo.toml") {
			return scan_cargo(path, options, cargo, exclude_proc_macros);
		}
		if fname.eq_ignore_ascii_case("package.json") {
			return collect_node_project(path, options);
		}
		return Err(ExtrudeError::ProjectScan(format!(
			"unsupported manifest file `{}` (expected `Cargo.toml`, `package.json`, or a project directory)",
			path.display()
		)));
	}

	let has_cargo = path.join("Cargo.toml").is_file();
	let has_node = path.join("package.json").is_file() || path.join("node_modules").is_dir();

	if !has_cargo && !has_node {
		return Err(ExtrudeError::ProjectScan(format!(
			"no `Cargo.toml`, `package.json`, or `node_modules` found in {}",
			path.display()
		)));
	}

	let mut records = Vec::new();
	if has_cargo {
		records.extend(scan_cargo(&path.join("Cargo.toml"), options, cargo, exclude_proc_macros)?);
	}
	if has_node {
		records.extend(collect_node_project(path, options)?);
	}
	Ok(records)
}

/// Collects Rust dependencies directly via `cargo metadata --format-version 1` (no `cargo-license` required)
/// and loads each crate's full `LICENSE*` / `COPYING*` / `NOTICE*` text from disk.
///
/// # Errors
///
/// Returns [`ExtrudeError::ProjectScan`] if `cargo metadata` fails or its JSON output cannot be parsed.
pub fn collect_cargo_project(path: &Path, options: ScanOptions) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	scan_cargo(path, options, CargoScan::default(), false)
}

fn scan_cargo(
	path: &Path,
	options: ScanOptions,
	cargo: CargoScan<'_>,
	exclude_proc_macros: bool,
) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	let manifest_path = if path.is_dir() {
		path.join("Cargo.toml")
	} else {
		path.to_path_buf()
	};
	if !manifest_path.is_file() {
		return Err(ExtrudeError::ProjectScan(format!(
			"Cargo manifest not found: {}",
			manifest_path.display()
		)));
	}

	let origin_label = manifest_path
		.parent()
		.and_then(Path::file_name)
		.and_then(|s| s.to_str())
		.unwrap_or("cargo")
		.to_owned();

	let cargo_bin = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
	let mut cmd = Command::new(cargo_bin);
	cmd.args(["metadata", "--format-version", "1", "--manifest-path"])
		.arg(&manifest_path);
	if let Some(target) = cargo.target {
		cmd.arg("--filter-platform").arg(target);
	}
	if cargo.frozen {
		cmd.arg("--frozen");
	}
	let output = cmd
		.output()
		.map_err(|e| ExtrudeError::ProjectScan(format!("failed to invoke `cargo metadata`: {e}")))?;

	if !output.status.success() {
		let stderr = String::from_utf8_lossy(&output.stderr);
		return Err(ExtrudeError::ProjectScan(format!("`cargo metadata` failed: {}", stderr.trim())));
	}

	let meta: CargoMetadata =
		serde_json::from_slice(&output.stdout).map_err(|e| ExtrudeError::ProjectScan(format!("invalid `cargo metadata` JSON: {e}")))?;

	let workspace_set: HashSet<&str> = meta.workspace_members.iter().map(String::as_str).collect();
	let reachable_ids = reachable(&meta, options, exclude_proc_macros);
	let mut out = Vec::new();
	for pkg in &meta.packages {
		let is_workspace_member = workspace_set.contains(pkg.id.as_str());
		if is_workspace_member && !options.include_root {
			continue;
		}
		if let Some(reachable) = &reachable_ids
			&& !reachable.contains(pkg.id.as_str())
		{
			continue;
		}

		let pkg_dir = Path::new(&pkg.manifest_path).parent();
		let (license_file, license_text) = pkg_dir.map_or_else(
			|| (pkg.license_file.clone().unwrap_or_default(), String::new()),
			|dir| collect_license_texts_in_dir(dir, pkg.license_file.as_deref()),
		);
		let repository = pkg.repository.clone().or_else(|| pkg.homepage.clone()).unwrap_or_default();

		out.push(LicenseRecord {
			name: pkg.name.clone(),
			version: pkg.version.clone(),
			authors: pkg
				.authors
				.iter()
				.map(|s| s.trim())
				.filter(|s| !s.is_empty())
				.collect::<Vec<_>>()
				.join(", "),
			repository,
			license: pkg.license.clone().unwrap_or_default(),
			license_file,
			license_text,
			description: pkg.description.clone().unwrap_or_default(),
			from: origin_label.clone(),
		});
	}

	Ok(out)
}

fn reachable(meta: &CargoMetadata, options: ScanOptions, exclude_proc_macros: bool) -> Option<HashSet<&str>> {
	let macros: HashSet<&str> = meta
		.packages
		.iter()
		.filter(|p| exclude_proc_macros && p.targets.iter().any(|t| t.kind.iter().any(|k| k == "proc-macro")))
		.map(|p| p.id.as_str())
		.collect();

	meta.resolve.as_ref().map(|resolve| {
		let node_map: HashMap<&str, &CargoMetaNode> = resolve.nodes.iter().map(|n| (n.id.as_str(), n)).collect();
		let mut visited: HashSet<&str> = HashSet::new();
		let mut queue: VecDeque<&str> = VecDeque::new();

		if let Some(root_id) = resolve.root.as_deref() {
			queue.push_back(root_id);
		} else {
			for member in &meta.workspace_members {
				queue.push_back(member.as_str());
			}
		}

		while let Some(id) = queue.pop_front() {
			if macros.contains(id) || !visited.insert(id) {
				continue;
			}
			if let Some(node) = node_map.get(id) {
				for dep in &node.deps {
					if edge_allowed(dep, options) && !visited.contains(dep.pkg.as_str()) {
						queue.push_back(dep.pkg.as_str());
					}
				}
			}
		}
		visited
	})
}

fn edge_allowed(dep: &CargoMetaNodeDep, options: ScanOptions) -> bool {
	if dep.dep_kinds.is_empty() {
		return true;
	}
	dep.dep_kinds.iter().any(|dk| match dk.kind.as_deref() {
		Some("build") => options.include_build,
		Some("dev") => options.include_dev,
		None | Some(_) => true,
	})
}

#[derive(Deserialize)]
struct CargoMetadata {
	packages: Vec<CargoMetaPackage>,
	#[serde(default)]
	workspace_members: Vec<String>,
	resolve: Option<CargoMetaResolve>,
}

#[derive(Deserialize)]
struct CargoTarget {
	kind: Vec<String>,
}

#[derive(Deserialize)]
struct CargoMetaPackage {
	targets: Vec<CargoTarget>,
	id: String,
	name: String,
	version: String,
	#[serde(default)]
	authors: Vec<String>,
	repository: Option<String>,
	homepage: Option<String>,
	license: Option<String>,
	license_file: Option<String>,
	description: Option<String>,
	manifest_path: String,
}

#[derive(Deserialize)]
struct CargoMetaResolve {
	nodes: Vec<CargoMetaNode>,
	root: Option<String>,
}

#[derive(Deserialize)]
struct CargoMetaNode {
	id: String,
	#[serde(default)]
	deps: Vec<CargoMetaNodeDep>,
}

#[derive(Deserialize)]
struct CargoMetaNodeDep {
	pkg: String,
	#[serde(default)]
	dep_kinds: Vec<CargoMetaDepKind>,
}

#[derive(Deserialize)]
struct CargoMetaDepKind {
	kind: Option<String>,
}

/// Collects Node.js dependencies directly by walking `node_modules` (npm, pnpm, yarn, bun — no external
/// `license-checker` required) and loads each package's `LICENSE*` / `NOTICE*` text from disk.
///
/// # Errors
///
/// Returns [`ExtrudeError::ProjectScan`] if neither `package.json` nor `node_modules` is present.
pub fn collect_node_project(path: &Path, options: ScanOptions) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	let project_dir = if path.is_file() {
		path.parent().unwrap_or_else(|| Path::new("."))
	} else {
		path
	};
	let root_pkg_json = project_dir.join("package.json");
	let node_modules_dir = project_dir.join("node_modules");

	if !root_pkg_json.is_file() && !node_modules_dir.is_dir() {
		return Err(ExtrudeError::ProjectScan(format!(
			"neither `package.json` nor `node_modules` found in {}",
			project_dir.display()
		)));
	}

	let origin_label = project_dir.file_name().and_then(|s| s.to_str()).unwrap_or("node").to_owned();

	let mut by_pkg: BTreeMap<(String, String), LicenseRecord> = BTreeMap::new();

	if options.include_root
		&& root_pkg_json.is_file()
		&& let Some(rec) = read_node_package_dir(project_dir, &origin_label)
	{
		by_pkg.insert((rec.name.clone(), rec.version.clone()), rec);
	}

	if node_modules_dir.is_dir() {
		let mut visited_dirs: HashSet<PathBuf> = HashSet::new();
		walk_node_modules_dir(&node_modules_dir, &origin_label, &mut visited_dirs, &mut by_pkg);
	}

	Ok(by_pkg.into_values().collect())
}

fn walk_node_modules_dir(
	nm_dir: &Path,
	origin_label: &str,
	visited_dirs: &mut HashSet<PathBuf>,
	out: &mut BTreeMap<(String, String), LicenseRecord>,
) {
	let Ok(entries) = fs::read_dir(nm_dir) else {
		return;
	};

	for entry in entries.filter_map(Result::ok) {
		let path = entry.path();
		let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
			continue;
		};
		if !path.is_dir() {
			continue;
		}
		if name == ".pnpm" {
			// pnpm virtual store: `node_modules/.pnpm/<id>/node_modules/...`
			if let Ok(pnpm_entries) = fs::read_dir(&path) {
				for pe in pnpm_entries.filter_map(Result::ok) {
					let inner_nm = pe.path().join("node_modules");
					if inner_nm.is_dir() {
						walk_node_modules_dir(&inner_nm, origin_label, visited_dirs, out);
					}
				}
			}
			continue;
		}
		if name.starts_with('.') {
			continue;
		}
		if name.starts_with('@') {
			// Scoped package namespace `@scope/<pkg>`
			if let Ok(scoped_entries) = fs::read_dir(&path) {
				for se in scoped_entries.filter_map(Result::ok) {
					let pkg_path = se.path();
					if pkg_path.is_dir() {
						inspect_node_pkg_dir(&pkg_path, origin_label, visited_dirs, out);
					}
				}
			}
			continue;
		}

		inspect_node_pkg_dir(&path, origin_label, visited_dirs, out);
	}
}

fn inspect_node_pkg_dir(
	pkg_dir: &Path,
	origin_label: &str,
	visited_dirs: &mut HashSet<PathBuf>,
	out: &mut BTreeMap<(String, String), LicenseRecord>,
) {
	let canonical = fs::canonicalize(pkg_dir).unwrap_or_else(|_| pkg_dir.to_path_buf());
	if !visited_dirs.insert(canonical) {
		return;
	}

	if let Some(rec) = read_node_package_dir(pkg_dir, origin_label) {
		out.entry((rec.name.clone(), rec.version.clone()))
			.and_modify(|existing| existing.merge_missing_from(&rec))
			.or_insert(rec);
	}

	let nested_nm = pkg_dir.join("node_modules");
	if nested_nm.is_dir() {
		walk_node_modules_dir(&nested_nm, origin_label, visited_dirs, out);
	}
}

#[derive(Deserialize)]
struct RawNodePackageJson {
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	name: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	version: String,
	#[serde(default, deserialize_with = "deserialize_npm_license")]
	license: String,
	#[serde(default, deserialize_with = "deserialize_npm_license")]
	licenses: String,
	#[serde(default, deserialize_with = "deserialize_author_field")]
	author: String,
	#[serde(default, deserialize_with = "deserialize_contributors")]
	contributors: String,
	#[serde(default, deserialize_with = "deserialize_repo_url")]
	repository: String,
	#[serde(default, deserialize_with = "deserialize_repo_url")]
	homepage: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	description: String,
}

fn read_node_package_dir(pkg_dir: &Path, origin_label: &str) -> Option<LicenseRecord> {
	let pkg_json_path = pkg_dir.join("package.json");
	let bytes = fs::read(pkg_json_path).ok()?;
	let text = decode_text_bytes(&bytes).ok()?;
	let raw: RawNodePackageJson = serde_json::from_str(text.strip_bom()).ok()?;
	if raw.name.is_empty() {
		return None;
	}
	let license = if raw.license.is_empty() { raw.licenses } else { raw.license };
	let authors = if raw.author.is_empty() { raw.contributors } else { raw.author };
	let repository = if raw.repository.is_empty() { raw.homepage } else { raw.repository };
	let (license_file, license_text) = collect_license_texts_in_dir(pkg_dir, None);

	Some(LicenseRecord {
		name: raw.name,
		version: raw.version,
		authors,
		repository,
		license,
		license_file,
		license_text,
		description: raw.description,
		from: origin_label.to_owned(),
	})
}

/// Parses license records from raw bytes (UTF-8 / UTF-8 BOM / UTF-16LE BOM / UTF-16BE BOM).
///
/// # Errors
///
/// Returns [`ExtrudeError::Encoding`] or [`ExtrudeError::JsonParse`] on malformed input.
pub fn parse_licenses_bytes(bytes: &[u8]) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	let text = decode_text_bytes(bytes)?;
	parse_licenses_json(&text)
}

/// Parses license records from raw bytes and resolves relative `license_file` paths against `base_dir`
/// whenever `license_text` is not already embedded in the JSON.
///
/// # Errors
///
/// Returns [`ExtrudeError::Encoding`] or [`ExtrudeError::JsonParse`] on malformed input.
pub fn parse_licenses_bytes_with_base_dir(bytes: &[u8], base_dir: Option<&Path>) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	let mut records = parse_licenses_bytes(bytes)?;
	if let Some(dir) = base_dir {
		populate_license_texts_from_paths(&mut records, dir);
	}
	Ok(records)
}

fn populate_license_texts_from_paths(records: &mut [LicenseRecord], base_dir: &Path) {
	for rec in records {
		if !rec.license_text.is_empty() || rec.license_file.is_empty() {
			continue;
		}
		let p = Path::new(&rec.license_file);
		let resolved = if p.is_absolute() { p.to_path_buf() } else { base_dir.join(p) };
		if let Some(text) = read_text_file_lossy(&resolved) {
			rec.license_text = text;
		}
	}
}

/// Parses license records from a JSON string, automatically detecting:
/// - `cargo-license -j`, `fold-license --format json`, or `extrude-licenses --preset json` top-level arrays (`[...]`)
/// - `license-checker --json` top-level package maps (`{ "pkg@ver": { ... } }`)
/// - `pnpm licenses list --json` top-level SPDX license maps (`{ "MIT": [ { ... } ] }`)
///
/// # Errors
///
/// Returns [`ExtrudeError::JsonParse`] if the JSON syntax or schema is invalid.
pub fn parse_licenses_json(source: &str) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	let clean = source.strip_bom().trim();
	let root: serde_json::Value = serde_json::from_str(clean).map_err(|e| ExtrudeError::JsonParse(e.to_string()))?;

	match root {
		serde_json::Value::Array(items) => parse_cargo_or_fold_array(items),
		serde_json::Value::Object(map) => {
			if map.is_empty() {
				return Ok(Vec::new());
			}
			let is_pnpm_license_map = map.values().all(serde_json::Value::is_array);
			if is_pnpm_license_map {
				parse_pnpm_license_map(map)
			} else {
				parse_license_checker_map(map)
			}
		}
		other => Err(ExtrudeError::JsonParse(format!(
			"expected a JSON array (`[...]`) or object (`{{...}}`), got {}",
			json_kind_name(&other)
		))),
	}
}

fn json_kind_name(val: &serde_json::Value) -> &'static str {
	match val {
		serde_json::Value::Null => "null",
		serde_json::Value::Bool(_) => "boolean",
		serde_json::Value::Number(_) => "number",
		serde_json::Value::String(_) => "string",
		serde_json::Value::Array(_) => "array",
		serde_json::Value::Object(_) => "object",
	}
}

#[derive(Deserialize)]
struct RawCargoOrFoldEntry {
	name: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	version: String,
	#[serde(default, deserialize_with = "deserialize_authors")]
	authors: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	repository: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	homepage: String,
	#[serde(default, deserialize_with = "deserialize_string_or_vec_comma")]
	license: String,
	#[serde(default, alias = "licenseFile", deserialize_with = "deserialize_nullable_string")]
	license_file: String,
	#[serde(default, alias = "licenseText", deserialize_with = "deserialize_nullable_string")]
	license_text: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	description: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	from: String,
}

fn parse_cargo_or_fold_array(items: Vec<serde_json::Value>) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	let mut out = Vec::with_capacity(items.len());
	for (idx, item) in items.into_iter().enumerate() {
		let raw: RawCargoOrFoldEntry =
			serde_json::from_value(item).map_err(|e| ExtrudeError::JsonParse(format!("array entry #{idx}: {e}")))?;
		let repository = if raw.repository.is_empty() { raw.homepage } else { raw.repository };
		out.push(LicenseRecord {
			name: raw.name,
			version: raw.version,
			authors: raw.authors,
			repository,
			license: raw.license,
			license_file: raw.license_file,
			license_text: raw.license_text,
			description: raw.description,
			from: raw.from,
		});
	}
	Ok(out)
}

#[derive(Deserialize)]
struct RawLicenseCheckerEntry {
	#[serde(default, alias = "license", deserialize_with = "deserialize_npm_license")]
	licenses: String,
	#[serde(default, deserialize_with = "deserialize_repo_url")]
	repository: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	publisher: String,
	#[serde(default, deserialize_with = "deserialize_author_field")]
	author: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	email: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	url: String,
	#[serde(default, alias = "licenseFile", deserialize_with = "deserialize_nullable_string")]
	license_file: String,
	#[serde(default, alias = "licenseText", deserialize_with = "deserialize_nullable_string")]
	license_text: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	description: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	path: String,
}

fn parse_license_checker_map(map: serde_json::Map<String, serde_json::Value>) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	let mut out = Vec::with_capacity(map.len());
	for (key, value) in map {
		let raw: RawLicenseCheckerEntry =
			serde_json::from_value(value).map_err(|e| ExtrudeError::JsonParse(format!("package `{key}`: {e}")))?;
		let (name, version) = split_npm_package_key(&key);
		let base_author = if raw.publisher.is_empty() {
			raw.author
		} else {
			normalize_authors_str(&raw.publisher)
		};
		let authors = match (base_author.is_empty(), raw.email.is_empty()) {
			(false, false) => format!("{base_author} <{}>", raw.email),
			(false, true) => base_author,
			(true, false) => format!("<{}>", raw.email),
			(true, true) => String::new(),
		};
		let repository = if raw.repository.is_empty() { raw.url } else { raw.repository };

		let mut license_text = raw.license_text;
		if license_text.is_empty() && !raw.path.is_empty() {
			let pkg_path = Path::new(&raw.path);
			if pkg_path.is_dir() {
				let (_, discovered_text) = collect_license_texts_in_dir(pkg_path, Some(&raw.license_file));
				license_text = discovered_text;
			}
		}

		out.push(LicenseRecord {
			name,
			version,
			authors,
			repository,
			license: raw.licenses,
			license_file: raw.license_file,
			license_text,
			description: raw.description,
			from: String::new(),
		});
	}
	Ok(out)
}

/// Splits `"pkg@1.2.3"` or `"@scope/pkg@1.2.3"` safely into `(name, version)`.
///
/// Keys without a version suffix (such as `"@scope/pkg"` or `"local-pkg"`) return `(key, "")` without panicking.
#[must_use]
pub fn split_npm_package_key(key: &str) -> (String, String) {
	if let Some(at_idx) = key.rfind('@')
		&& at_idx > 0
	{
		return (key[..at_idx].to_owned(), key[at_idx + 1..].to_owned());
	}
	(key.to_owned(), String::new())
}

#[derive(Deserialize)]
struct RawPnpmEntry {
	name: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	version: String,
	#[serde(default)]
	versions: Vec<String>,
	#[serde(default)]
	paths: Vec<String>,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	path: String,
	#[serde(default, deserialize_with = "deserialize_author_field")]
	author: String,
	#[serde(default, deserialize_with = "deserialize_repo_url")]
	homepage: String,
	#[serde(default, deserialize_with = "deserialize_repo_url")]
	repository: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	license: String,
	#[serde(default, deserialize_with = "deserialize_nullable_string")]
	description: String,
}

fn parse_pnpm_license_map(map: serde_json::Map<String, serde_json::Value>) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	let mut out = Vec::new();
	for (spdx_key, arr_val) in map {
		let entries: Vec<RawPnpmEntry> =
			serde_json::from_value(arr_val).map_err(|e| ExtrudeError::JsonParse(format!("pnpm license group `{spdx_key}`: {e}")))?;
		for entry in entries {
			let license = if entry.license.is_empty() {
				spdx_key.clone()
			} else {
				entry.license
			};
			let repository = if entry.repository.is_empty() {
				entry.homepage
			} else {
				entry.repository
			};
			if entry.versions.is_empty() {
				let (license_file, license_text) = if entry.path.is_empty() {
					(String::new(), String::new())
				} else {
					collect_license_texts_in_dir(Path::new(&entry.path), None)
				};
				out.push(LicenseRecord {
					name: entry.name,
					version: entry.version,
					authors: entry.author,
					repository,
					license,
					license_file,
					license_text,
					description: entry.description,
					from: String::new(),
				});
			} else {
				for (idx, ver) in entry.versions.into_iter().enumerate() {
					let (license_file, license_text) = entry
						.paths
						.get(idx)
						.or_else(|| entry.paths.first())
						.filter(|p| !p.is_empty())
						.map_or_else(
							|| (String::new(), String::new()),
							|p| collect_license_texts_in_dir(Path::new(p), None),
						);
					out.push(LicenseRecord {
						name: entry.name.clone(),
						version: ver,
						authors: entry.author.clone(),
						repository: repository.clone(),
						license: license.clone(),
						license_file,
						license_text,
						description: entry.description.clone(),
						from: String::new(),
					});
				}
			}
		}
	}
	Ok(out)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RepoField {
	Str(String),
	Obj {
		#[serde(default, deserialize_with = "deserialize_nullable_string")]
		url: String,
	},
}

fn deserialize_repo_url<'de, D>(deserializer: D) -> Result<String, D::Error>
where
	D: Deserializer<'de>,
{
	let opt = Option::<RepoField>::deserialize(deserializer)?;
	let raw = match opt {
		Some(RepoField::Str(s)) => s,
		Some(RepoField::Obj { url }) => url,
		None => String::new(),
	};
	Ok(clean_git_url(&raw))
}

fn clean_git_url(url: &str) -> String {
	let trimmed = url.trim();
	if let Some(rest) = trimmed.strip_prefix("git+https://") {
		format!("https://{}", rest.trim_end_matches(".git"))
	} else if let Some(rest) = trimmed.strip_prefix("git://github.com/") {
		format!("https://github.com/{}", rest.trim_end_matches(".git"))
	} else {
		trimmed.to_owned()
	}
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AuthorField {
	Str(String),
	Obj {
		#[serde(default, deserialize_with = "deserialize_nullable_string")]
		name: String,
		#[serde(default, deserialize_with = "deserialize_nullable_string")]
		email: String,
	},
}

impl AuthorField {
	fn into_string(self) -> String {
		match self {
			Self::Str(s) => normalize_authors_str(&s),
			Self::Obj { name, email } => match (name.is_empty(), email.is_empty()) {
				(false, false) => format!("{name} <{email}>"),
				(false, true) => name,
				(true, false) => format!("<{email}>"),
				(true, true) => String::new(),
			},
		}
	}
}

fn deserialize_author_field<'de, D>(deserializer: D) -> Result<String, D::Error>
where
	D: Deserializer<'de>,
{
	let opt = Option::<AuthorField>::deserialize(deserializer)?;
	Ok(opt.map_or_else(String::new, AuthorField::into_string))
}

fn deserialize_contributors<'de, D>(deserializer: D) -> Result<String, D::Error>
where
	D: Deserializer<'de>,
{
	let opt = Option::<Vec<AuthorField>>::deserialize(deserializer)?;
	Ok(opt.map_or_else(String::new, |list| {
		list.into_iter()
			.map(AuthorField::into_string)
			.filter(|s| !s.is_empty())
			.collect::<Vec<_>>()
			.join(", ")
	}))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NpmLicenseItem {
	Str(String),
	Obj {
		#[serde(default, rename = "type", deserialize_with = "deserialize_nullable_string")]
		kind: String,
	},
}

#[derive(Deserialize)]
#[serde(untagged)]
enum NpmLicenseField {
	Single(NpmLicenseItem),
	Many(Vec<NpmLicenseItem>),
}

fn deserialize_npm_license<'de, D>(deserializer: D) -> Result<String, D::Error>
where
	D: Deserializer<'de>,
{
	let opt = Option::<NpmLicenseField>::deserialize(deserializer)?;
	Ok(match opt {
		Some(NpmLicenseField::Single(NpmLicenseItem::Str(s))) => s,
		Some(NpmLicenseField::Single(NpmLicenseItem::Obj { kind })) => kind,
		Some(NpmLicenseField::Many(items)) => items
			.into_iter()
			.map(|i| match i {
				NpmLicenseItem::Str(s) => s,
				NpmLicenseItem::Obj { kind } => kind,
			})
			.filter(|s| !s.is_empty())
			.collect::<Vec<_>>()
			.join(", "),
		None => String::new(),
	})
}
