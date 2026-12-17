//! Template compilation and rendering engine supporting:
//! - Block directives: `{{#each}} ... {{/each}}` (multiple blocks allowed in a single template!),
//!   `{{#if field}} ... {{/if}}`, and `{{#unless field}} ... {{/unless}}`
//! - Context-aware pipe filters: `{field|html}`, `{field|md}`, `{field|json}`, `{field|csv}`, `{field|raw}`
//! - Legacy line-sliced templates (`Template::from_line_counts(source, header_lines, footer_lines)`)
//! - Preservation of unrecognized `{...}` blocks (CSS rules, JSX/TSX expressions, Rust code blocks)

use std::fmt::Write as _;

use strip_bom::StripBom;

use crate::model::{ExtrudeError, LicenseRecord};

/// Formatting options applied while rendering templates.
#[derive(Debug, Clone, Copy, Default)]
pub struct ExtrudeOptions {
	/// Legacy v1.x flag: escape `<` and `>` in un-filtered `{authors}` as `&lt;` and `&gt;`.
	///
	/// For v2.0+ templates, prefer explicit pipe modifiers such as `{authors|html}`, `{authors|md}`, or `{authors|json}`.
	pub escape_authors: bool,
}

/// Compiled license extrusion template (either block-structured via `{{#each}}...{{/each}}` or line-sliced).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
	segments: Vec<TemplateSegment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TemplateSegment {
	Static(String),
	Each { body: String, join_with_newline: bool },
}

/// Legacy v1.x-compatible header/body/footer representation, convertible into [`Template`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateParts {
	/// Joined header lines emitted once before package rows.
	pub header: String,
	/// Per-package body template repeated for each matching [`LicenseRecord`].
	pub body: String,
	/// Joined footer lines emitted once after package rows.
	pub footer: String,
}

impl TemplateParts {
	/// Splits `source` into `header_lines` leading lines, a repeating middle body, and `footer_lines` trailing lines.
	///
	/// # Errors
	///
	/// Returns [`ExtrudeError::TemplateBounds`] if `header_lines + footer_lines > total_lines`.
	pub fn from_str_with_counts(source: &str, header_lines: usize, footer_lines: usize) -> Result<Self, ExtrudeError> {
		let clean = source.strip_bom();
		let lines: Vec<&str> = clean.lines().collect();
		let total_lines = lines.len();
		if header_lines.saturating_add(footer_lines) > total_lines {
			return Err(ExtrudeError::TemplateBounds {
				total_lines,
				header_lines,
				footer_lines,
			});
		}
		let body_end = total_lines - footer_lines;
		Ok(Self {
			header: lines[..header_lines].join("\n"),
			body: lines[header_lines..body_end].join("\n"),
			footer: lines[body_end..].join("\n"),
		})
	}
}

impl From<TemplateParts> for Template {
	fn from(parts: TemplateParts) -> Self {
		let mut segments = Vec::new();
		if !parts.header.is_empty() {
			segments.push(TemplateSegment::Static(format!("{}\n", parts.header)));
		}
		segments.push(TemplateSegment::Each {
			body: parts.body,
			join_with_newline: true,
		});
		if !parts.footer.is_empty() {
			segments.push(TemplateSegment::Static(format!("\n{}", parts.footer)));
		}
		Self { segments }
	}
}

impl Template {
	/// Parses a template string.
	///
	/// - If `source` contains `{{#each}}` (or `{{#each licenses}}`), parses one or more `{{#each}}...{{/each}}`
	///   repetition blocks (rejecting explicit non-zero `header_lines`/`footer_lines` mixing only if blocks are malformed).
	/// - Otherwise, falls back to line-sliced parsing using `header_lines` and `footer_lines` (when both are `0`,
	///   the entire template is repeated once per package, joined by `\n`).
	///
	/// # Errors
	///
	/// Returns [`ExtrudeError::TemplateSyntax`] for unclosed/mismatched `{{#each}}` / `{{#if}}` directives,
	/// or [`ExtrudeError::TemplateBounds`] if line counts exceed template length.
	pub fn parse(source: &str, header_lines: usize, footer_lines: usize) -> Result<Self, ExtrudeError> {
		let clean = source.strip_bom().replace("\r\n", "\n");
		if clean.contains("{{#each") {
			Self::parse_block_template(&clean)
		} else if clean.contains("{{/each}}") {
			Err(ExtrudeError::TemplateSyntax(String::from(
				"unexpected `{{/each}}` without matching `{{#each}}`",
			)))
		} else {
			let parts = TemplateParts::from_str_with_counts(&clean, header_lines, footer_lines)?;
			Ok(Self::from(parts))
		}
	}

