use std::{
	fs,
	io::{self, Read},
	path::{Path, PathBuf},
	process::ExitCode,
};

use clap::Parser;
use extrude_licenses::{
	CargoScan, ExtrudeError, ExtrudeOptions, FilterOptions, LicenseRecord, PolicyOptions, Preset, ScanOptions, Template, audit_licenses,
	collect_project_scoped, decode_text_bytes, filter_and_sort_records, parse_licenses_bytes_with_base_dir,
};
use extrude_licenses::{review, supplements};
use std::io::Write;
use write_to_file::WriteToFile;

/// Direct scanner, policy auditor, and template-driven license extruder for Rust and Node.js projects.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Parser)]
#[command(name = "extrude-licenses", version, about)]
struct CliArgs {
	/// Offline policy JSON with pinned human decisions. Requires --audit-json.
	#[arg(long, requires_all=["audit_json","review_scope"])]
	review: Option<PathBuf>,
	/// Expected product and distribution scope from the release task.
	#[arg(long, requires = "review")]
	review_scope: Option<String>,
	/// Exact distribution file for a scoped review (repeat for every pinned file).
	#[arg(long, requires = "review")]
	review_artifact: Vec<PathBuf>,
	/// Create a Markdown appendix for approved selections and notices.
	#[arg(long, requires = "review", conflicts_with = "check_only")]
	review_notices: Option<PathBuf>,
	/// Also reject remaining gaps without a reviewed decision.
	#[arg(long, requires = "review")]
	fail_on_unreviewed: bool,
	/// Local JSON index of pinned license texts. Requires at least one lockfile.
	#[arg(long)]
	supplements: Option<PathBuf>,
	/// Cargo.lock belonging to the input records.
	#[arg(long)]
	cargo_lock: Option<PathBuf>,
	/// npm package-lock.json (v2/v3) belonging to the input records.
	#[arg(long)]
	npm_lock: Option<PathBuf>,
	/// Create a new JSON audit file before policy checks.
	#[arg(long)]
	audit_json: Option<PathBuf>,
	/// Omit dependency paths through procedural macros in direct Cargo scans.
	#[arg(long)]
	exclude_proc_macros: bool,
	/// Scan one or more project directories or manifests (`Cargo.toml` / `package.json`) directly.
	/// Defaults to the current directory (`.`) when neither `--project` nor `--input-file` is specified.
	#[arg(short = 'p', long = "project")]
	projects: Vec<PathBuf>,

	/// Limit Cargo resolution to a target triple.
	#[arg(long)]
	target: Option<String>,

	/// Require a current Cargo.lock and offline Cargo metadata.
	#[arg(long)]
	frozen: bool,

	/// Load one or more JSON license reports (`cargo-license -j`, `fold-license`, `license-checker --json`,
	/// `pnpm licenses list --json`), or `-` for STDIN.
	#[arg(short = 'i', long = "input-file")]
	input_files: Vec<String>,

	/// Built-in output preset (`md-table`, `notices-md`, `notices-txt`, `html`, `json`, `csv`, `rust`).
	/// Defaults to `md-table` when `--template-file` is not specified.
	#[arg(short = 'P', long = "preset", conflicts_with = "template_file")]
	preset: Option<Preset>,

	/// Custom template file supporting `{{#each}}...{{/each}}`, `{{#if field}}...{{/if}}`, and `{field|html|md|json|csv}` filters.
	#[arg(short = 't', long = "template-file")]
	template_file: Option<PathBuf>,

	/// Output file path (creates parent directories automatically; writes to STDOUT if omitted).
	#[arg(short = 'o', long = "output-file")]
	output_file: Option<PathBuf>,

	/// Leading header line count for legacy line-sliced templates that do not use `{{#each}}`.
	#[arg(short = 'H', long = "header-lines", default_value_t = 0)]
	header_lines: usize,

