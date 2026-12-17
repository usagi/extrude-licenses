//! Built-in zero-configuration presets (`--preset` / `-P`) for common attribution and app-bundling formats.

use std::{fmt, str::FromStr};

use crate::{
	model::{ExtrudeError, LicenseRecord},
	template::{ExtrudeOptions, Template},
};

/// Built-in output presets covering documentation tables, legal binary distribution notices,
/// standalone HTML credits pages, and structured app data (`JSON`, `CSV`, `Rust`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Preset {
	/// Linked Markdown summary table (`| Package | Version | License | Authors |`).
	#[default]
	MdTable,
	/// Complete `THIRD_PARTY_LICENSES.md`: summary table + collapsible `<details>` full license notices.
	NoticesMd,
	/// Plain-text `THIRD_PARTY_NOTICES.txt` with summary index and full license texts for binary distributions.
	NoticesTxt,
	/// Responsive dark/light single-file HTML credits page with live client-side search and collapsible license texts.
	Html,
	/// Pretty-printed JSON array of [`LicenseRecord`] items (including `license_text`).
	Json,
	/// RFC 4180 CSV with header row (`name,version,license,authors,repository`).
	Csv,
	/// Embeddable Rust source module defining `BundledLicense` and `pub const THIRD_PARTY_LICENSES: &[BundledLicense]`.
	Rust,
}

impl Preset {
	/// Canonical CLI name of this preset.
	#[must_use]
	pub const fn as_str(self) -> &'static str {
		match self {
			Self::MdTable => "md-table",
			Self::NoticesMd => "notices-md",
			Self::NoticesTxt => "notices-txt",
			Self::Html => "html",
			Self::Json => "json",
			Self::Csv => "csv",
			Self::Rust => "rust",
		}
	}

	/// Renders `records` using this preset.
	///
	/// # Errors
	///
	/// Returns [`ExtrudeError`] if JSON serialization or template rendering fails.
	pub fn render(self, records: &[LicenseRecord], options: ExtrudeOptions) -> Result<String, ExtrudeError> {
		if self == Self::Json {
			return serde_json::to_string_pretty(records).map_err(|e| ExtrudeError::JsonParse(e.to_string()));
		}
		let tpl = Template::parse(self.template_source(), 0, 0)?;
		tpl.render(records, options)
	}

	/// Built-in block template source for non-JSON presets.
	#[must_use]
	pub const fn template_source(self) -> &'static str {
		match self {
			Self::MdTable => PRESET_MD_TABLE,
			Self::NoticesMd => PRESET_NOTICES_MD,
			Self::NoticesTxt => PRESET_NOTICES_TXT,
			Self::Html => PRESET_HTML,
			Self::Csv => PRESET_CSV,
			Self::Rust => PRESET_RUST,
			Self::Json => "",
		}
	}
}

impl fmt::Display for Preset {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(self.as_str())
	}
}

impl FromStr for Preset {
	type Err = String;

	fn from_str(s: &str) -> Result<Self, Self::Err> {
		match s.trim().to_ascii_lowercase().as_str() {
			"md-table" | "markdown-table" | "md" => Ok(Self::MdTable),
			"notices-md" | "third-party-md" | "attribution-md" => Ok(Self::NoticesMd),
			"notices-txt" | "third-party-txt" | "txt" => Ok(Self::NoticesTxt),
			"html" => Ok(Self::Html),
			"json" => Ok(Self::Json),
			"csv" => Ok(Self::Csv),
			"rust" | "rs" => Ok(Self::Rust),
			other => Err(format!(
				"unknown preset `{other}` (expected one of: md-table, notices-md, notices-txt, html, json, csv, rust)"
			)),
		}
	}
}