	fn parse_block_template(clean: &str) -> Result<Self, ExtrudeError> {
		let mut segments = Vec::new();
		let mut cursor = clean;

		while let Some(open_pos) = cursor.find("{{#each") {
			let before = &cursor[..open_pos];
			if before.contains("{{/each}}") {
				return Err(ExtrudeError::TemplateSyntax(String::from(
					"unexpected `{{/each}}` before `{{#each}}`",
				)));
			}
			if !before.is_empty() {
				segments.push(TemplateSegment::Static(before.to_owned()));
			}

			let after_tag_start = &cursor[open_pos + "{{#each".len()..];
			let Some(tag_close_rel) = after_tag_start.find("}}") else {
				return Err(ExtrudeError::TemplateSyntax(String::from("unclosed `{{#each` tag")));
			};
			let tag_arg = after_tag_start[..tag_close_rel].trim();
			if !tag_arg.is_empty() && tag_arg != "licenses" {
				return Err(ExtrudeError::TemplateSyntax(format!(
					"unsupported `{{{{#each {tag_arg}}}}}` target (expected `{{{{#each}}}}` or `{{{{#each licenses}}}}`)"
				)));
			}

			let mut inner_and_rest = &after_tag_start[tag_close_rel + 2..];
			if let Some(stripped) = inner_and_rest.strip_prefix('\n') {
				inner_and_rest = stripped;
			}

			let Some(end_pos) = inner_and_rest.find("{{/each}}") else {
				return Err(ExtrudeError::TemplateSyntax(String::from(
					"missing closing `{{/each}}` for `{{#each}}` block",
				)));
			};

			let body = &inner_and_rest[..end_pos];
			if body.contains("{{#each") {
				return Err(ExtrudeError::TemplateSyntax(String::from(
					"nested `{{#each}}` blocks are not supported",
				)));
			}
			validate_conditionals(body)?;

			segments.push(TemplateSegment::Each {
				body: body.to_owned(),
				join_with_newline: false,
			});

			let mut rest = &inner_and_rest[end_pos + "{{/each}}".len()..];
			if let Some(stripped) = rest.strip_prefix('\n') {
				rest = stripped;
			}
			cursor = rest;
		}

		if cursor.contains("{{/each}}") {
			return Err(ExtrudeError::TemplateSyntax(String::from(
				"unexpected `{{/each}}` without matching `{{#each}}`",
			)));
		}
		if !cursor.is_empty() {
			segments.push(TemplateSegment::Static(cursor.to_owned()));
		}

		Ok(Self { segments })
	}

	/// Renders `records` against this compiled template.
	///
	/// # Errors
	///
	/// Returns [`ExtrudeError::TemplateSyntax`] if conditional directives inside a body are malformed.
	pub fn render(&self, records: &[LicenseRecord], options: ExtrudeOptions) -> Result<String, ExtrudeError> {
		let count_str = records.len().to_string();
		let mut out = String::new();

		for seg in &self.segments {
			match seg {
				TemplateSegment::Static(text) => {
					out.push_str(&render_document_placeholders(text, &count_str));
				}
				TemplateSegment::Each { body, join_with_newline } => {
					if *join_with_newline {
						let mut rows = Vec::with_capacity(records.len());
						for (idx, rec) in records.iter().enumerate() {
							rows.push(render_record_template(rec, idx, records.len(), body, options)?);
						}
						out.push_str(&rows.join("\n"));
					} else {
						for (idx, rec) in records.iter().enumerate() {
							out.push_str(&render_record_template(rec, idx, records.len(), body, options)?);
						}
					}
				}
			}
		}

		// Trim trailing newline once so both CLI `println!` and file writers control trailing EOL cleanly.
		while out.ends_with('\n') {
			out.pop();
		}
		Ok(out)
	}
}

fn render_document_placeholders(text: &str, count_str: &str) -> String {
	let mut out = String::with_capacity(text.len());
	let mut rest = text;
	while let Some(open_idx) = rest.find('{') {
		out.push_str(&rest[..open_idx]);
		let after_open = &rest[open_idx + 1..];
		let next_open = after_open.find('{');
		let next_close = after_open.find('}');
		match (next_close, next_open) {
			(Some(close_idx), None) => {
				let token = &after_open[..close_idx];
				if token == "count" {
					out.push_str(count_str);
				} else {
					out.push('{');
					out.push_str(token);
					out.push('}');
				}
				rest = &after_open[close_idx + 1..];
			}
			(Some(close_idx), Some(inner_open)) if close_idx < inner_open => {
				let token = &after_open[..close_idx];
				if token == "count" {
					out.push_str(count_str);
				} else {
					out.push('{');
					out.push_str(token);
					out.push('}');
				}
				rest = &after_open[close_idx + 1..];
			}
			_ => {
				out.push('{');
				rest = after_open;
			}
		}
	}
	out.push_str(rest);
	out
}

