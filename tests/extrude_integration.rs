use std::{
	fs,
	io::Write,
	path::PathBuf,
	process::{Command, Stdio},
};

use extrude_licenses::{
	ExtrudeError, ExtrudeOptions, FilterOptions, LicenseRecord, PolicyOptions, Preset, ScanOptions, Template, TemplateParts,
	audit_licenses, collect_cargo_project, collect_node_project, collect_project, extrude_licenses, extrude_template,
	filter_and_sort_records, parse_licenses_bytes, parse_licenses_json, split_npm_package_key,
};

fn manifest_dir() -> PathBuf {
	PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn examples_dir() -> PathBuf {
	manifest_dir().join("examples")
}

#[test]
fn issue_1_null_authors_and_utf16le_bom_from_windows_powershell() {
	let json = r#"[
		{
			"name": "adler",
			"version": "1.0.2",
			"authors": "Jonas Schievink <jonasschievink@gmail.com>|Second Author <second@example.com>",
			"repository": "https://github.com/jonas-schievink/adler.git",
			"license": "0BSD OR Apache-2.0 OR MIT",
			"license_file": null,
			"description": "A simple clean-room implementation of the Adler-32 checksum"
		},
		{
			"name": "anstyle",
			"version": "1.0.4",
			"authors": null,
			"repository": "https://github.com/rust-cli/anstyle.git",
			"license": "Apache-2.0 OR MIT",
			"license_file": null,
			"description": "ANSI text styling"
		}
	]"#;

	let mut utf16le = vec![0xFF_u8, 0xFE_u8];
	for unit in json.encode_utf16() {
		utf16le.extend_from_slice(&unit.to_le_bytes());
	}

	let records = parse_licenses_bytes(&utf16le).expect("parse UTF-16LE BOM + null authors");
	assert_eq!(records.len(), 2);
	// Pipe-separated authors are normalized to `, ` so Markdown tables never break!
	assert_eq!(
		records[0].authors,
		"Jonas Schievink <jonasschievink@gmail.com>, Second Author <second@example.com>"
	);
	assert_eq!(records[1].name, "anstyle");
	assert_eq!(records[1].authors, "");
}

#[test]
fn direct_cargo_project_self_dogfooding_loads_full_license_texts() {
	let records = collect_cargo_project(&manifest_dir(), ScanOptions::default()).expect("scan own Cargo workspace");
	assert!(!records.is_empty(), "extrude-licenses has runtime dependencies");

	// Root crate is excluded by default:
	assert!(!records.iter().any(|r| r.name == "extrude-licenses"));

	// Direct dependencies like `strip_bom`, `clap`, `serde` must be discovered WITH full license_text!
	let strip_bom = records.iter().find(|r| r.name == "strip_bom").expect("found strip_bom");
	assert_eq!(strip_bom.license, "MIT");
	assert!(
		strip_bom.license_text.contains("Permission is hereby granted"),
		"expected full MIT text for strip_bom, got: {:?}",
		strip_bom.license_text
	);

	// `--include-root` includes `extrude-licenses` itself and reads our root `LICENSE`:
	let with_root = collect_cargo_project(
		&manifest_dir(),
		ScanOptions {
			include_root: true,
			..ScanOptions::default()
		},
	)
	.expect("scan with include_root");
	let self_rec = with_root.iter().find(|r| r.name == "extrude-licenses").expect("found root crate");
	assert!(self_rec.license_text.contains("MIT License"));
}

