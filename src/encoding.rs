//! UTF-8 / UTF-16 BOM text decoding and on-disk `LICENSE*` / `COPYING*` / `NOTICE*` text discovery.

use std::{
	fs,
	path::{Path, PathBuf},
};

use strip_bom::StripBom;

use crate::model::ExtrudeError;

/// Decodes raw bytes from UTF-8 (with or without BOM), UTF-16LE with BOM, or UTF-16BE with BOM.
///
/// Windows PowerShell 5.1 writes UTF-16LE with BOM (`FF FE`) by default when redirecting `> licenses.json`,
/// so supporting UTF-16 BOM alongside UTF-8 BOM makes CLI pipelines work seamlessly across shells.
///
/// # Errors
///
/// Returns [`ExtrudeError::Encoding`] if the bytes are neither valid UTF-8 nor valid UTF-16 with BOM.
pub fn decode_text_bytes(bytes: &[u8]) -> Result<String, ExtrudeError> {
	if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
		let (pairs, rem) = rest.as_chunks::<2>();
		if !rem.is_empty() {
			return Err(ExtrudeError::Encoding(String::from("UTF-16LE stream has odd byte length")));
		}
		let units = pairs.iter().copied().map(u16::from_le_bytes);
		return char::decode_utf16(units)
			.collect::<Result<String, _>>()
			.map_err(|e| ExtrudeError::Encoding(format!("invalid UTF-16LE sequence: {e}")));
	}
	if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
		let (pairs, rem) = rest.as_chunks::<2>();
		if !rem.is_empty() {
			return Err(ExtrudeError::Encoding(String::from("UTF-16BE stream has odd byte length")));
		}
		let units = pairs.iter().copied().map(u16::from_be_bytes);
		return char::decode_utf16(units)
			.collect::<Result<String, _>>()
			.map_err(|e| ExtrudeError::Encoding(format!("invalid UTF-16BE sequence: {e}")));
	}
	let utf8 = std::str::from_utf8(bytes).map_err(|e| ExtrudeError::Encoding(format!("invalid UTF-8 sequence: {e}")))?;
	Ok(utf8.strip_bom().to_owned())
}

/// Reads and decodes a text file loosely (falling back to lossy UTF-8 if a rare legacy Latin-1 copyright sign appears).
pub(crate) fn read_text_file_lossy(path: &Path) -> Option<String> {
	let bytes = fs::read(path).ok()?;
	let raw = decode_text_bytes(&bytes).unwrap_or_else(|_| String::from_utf8_lossy(&bytes).into_owned());
	let normalized = raw.replace("\r\n", "\n");
	let trimmed = normalized.trim();
	if trimmed.is_empty() { None } else { Some(trimmed.to_owned()) }
}

/// Discovers and reads license and notice files inside `package_dir` (and/or an explicit `license_file` path).
///
/// Returns `(resolved_license_file_display, combined_license_text)`.
pub(crate) fn collect_license_texts_in_dir(package_dir: &Path, explicit_license_file: Option<&str>) -> (String, String) {
	let mut candidate_paths: Vec<PathBuf> = Vec::new();

	if let Some(explicit) = explicit_license_file.map(str::trim).filter(|s| !s.is_empty()) {
		let p = Path::new(explicit);
		let resolved = if p.is_absolute() { p.to_path_buf() } else { package_dir.join(p) };
		if resolved.is_file() {
			candidate_paths.push(resolved);
		}
	}

	if let Ok(entries) = fs::read_dir(package_dir) {
		let mut discovered: Vec<PathBuf> = entries
			.filter_map(Result::ok)
			.map(|e| e.path())
			.filter(|p| p.is_file() && is_license_or_notice_filename(p))
			.collect();
		discovered.sort();
		for path in discovered {
			if !candidate_paths.iter().any(|existing| same_file_path(existing, &path)) {
				candidate_paths.push(path);
			}
		}
	}

	if candidate_paths.is_empty() {
		return (explicit_license_file.unwrap_or_default().to_owned(), String::new());
	}

	let first_display = explicit_license_file
		.filter(|s| !s.trim().is_empty())
		.map_or_else(|| candidate_paths[0].display().to_string(), ToOwned::to_owned);

	let mut sections: Vec<String> = Vec::new();
	let multi = candidate_paths.len() > 1;
	for path in &candidate_paths {
		if let Some(text) = read_text_file_lossy(path) {
			if multi {
				let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("LICENSE");
				sections.push(format!("--- {fname} ---\n{text}"));
			} else {
				sections.push(text);
			}
		}
	}

	(first_display, sections.join("\n\n"))
}

fn is_license_or_notice_filename(path: &Path) -> bool {
	let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
		return false;
	};
	// Skip source code or metadata files like `license.rs`, `license.js`, `license.json`.
	if let Some(ext) = Path::new(name).extension().and_then(|s| s.to_str()) {
		let ext_lower = ext.to_ascii_lowercase();
		if matches!(
			ext_lower.as_str(),
			"rs" | "js" | "ts" | "tsx" | "jsx" | "mjs" | "cjs" | "json" | "toml" | "yaml" | "yml" | "lock" | "c" | "h" | "cpp"
		) {
			return false;
		}
	}
	let upper = name.to_ascii_uppercase();
	upper.starts_with("LICENSE")
		|| upper.starts_with("LICENCE")
		|| upper.starts_with("COPYING")
		|| upper.starts_with("UNLICENSE")
		|| upper.starts_with("NOTICE")
}

fn same_file_path(a: &Path, b: &Path) -> bool {
	if a == b {
		return true;
	}
	match (fs::canonicalize(a), fs::canonicalize(b)) {
		(Ok(ca), Ok(cb)) => ca == cb,
		_ => false,
	}
}