fn validate_conditionals(body: &str) -> Result<(), ExtrudeError> {
	let _ = evaluate_conditionals(body, &LicenseRecord::default())?;
	Ok(())
}

fn evaluate_conditionals(body: &str, record: &LicenseRecord) -> Result<String, ExtrudeError> {
	let mut out = String::with_capacity(body.len());
	let mut cursor = body;

	loop {
		let next_if = cursor.find("{{#if ");
		let next_unless = cursor.find("{{#unless ");

		let (pos, is_if, prefix_len, close_tag) = match (next_if, next_unless) {
			(Some(i), Some(u)) if i <= u => (i, true, "{{#if ".len(), "{{/if}}"),
			(Some(i), None) => (i, true, "{{#if ".len(), "{{/if}}"),
			(Some(_) | None, Some(u)) => (u, false, "{{#unless ".len(), "{{/unless}}"),
			(None, None) => break,
		};

		out.push_str(&cursor[..pos]);
		let after_kw = &cursor[pos + prefix_len..];
		let Some(head_close) = after_kw.find("}}") else {
			return Err(ExtrudeError::TemplateSyntax(String::from(
				"unclosed `{{#if ...}}` or `{{#unless ...}}` tag",
			)));
		};
		let field_name = after_kw[..head_close].trim();
		let Some(field_non_empty) = record_field_is_non_empty(record, field_name) else {
			return Err(ExtrudeError::TemplateSyntax(format!(
				"unknown conditional field `{field_name}` in `{{{{#{}}}}}`",
				if is_if { "if" } else { "unless" }
			)));
		};

		let inner_and_rest = &after_kw[head_close + 2..];
		let Some(end_rel) = inner_and_rest.find(close_tag) else {
			return Err(ExtrudeError::TemplateSyntax(format!("missing closing `{close_tag}`")));
		};

		let inner = &inner_and_rest[..end_rel];
		let condition_holds = if is_if { field_non_empty } else { !field_non_empty };
		if condition_holds {
			out.push_str(inner);
		}
		cursor = &inner_and_rest[end_rel + close_tag.len()..];
	}

	if cursor.contains("{{/if}}") || cursor.contains("{{/unless}}") {
		return Err(ExtrudeError::TemplateSyntax(String::from(
			"unexpected `{{/if}}` or `{{/unless}}` without matching opening tag",
		)));
	}

	out.push_str(cursor);
	Ok(out)
}

fn record_field_is_non_empty(record: &LicenseRecord, field: &str) -> Option<bool> {
	match field {
		"name" => Some(!record.name.is_empty()),
		"version" => Some(!record.version.is_empty()),
		"authors" => Some(!record.authors.is_empty()),
		"repository" => Some(!record.repository.is_empty()),
		"license" => Some(!record.license.is_empty()),
		"license_file" => Some(!record.license_file.is_empty()),
		"license_text" => Some(!record.license_text.is_empty()),
		"description" => Some(!record.description.is_empty()),
		"from" => Some(!record.from.is_empty()),
		_ => None,
	}
}

/// Renders a single [`LicenseRecord`] against a per-record template body string.
///
/// Supports `{name}`, `{version}`, `{authors}`, `{repository}`, `{license}`, `{license_file}`,
/// `{license_text}`, `{description}`, `{from}`, `{index}`, `{number}`, `{count}`, conditional blocks
/// `{{#if field}}...{{/if}}` / `{{#unless field}}...{{/unless}}`, and pipe modifiers `|html`, `|md`,
/// `|json`, `|csv`, `|raw`.
#[must_use]
pub fn extrude_record(record: &LicenseRecord, template_body: &str, options: ExtrudeOptions) -> String {
	render_record_template(record, 0, 1, template_body, options)
		.unwrap_or_else(|_| render_placeholders_only(record, 0, 1, template_body, options))
}

fn render_record_template(
	record: &LicenseRecord,
	index: usize,
	total_count: usize,
	template_body: &str,
	options: ExtrudeOptions,
) -> Result<String, ExtrudeError> {
	let expanded = if template_body.contains("{{#if ")
		|| template_body.contains("{{#unless ")
		|| template_body.contains("{{/if}}")
		|| template_body.contains("{{/unless}}")
	{
		evaluate_conditionals(template_body, record)?
	} else {
		template_body.to_owned()
	};
	Ok(render_placeholders_only(record, index, total_count, &expanded, options))
}