#[test]
fn direct_node_modules_and_pnpm_project_scanner_loads_license_and_notice_texts() {
	let temp_root = std::env::temp_dir().join(format!("extrude_licenses_node_test_{}", std::process::id()));
	let _ = fs::remove_dir_all(&temp_root);

	let scoped_dir = temp_root.join("node_modules").join("@scope").join("widget");
	let pnpm_pkg_dir = temp_root
		.join("node_modules")
		.join(".pnpm")
		.join("fast-util@3.2.1")
		.join("node_modules")
		.join("fast-util");
	fs::create_dir_all(&scoped_dir).unwrap();
	fs::create_dir_all(&pnpm_pkg_dir).unwrap();

	fs::write(
		temp_root.join("package.json"),
		r#"{"name":"demo-app","version":"0.1.0","private":true}"#,
	)
	.unwrap();
	fs::write(
		scoped_dir.join("package.json"),
		r#"{
			"name": "@scope/widget",
			"version": "1.4.0",
			"license": "Apache-2.0",
			"author": {"name": "Alice", "email": "alice@example.com"},
			"repository": {"type": "git", "url": "git+https://github.com/example/widget.git"},
			"description": "UI widget | with pipe & \"quotes\""
		}"#,
	)
	.unwrap();
	fs::write(scoped_dir.join("LICENSE"), "Apache License Version 2.0").unwrap();
	fs::write(scoped_dir.join("NOTICE"), "Copyright 2026 Example Corp.").unwrap();

	fs::write(
		pnpm_pkg_dir.join("package.json"),
		r#"{"name":"fast-util","version":"3.2.1","licenses":[{"type":"MIT"}],"homepage":"https://example.com/fast"}"#,
	)
	.unwrap();
	fs::write(pnpm_pkg_dir.join("LICENSE-MIT"), "MIT Permission granted.").unwrap();

	let records = collect_node_project(&temp_root, ScanOptions::default()).expect("scan node project");
	assert_eq!(records.len(), 2);

	let widget = records.iter().find(|r| r.name == "@scope/widget").unwrap();
	assert_eq!(widget.version, "1.4.0");
	assert_eq!(widget.license, "Apache-2.0");
	assert_eq!(widget.authors, "Alice <alice@example.com>");
	assert_eq!(widget.repository, "https://github.com/example/widget");
	assert!(widget.license_text.contains("Apache License Version 2.0"));
	assert!(widget.license_text.contains("Copyright 2026 Example Corp."));

	let fast = records.iter().find(|r| r.name == "fast-util").unwrap();
	assert_eq!(fast.license, "MIT");
	assert_eq!(fast.license_text, "MIT Permission granted.");

	// Verify `collect_project` auto-detects Node directory:
	let auto_records = collect_project(&temp_root, ScanOptions::default()).unwrap();
	assert_eq!(auto_records.len(), 2);

	let _ = fs::remove_dir_all(&temp_root);
}