const PRESET_MD_TABLE: &str = "\
| Package | Version | License | Authors |
| --- | --- | --- | --- |
{{#each}}
| {{#if repository}}[{name|md}]({repository}){{/if}}{{#unless repository}}{name|md}{{/unless}} | {version|md} | {license|md} | {authors|md} |
{{/each}}
";

const PRESET_NOTICES_MD: &str = "\
# Third-Party Open Source Licenses

This distribution incorporates **{count}** open-source software packages listed below.

## Summary

| Package | Version | License | Authors |
| --- | --- | --- | --- |
{{#each}}
| {{#if repository}}[{name|md}]({repository}){{/if}}{{#unless repository}}{name|md}{{/unless}} | {version|md} | {license|md} | {authors|md} |
{{/each}}

## Full License Texts

{{#each}}
### {name} {version}{{#if license}} — `{license}`{{/if}}

{{#if authors}}- **Authors**: {authors|html}
{{/if}}{{#if repository}}- **Repository**: <{repository}>
{{/if}}
{{#if license_text}}
<details>
<summary>View full license text</summary>

````text
{license_text}
````

</details>
{{/if}}{{#unless license_text}}
*(Full license text not bundled in package metadata; licensed under `{license}`.)*
{{/unless}}

{{/each}}
";

const PRESET_NOTICES_TXT: &str = "\
THIRD-PARTY SOFTWARE NOTICES AND INFORMATION
================================================================================
Total packages: {count}

{{#each}}
  - {name} {version} ({license}){{#if repository}} <{repository}>{{/if}}
{{/each}}

{{#each}}
================================================================================
{name} {version}
License: {license}
{{#if authors}}Authors: {authors}
{{/if}}{{#if repository}}Repository: {repository}
{{/if}}--------------------------------------------------------------------------------
{{#if license_text}}{license_text}{{/if}}{{#unless license_text}}Licensed under {license}.{{/unless}}

{{/each}}
";

const PRESET_HTML: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Third-Party Open Source Licenses ({count})</title>
<style>
:root { color-scheme: light dark; --bg: #f8fafc; --card: #ffffff; --fg: #0f172a; --muted: #475569; --border: #e2e8f0; --accent: #2563eb; --code-bg: #f1f5f9; }
@media (prefers-color-scheme: dark) { :root { --bg: #0b1120; --card: #111827; --fg: #f1f5f9; --muted: #94a3b8; --border: #1e293b; --accent: #60a5fa; --code-bg: #0f172a; } }
* { box-sizing: border-box; }
body { margin: 0; font-family: system-ui, -apple-system, Segoe UI, Roboto, sans-serif; background: var(--bg); color: var(--fg); line-height: 1.5; }
main { max-width: 960px; margin: 0 auto; padding: 2rem 1.25rem 4rem; }
header { display: flex; flex-wrap: wrap; align-items: baseline; justify-content: space-between; gap: 1rem; margin-bottom: 1.5rem; }
h1 { font-size: 1.5rem; margin: 0; }
.meta { color: var(--muted); font-size: 0.9rem; }
#filter { width: 100%; padding: 0.65rem 0.9rem; border-radius: 0.5rem; border: 1px solid var(--border); background: var(--card); color: var(--fg); font-size: 0.95rem; margin-bottom: 1.25rem; }
.pkg { background: var(--card); border: 1px solid var(--border); border-radius: 0.6rem; padding: 0.9rem 1.1rem; margin-bottom: 0.75rem; }
.pkg-head { display: flex; flex-wrap: wrap; align-items: baseline; justify-content: space-between; gap: 0.5rem; }
.pkg-title { font-weight: 600; font-size: 1.02rem; }
.pkg-title a { color: var(--accent); text-decoration: none; }
.pkg-title a:hover { text-decoration: underline; }
.badge { font-family: ui-monospace, SFMono-Regular, Consolas, monospace; font-size: 0.8rem; padding: 0.15rem 0.5rem; border-radius: 999px; border: 1px solid var(--border); background: var(--code-bg); }
.sub { color: var(--muted); font-size: 0.87rem; margin-top: 0.25rem; }
details { margin-top: 0.6rem; }
summary { cursor: pointer; color: var(--accent); font-size: 0.87rem; user-select: none; }
pre { margin: 0.6rem 0 0; padding: 0.85rem; border-radius: 0.45rem; background: var(--code-bg); border: 1px solid var(--border); overflow-x: auto; white-space: pre-wrap; font-size: 0.8rem; }
</style>
</head>
<body>
<main>
<header>
<h1>Third-Party Open Source Licenses</h1>
<span class="meta"><span id="shown">{count}</span> / {count} packages</span>
</header>
<input id="filter" type="search" placeholder="Filter by package name, license, or author..." autocomplete="off">
<section id="list">
{{#each}}
<article class="pkg" data-q="{name|html} {version|html} {license|html} {authors|html}">
<div class="pkg-head">
<span class="pkg-title">{{#if repository}}<a href="{repository|html}" target="_blank" rel="noopener noreferrer">{name|html}</a>{{/if}}{{#unless repository}}{name|html}{{/unless}} <span class="meta">{version|html}</span></span>
{{#if license}}<span class="badge">{license|html}</span>{{/if}}
</div>
{{#if description}}<div class="sub">{description|html}</div>{{/if}}
{{#if authors}}<div class="sub">By {authors|html}</div>{{/if}}
{{#if license_text}}<details><summary>License text</summary><pre>{license_text|html}</pre></details>{{/if}}
</article>
{{/each}}
</section>
</main>
<script>
const input = document.getElementById("filter");
const items = Array.from(document.querySelectorAll(".pkg"));
const shown = document.getElementById("shown");
input.addEventListener("input", () => {
	const q = input.value.trim().toLowerCase();
	let n = 0;
	for (const el of items) {
		const hit = !q || el.dataset.q.toLowerCase().includes(q);
		el.hidden = !hit;
		if (hit) n++;
	}
	shown.textContent = String(n);
});
</script>
</body>
</html>
"#;

const PRESET_CSV: &str = "\
name,version,license,authors,repository
{{#each}}
{name|csv},{version|csv},{license|csv},{authors|csv},{repository|csv}
{{/each}}
";

const PRESET_RUST: &str = "\
// @generated by `extrude-licenses --preset rust`

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BundledLicense {
\tpub name: &'static str,
\tpub version: &'static str,
\tpub license: &'static str,
\tpub authors: &'static str,
\tpub repository: &'static str,
\tpub license_text: &'static str,
}

pub const THIRD_PARTY_LICENSES: &[BundledLicense] = &[
{{#each}}
\tBundledLicense {
\t\tname: \"{name|json}\",
\t\tversion: \"{version|json}\",
\t\tlicense: \"{license|json}\",
\t\tauthors: \"{authors|json}\",
\t\trepository: \"{repository|json}\",
\t\tlicense_text: \"{license_text|json}\",
\t},
{{/each}}
];
";