fn render_placeholders_only(
	record: &LicenseRecord,
	index: usize,
	total_count: usize,
	template_body: &str,
	options: ExtrudeOptions,
) -> String {
	let index_str = index.to_string();
	let number_str = (index + 1).to_string();
	let count_str = total_count.to_string();

	let mut out = String::with_capacity(template_body.len() + 64);
	let mut rest = template_body;

	while let Some(open_idx) = rest.find('{') {
		out.push_str(&rest[..open_idx]);
		let after_open = &rest[open_idx + 1..];
		let next_open = after_open.find('{');
		let next_close = after_open.find('}');

		let close_opt = match (next_close, next_open) {
			(Some(c), None) => Some(c),
			(Some(c), Some(o)) if c < o => Some(c),
			_ => None,
		};

		if let Some(close_idx) = close_opt {
			let token = &after_open[..close_idx];
			if let Some(rendered) = resolve_token_with_filters(token, record, &index_str, &number_str, &count_str, options) {
				out.push_str(&rendered);
			} else {
				out.push('{');
				out.push_str(token);
				out.push('}');
			}
			rest = &after_open[close_idx + 1..];
		} else {
			out.push('{');
			rest = after_open;
		}
	}

	out.push_str(rest);
	out
}

fn resolve_token_with_filters(
	token: &str,
	record: &LicenseRecord,
	index_str: &str,
	number_str: &str,
	count_str: &str,
	options: ExtrudeOptions,
) -> Option<String> {
	let mut parts = token.split('|');
	let field = parts.next()?.trim();
	let raw_value = match field {
		"name" => record.name.as_str(),
		"version" => record.version.as_str(),
		"authors" => record.authors.as_str(),
		"repository" => record.repository.as_str(),
		"license" => record.license.as_str(),
		"license_file" => record.license_file.as_str(),
		"license_text" => record.license_text.as_str(),
		"description" => record.description.as_str(),
		"from" => record.from.as_str(),
		"index" => index_str,
		"number" => number_str,
		"count" => count_str,
		_ => return None,
	};

	let filters: Vec<&str> = parts.map(str::trim).collect();
	if filters.is_empty() {
		if field == "authors" && options.escape_authors && (raw_value.contains('<') || raw_value.contains('>')) {
			return Some(raw_value.replace('<', "&lt;").replace('>', "&gt;"));
		}
		return Some(raw_value.to_owned());
	}

	let mut current = raw_value.to_owned();
	for filter in filters {
		current = match filter {
			"raw" => current,
			"html" => escape_html(&current),
			"md" => escape_markdown_cell(&current),
			"json" => escape_json_str(&current),
			"csv" => escape_csv_field(&current),
			_ => return None,
		};
	}
	Some(current)
}

/// Escapes `&`, `<`, `>`, `"`, and `'` for safe HTML text and attribute interpolation.
#[must_use]
pub fn escape_html(input: &str) -> String {
	let mut out = String::with_capacity(input.len());
	for ch in input.chars() {
		match ch {
			'&' => out.push_str("&amp;"),
			'<' => out.push_str("&lt;"),
			'>' => out.push_str("&gt;"),
			'"' => out.push_str("&quot;"),
			'\'' => out.push_str("&#39;"),
			_ => out.push(ch),
		}
	}
	out
}

/// Escapes `|` and collapses line breaks into `<br>` so values never break Markdown table cells.
#[must_use]
pub fn escape_markdown_cell(input: &str) -> String {
	let normalized = input.replace("\r\n", "\n");
	let mut out = String::with_capacity(normalized.len());
	for ch in normalized.chars() {
		match ch {
			'|' => out.push_str("\\|"),
			'\n' => out.push_str("<br>"),
			'<' => out.push_str("&lt;"),
			'>' => out.push_str("&gt;"),
			_ => out.push(ch),
		}
	}
	out
}

/// Escapes characters for safe embedding inside `"..."` string literals in JSON, TypeScript/JSX, and Rust.
#[must_use]
pub fn escape_json_str(input: &str) -> String {
	let mut out = String::with_capacity(input.len() + 8);
	for ch in input.chars() {
		match ch {
			'\\' => out.push_str("\\\\"),
			'"' => out.push_str("\\\""),
			'\n' => out.push_str("\\n"),
			'\r' => out.push_str("\\r"),
			'\t' => out.push_str("\\t"),
			'\u{08}' => out.push_str("\\b"),
			'\u{0C}' => out.push_str("\\f"),
			c if c.is_control() => {
				let _ = write!(out, "\\u{:04x}", c as u32);
			}
			c => out.push(c),
		}
	}
	out
}

/// Quotes and escapes a value according to RFC 4180 CSV rules whenever it contains `,`, `"`, `\n`, or `\r`.
#[must_use]
pub fn escape_csv_field(input: &str) -> String {
	if input.contains([',', '"', '\n', '\r']) {
		format!("\"{}\"", input.replace('"', "\"\""))
	} else {
		input.to_owned()
	}
}