#[test]
fn block_templates_multi_each_conditionals_filters_and_all_seven_presets() {
	let records = vec![
		LicenseRecord {
			name: String::from("alpha"),
			version: String::from("1.0.0"),
			authors: String::from("Alice <alice@example.com>"),
			repository: String::from("https://example.com/alpha"),
			license: String::from("MIT"),
			license_file: String::from("LICENSE"),
			license_text: String::from("MIT License\nLine \"2\" & <tags>"),
			description: String::from("Fast | pipe, \"quoted\" crate"),
			from: String::from("core"),
		},
		LicenseRecord {
			name: String::from("beta"),
			version: String::from("2.0.0"),
			authors: String::new(),
			repository: String::new(),
			license: String::from("BSD-3-Clause"),
			license_file: String::new(),
			license_text: String::new(),
			description: String::new(),
			from: String::new(),
		},
	];

	// 1. Custom block template with two `{{#each}}` blocks, conditionals, CSS/JSX braces, and pipe filters:
	let custom_src = "\
Total={count}
<style>.card { color: #111; }</style>
{{#each}}
#{number}/{count}: {{#if repository}}[{name|md}]({repository}){{/if}}{{#unless repository}}{name|md}{{/unless}} — {description|md}
{{/each}}
---
{{#each}}
<div style={{ margin: 0 }} data-json=\"{license_text|json|html}\">{authors|html}</div>
{{/each}}";
	let tpl = Template::parse(custom_src, 0, 0).unwrap();
	let out = extrude_template(&records, &tpl, &FilterOptions::default(), ExtrudeOptions::default()).unwrap();
	assert!(out.contains("Total=2"));
	assert!(out.contains("<style>.card { color: #111; }</style>"));
	assert!(out.contains("#1/2: [alpha](https://example.com/alpha) — Fast \\| pipe, \"quoted\" crate"));
	assert!(out.contains("#2/2: beta — "));
	assert!(out.contains("<div style={{ margin: 0 }}"));
	assert!(out.contains("Alice &lt;alice@example.com&gt;"));

	// 2. Test all 7 built-in presets:
	let md_table = Preset::MdTable.render(&records, ExtrudeOptions::default()).unwrap();
	assert!(md_table.contains("| [alpha](https://example.com/alpha) | 1.0.0 | MIT | Alice &lt;alice@example.com&gt; |"));

	let notices_md = Preset::NoticesMd.render(&records, ExtrudeOptions::default()).unwrap();
	assert!(notices_md.contains("incorporates **2** open-source software packages"));
	assert!(notices_md.contains("MIT License\nLine \"2\" & <tags>"));
	assert!(notices_md.contains("Full license text not bundled"));

	let notices_txt = Preset::NoticesTxt.render(&records, ExtrudeOptions::default()).unwrap();
	assert!(notices_txt.contains("Total packages: 2"));
	assert!(notices_txt.contains("Licensed under BSD-3-Clause."));

	let html = Preset::Html.render(&records, ExtrudeOptions::default()).unwrap();
	assert!(html.contains("<!DOCTYPE html>"));
	assert!(html.contains("Line &quot;2&quot; &amp; &lt;tags&gt;"));

	let csv = Preset::Csv.render(&records, ExtrudeOptions::default()).unwrap();
	assert!(csv.starts_with("name,version,license,authors,repository\n"));
	assert!(csv.contains("alpha,1.0.0,MIT,Alice <alice@example.com>,https://example.com/alpha"));

	let json = Preset::Json.render(&records, ExtrudeOptions::default()).unwrap();
	let roundtrip = parse_licenses_json(&json).unwrap();
	assert_eq!(roundtrip, records);

	let rust_mod = Preset::Rust.render(&records, ExtrudeOptions::default()).unwrap();
	assert!(rust_mod.contains("pub const THIRD_PARTY_LICENSES: &[BundledLicense]"));
	assert!(rust_mod.contains("license_text: \"MIT License\\nLine \\\"2\\\" & <tags>\""));
}

#[test]
fn policy_audit_gate_catches_disallowed_and_missing_licenses() {
	let records = vec![
		LicenseRecord {
			name: String::from("mit-crate"),
			version: String::from("1.0.0"),
			license: String::from("MIT"),
			license_text: String::from("MIT text"),
			..LicenseRecord::default()
		},
		LicenseRecord {
			name: String::from("copyleft-crate"),
			version: String::from("0.5.0"),
			license: String::from("GPL-3.0-only"),
			license_text: String::new(),
			..LicenseRecord::default()
		},
		LicenseRecord {
			name: String::from("mystery-crate"),
			version: String::from("0.1.0"),
			license: String::new(),
			license_text: String::new(),
			..LicenseRecord::default()
		},
	];

	let err = audit_licenses(
		&records,
		&PolicyOptions {
			allow_license: None,
			deny_license: Some(String::from(r"(?i)\bA?GPL")),
			fail_on_missing_license: true,
			fail_on_missing_text: true,
		},
	)
	.unwrap_err();

	match err {
		ExtrudeError::PolicyViolation {
			disallowed,
			missing_license,
			missing_text,
		} => {
			assert_eq!(disallowed, vec!["copyleft-crate@0.5.0 (GPL-3.0-only)"]);
			assert_eq!(missing_license, vec!["mystery-crate@0.1.0"]);
			assert_eq!(missing_text, vec!["copyleft-crate@0.5.0", "mystery-crate@0.1.0"]);
		}
		other => panic!("expected PolicyViolation, got {other:?}"),
	}
}

#[test]
fn bundled_examples_legacy_parts_and_cli_execution() {
	let npm_json = fs::read_to_string(examples_dir().join("result-of-license-checker.json")).unwrap();
	let npm_records = parse_licenses_json(&npm_json).unwrap();
	let sorted = filter_and_sort_records(
		&npm_records,
		&FilterOptions {
			match_name: Some(String::from("diff")),
			..FilterOptions::default()
		},
	)
	.unwrap();
	assert_eq!(sorted.len(), 2);
	assert_eq!(sorted[0].version, "2.0.0");
	assert_eq!(sorted[1].version, "4.0.0");

	// Legacy `TemplateParts` compatibility:
	let csv_parts = TemplateParts::from_str_with_counts("{name},{version},{license},{authors}", 0, 0).unwrap();
	let csv_out = extrude_licenses(&sorted, &csv_parts, &FilterOptions::default(), ExtrudeOptions::default()).unwrap();
	assert_eq!(csv_out, "arr-diff,2.0.0,MIT,Jon Schlinkert\narr-diff,4.0.0,MIT,Jon Schlinkert");

	assert_eq!(
		split_npm_package_key("@scope/pkg@2.1.0"),
		(String::from("@scope/pkg"), String::from("2.1.0"))
	);

	// CLI `-h` prints standard help, and `-P html -i - --deny-license GPL` works end-to-end:
	let bin = env!("CARGO_BIN_EXE_extrude-licenses");
	let help_out = Command::new(bin).arg("-h").output().expect("run -h");
	assert!(help_out.status.success());
	assert!(String::from_utf8_lossy(&help_out.stdout).contains("--preset"));

	let mut child = Command::new(bin)
		.args(["-P", "notices-md", "-i", "-", "--deny-license", "(?i)GPL"])
		.stdin(Stdio::piped())
		.stdout(Stdio::piped())
		.stderr(Stdio::piped())
		.spawn()
		.expect("spawn extrude-licenses");
	child
		.stdin
		.take()
		.unwrap()
		.write_all(br#"[{"name":"usagi","version":"1.0.0","authors":"Usagi <the@usagi.network>","license":"MIT","license_text":"MIT License Text"}]"#)
		.unwrap();
	let res = child.wait_with_output().unwrap();
	assert!(res.status.success(), "stderr: {}", String::from_utf8_lossy(&res.stderr));
	let stdout = String::from_utf8(res.stdout).unwrap();
	assert!(stdout.contains("### usagi 1.0.0 — `MIT`"));
	assert!(stdout.contains("MIT License Text"));
}

#[test]
fn frozen_target_limits_cargo_resolution() {
	let dir = std::env::temp_dir().join(format!("extrude_target_{}", std::process::id()));
	fs::create_dir(&dir).unwrap();
	for pkg in ["app", "unixonly", "winonly"] {
		let root = dir.join(pkg);
		fs::create_dir_all(root.join("src")).unwrap();
		fs::write(root.join("src/lib.rs"), "").unwrap();
		let deps = if pkg == "app" {
			r#"[target.'cfg(windows)'.dependencies]
winonly = { path = "../winonly" }
[target.'cfg(unix)'.dependencies]
unixonly = { path = "../unixonly" }"#
		} else {
			""
		};
		fs::write(
			root.join("Cargo.toml"),
			format!("[package]\nname='{pkg}'\nversion='1.0.0'\nedition='2021'\n[workspace]\n{deps}\n"),
		)
		.unwrap();
	}
	let scan = |target: &str| {
		Command::new(env!("CARGO_BIN_EXE_extrude-licenses"))
			.current_dir(dir.join("app"))
			.args(["--frozen", "--target", target, "-P", "json"])
			.output()
			.unwrap()
	};
	assert!(!scan("x86_64-pc-windows-msvc").status.success());
	assert!(!dir.join("app/Cargo.lock").exists());
	assert!(
		Command::new(env!("CARGO"))
			.current_dir(dir.join("app"))
			.args(["generate-lockfile", "--offline"])
			.status()
			.unwrap()
			.success()
	);
	for (target, expected) in [("x86_64-pc-windows-msvc", "winonly"), ("x86_64-unknown-linux-gnu", "unixonly")] {
		let result = scan(target);
		assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
		let data = parse_licenses_bytes(&result.stdout).unwrap();
		assert_eq!(data.len(), 1);
		assert_eq!(data[0].name, expected);
	}
	fs::remove_dir_all(dir).unwrap();
}