	/// Trailing footer line count for legacy line-sliced templates that do not use `{{#each}}`.
	#[arg(short = 'f', long = "footer-lines", default_value_t = 0)]
	footer_lines: usize,

	/// Include Cargo `[dev-dependencies]` when scanning with `--project`.
	#[arg(long = "include-dev")]
	include_dev: bool,

	/// Include Cargo `[build-dependencies]` when scanning with `--project`.
	#[arg(long = "include-build")]
	include_build: bool,

	/// Include workspace root package(s) themselves when scanning with `--project`.
	#[arg(long = "include-root")]
	include_root: bool,

	/// Regex pattern for filtering package names.
	#[arg(long = "match-name")]
	match_name: Option<String>,

	/// Invert `--match-name` matching result.
	#[arg(long = "match-name-invert")]
	match_name_invert: bool,

	/// Regex pattern for filtering license expressions.
	#[arg(long = "match-license")]
	match_license: Option<String>,

	/// Invert `--match-license` matching result.
	#[arg(long = "match-license-invert")]
	match_license_invert: bool,

	/// Deduplicate packages sharing the same `(name, version)` pair.
	#[arg(long = "dedup")]
	dedup: bool,

	/// Escape `<` and `>` in un-filtered `{authors}` into `&lt;` and `&gt;` (prefer `{authors|html}` in v2 templates).
	#[arg(long = "escape-authors")]
	escape_authors: bool,

	/// Policy gate: fail if any non-empty package license does not match `<REGEX>`.
	#[arg(long = "allow-license")]
	allow_license: Option<String>,

	/// Policy gate: fail if any package license matches `<REGEX>` (for example `"(?i)\\bA?GPL\\b"`).
	#[arg(long = "deny-license")]
	deny_license: Option<String>,

	/// Policy gate: fail if any matched package has an empty license expression.
	#[arg(long = "fail-on-missing-license")]
	fail_on_missing_license: bool,

	/// Policy gate: fail if any matched package has no resolved full `LICENSE*` text.
	#[arg(long = "fail-on-missing-text")]
	fail_on_missing_text: bool,

	/// Run collection, filtering, and license policy checks without rendering output.
	#[arg(long = "check-only")]
	check_only: bool,
}

fn collect_all_inputs(args: &CliArgs) -> Result<Vec<LicenseRecord>, ExtrudeError> {
	let cargo = CargoScan {
		target: args.target.as_deref(),
		frozen: args.frozen,
	};
	let scan_opts = ScanOptions {
		include_dev: args.include_dev,
		include_build: args.include_build,
		include_root: args.include_root,
	};

	let mut records = Vec::new();

	if args.projects.is_empty() && args.input_files.is_empty() {
		records.extend(collect_project_scoped(Path::new("."), scan_opts, cargo, args.exclude_proc_macros)?);
		return Ok(records);
	}

	for project_path in &args.projects {
		records.extend(collect_project_scoped(project_path, scan_opts, cargo, args.exclude_proc_macros)?);
	}

	for input in &args.input_files {
		if input == "-" {
			let mut buf = Vec::new();
			io::stdin().read_to_end(&mut buf)?;
			records.extend(parse_licenses_bytes_with_base_dir(&buf, env::current_dir().ok().as_deref())?);
		} else {
			let p = Path::new(input);
			let bytes = fs::read(p)?;
			records.extend(parse_licenses_bytes_with_base_dir(&bytes, p.parent())?);
		}
	}

	Ok(records)
}

use std::env;

