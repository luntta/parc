use std::path::Path;

use anyhow::{bail, Result};
use parc_core::config::load_config;
use parc_core::fragment::{self, parse_fragment, serialize_fragment, validate_fragment};
use parc_core::schema::{load_schemas, load_template};
use serde_json::Value;

use crate::hooks::{cli_writer, report_warnings};
use crate::render::sanitize_terminal_text;

#[allow(clippy::too_many_arguments)]
/// What `parc new` takes after the type, and a type alias (`parc t`) too.
#[derive(clap::Args, Debug, Default)]
pub struct NewArgs {
    /// Title (positional, takes precedence over --title)
    pub title: Option<String>,
    /// Title (flag alternative)
    #[arg(long = "title", name = "title_flag")]
    pub title_flag: Option<String>,
    /// Body text (skips $EDITOR)
    #[arg(long)]
    pub body: Option<String>,
    /// Add tags
    #[arg(long)]
    pub tag: Vec<String>,
    /// Link to other fragments
    #[arg(long)]
    pub link: Vec<String>,
    /// Due date (YYYY-MM-DD)
    #[arg(long)]
    pub due: Option<String>,
    /// Priority level
    #[arg(long)]
    pub priority: Option<String>,
    /// Status
    #[arg(long)]
    pub status: Option<String>,
    /// Assignee
    #[arg(long)]
    pub assignee: Option<String>,
    /// Output as JSON
    #[arg(long)]
    pub json: bool,
}

pub fn run(vault: &Path, type_name: &str, args: NewArgs) -> Result<()> {
    let NewArgs {
        title,
        title_flag,
        body,
        tag: tags,
        link: links,
        due,
        priority,
        status,
        assignee,
        json,
    } = args;
    let title = title.or(title_flag);
    let config = load_config(vault)?;
    let schemas = load_schemas(vault)?;

    let schema = schemas
        .resolve(type_name)
        .ok_or_else(|| anyhow::anyhow!("unknown type: {}", type_name))?;

    // Refuse before $EDITOR opens, so nothing typed there is lost at save.
    config.types.check_enabled(&schema.name)?;

    let resolved_type = &schema.name.clone();
    let mut fragment = fragment::new_fragment(resolved_type, "", schema, &config);

    // Apply CLI arguments
    if let Some(ref t) = title {
        fragment.title = t.clone();
    }
    for tag in &tags {
        if !fragment.tags.contains(tag) {
            fragment.tags.push(tag.clone());
        }
    }
    fragment.links = links;

    // Apply type-specific fields
    if let Some(s) = status {
        fragment
            .extra_fields
            .insert("status".to_string(), Value::String(s));
    }
    if let Some(d) = due {
        let resolved = parc_core::date::resolve_due_date(&d)?;
        fragment
            .extra_fields
            .insert("due".to_string(), Value::String(resolved));
    }
    if let Some(p) = priority {
        fragment
            .extra_fields
            .insert("priority".to_string(), Value::String(p));
    }
    if let Some(a) = assignee {
        fragment
            .extra_fields
            .insert("assignee".to_string(), Value::String(a));
    }

    // Set body if provided via --body flag
    if let Some(ref b) = body {
        fragment.body = b.clone();
    }

    // Decide whether to open editor (--body skips editor)
    let should_open_editor = body.is_none() && (!schema.editor_skip || title.is_none());

    let mut writer = cli_writer(vault);
    let fragment = if should_open_editor {
        // Prepare template content
        let template = load_template(vault, resolved_type).unwrap_or_default();

        // If we have a template, parse it and merge with our fragment data
        let editor_content = build_editor_content(&fragment, &template)?;

        crate::editor::with_draft(&editor_content, |tmp_path| {
            let frag = run_editor_loop(vault, tmp_path, schema, &config)?;
            Ok(writer.create(frag)?)
        })?
    } else {
        validate_fragment(&fragment, schema)?;
        writer.create(fragment)?
    };
    report_warnings(&mut writer);

    print_result(&fragment, json)
}

fn build_editor_content(fragment: &fragment::Fragment, template: &str) -> Result<String> {
    // Start with the serialized fragment as the base
    let mut frag_for_editor = fragment.clone();

    // If template has body content, use that
    if let Ok((_, template_body)) = parse_template_parts(template) {
        if frag_for_editor.body.is_empty() && !template_body.trim().is_empty() {
            frag_for_editor.body = template_body;
        }
    }

    Ok(serialize_fragment(&frag_for_editor)?)
}

fn parse_template_parts(template: &str) -> Result<(String, String)> {
    let content = template.trim_start();
    if !content.starts_with("---") {
        return Ok((String::new(), template.to_string()));
    }
    let after = &content[3..];
    let after = after.trim_start_matches(['\r', '\n']);
    if let Some(end) = after.find("\n---") {
        let _frontmatter = &after[..end];
        let body_start = end + 4;
        let body = if body_start < after.len() {
            let rest = &after[body_start..];
            rest.strip_prefix('\n').unwrap_or(rest).to_string()
        } else {
            String::new()
        };
        Ok((_frontmatter.to_string(), body))
    } else {
        Ok((String::new(), template.to_string()))
    }
}

fn run_editor_loop(
    vault: &Path,
    tmp_path: &Path,
    schema: &parc_core::schema::Schema,
    config: &parc_core::config::Config,
) -> Result<fragment::Fragment> {
    let mut last_error: Option<String> = None;

    loop {
        if let Some(ref err) = last_error {
            eprintln!("Validation error: {}", sanitize_terminal_text(err));
            eprintln!("Re-opening editor. Save empty file to abort.");
        }

        let status = crate::editor::open(config, tmp_path)?;

        if !status.success() {
            bail!("editor exited with non-zero status");
        }

        let content = std::fs::read_to_string(tmp_path)?;

        // Abort if empty or unchanged
        if content.trim().is_empty() {
            let _ = std::fs::remove_file(tmp_path);
            bail!("aborted: empty content");
        }

        match parse_fragment(&content) {
            Ok(frag) => {
                // Validate
                let actual_schema = parc_core::schema::load_schemas(vault)?;
                let s = actual_schema.resolve(&frag.fragment_type).unwrap_or(schema);
                match validate_fragment(&frag, s) {
                    Ok(()) => {
                        return Ok(frag);
                    }
                    Err(e) => {
                        last_error = Some(e.to_string());
                    }
                }
            }
            Err(e) => {
                last_error = Some(e.to_string());
            }
        }
    }
}

fn print_result(fragment: &fragment::Fragment, json: bool) -> Result<()> {
    if json {
        let json_val = serde_json::json!({
            "id": fragment.id,
            "type": fragment.fragment_type,
            "title": fragment.title,
        });
        println!("{}", serde_json::to_string_pretty(&json_val)?);
    } else {
        println!("{}", fragment.id);
    }
    Ok(())
}