fn reviewed(args: &CliArgs, records: &mut [LicenseRecord]) -> Result<Option<review::Outcome>, ExtrudeError> {
	if args.supplements.is_none() && args.review.is_none() && (args.cargo_lock.is_some() || args.npm_lock.is_some()) {
		return Err(ExtrudeError::ProjectScan("lockfiles require --review or --supplements".into()));
	}
	let origins = if let Some(index) = &args.supplements {
		if args.cargo_lock.is_none() && args.npm_lock.is_none() {
			return Err(ExtrudeError::ProjectScan(
				"--supplements requires --cargo-lock or --npm-lock".into(),
			));
		}
		supplements::supplement(records, index, args.cargo_lock.as_deref(), args.npm_lock.as_deref())?
	} else {
		supplements::Origins::new()
	};

	let result = if let Some(file) = &args.review {
		if !args.check_only && args.review_notices.is_none() {
			return Err(ExtrudeError::ProjectScan("provide --review-notices or use --check-only".into()));
		}
		Some(review::evaluate(
			records,
			file,
			args.review_scope.as_deref().unwrap_or_default(),
			args.cargo_lock.as_deref(),
			args.npm_lock.as_deref(),
			&args.review_artifact,
		)?)
	} else {
		None
	};
	if let Some(path) = &args.audit_json {
		if args.output_file.as_ref() == Some(path)
			|| args
				.review_notices
				.as_ref()
				.is_some_and(|p| p == path || Some(p) == args.output_file.as_ref())
		{
			return Err(ExtrudeError::ProjectScan("audit, notices and output must be separate files".into()));
		}
		let mut audit = serde_json::to_value(supplements::report(records, &origins)).map_err(io::Error::other)?;
		if let Some(outcome) = &result {
			audit["review"] = serde_json::to_value(outcome).map_err(io::Error::other)?;
		}
		serde_json::to_writer_pretty(fs::File::create_new(path)?, &audit).map_err(io::Error::other)?;
	}
	if let Some(r) = &result
		&& (!r.blocked.is_empty() || (args.fail_on_unreviewed && !r.unresolved.is_empty()))
	{
		return Err(ExtrudeError::ProjectScan(format!(
			"review blocked: {:?}, unresolved: {:?}",
			r.blocked, r.unresolved
		)));
	}
	Ok(result)
}

fn run(args: CliArgs) -> Result<(), ExtrudeError> {
	let multi_source = args.projects.len() + args.input_files.len() > 1;
	let raw_records = collect_all_inputs(&args)?;

	let filter = FilterOptions {
		match_name: args.match_name.clone(),
		match_name_invert: args.match_name_invert,
		match_license: args.match_license.clone(),
		match_license_invert: args.match_license_invert,
		dedup: args.dedup || multi_source,
	};
	let mut records = filter_and_sort_records(&raw_records, &filter)?;
	let result = reviewed(&args, &mut records)?;
	let policy = PolicyOptions {
		allow_license: args.allow_license,
		deny_license: args.deny_license,
		fail_on_missing_license: args.fail_on_missing_license,
		fail_on_missing_text: args.fail_on_missing_text,
	};
	audit_licenses(&records, &policy)?;

	if args.check_only {
		return Ok(());
	}

	let extrude_opts = ExtrudeOptions {
		escape_authors: args.escape_authors,
	};

	let rendered = if let Some(template_path) = &args.template_file {
		let tpl_bytes = fs::read(template_path)?;
		let tpl_text = decode_text_bytes(&tpl_bytes)?;
		let tpl = Template::parse(&tpl_text, args.header_lines, args.footer_lines)?;
		tpl.render(&records, extrude_opts)?
	} else {
		let preset = args.preset.unwrap_or_default();
		preset.render(&records, extrude_opts)?
	};

	if let (Some(path), Some(outcome)) = (args.review_notices, result) {
		fs::File::create_new(path)?.write_all(outcome.markdown.as_bytes())?;
	}
	if let Some(out_path) = args.output_file {
		let mut content = rendered;
		if !content.is_empty() && !content.ends_with('\n') {
			content.push('\n');
		}
		content.as_bytes().write_to_file(out_path)?;
	} else {
		println!("{rendered}");
	}

	Ok(())
}

fn main() -> ExitCode {
	let args = CliArgs::parse();
	if let Err(err) = run(args) {
		eprintln!("error: {err}");
		return ExitCode::FAILURE;
	}
	ExitCode::SUCCESS
}
