//! The MCP server's tools: what each one is (its name, description and
//! argument schema, for `tools/list`), and what it does. Each reads its
//! arguments into a typed struct and answers in plain text for a model.

use std::path::Path;

use serde_json::{json, Map, Value};

use parc_core::{fragment, recall};

use crate::jsonrpc::RpcError;
use crate::methods;

const DEFAULT_LIMIT: u64 = 20;
const MAX_LIMIT: u64 = 100;
/// Maximum parts returned by one `read_attachment` call.
const MAX_ATTACHMENT_PARTS: usize = 5;
/// Maximum extracted text characters returned by one `read_attachment` call.
const MAX_ATTACHMENT_CHARS: usize = 16_000;

const SEARCH_HELP: &str = "Search the vault. Plain words are full-text search (\"quoted phrase\" for exact) over fragment titles and bodies. \
Add `in:files` to search inside attached documents' extracted text instead (results name the file and page/slide/section). \
Filters, all AND-ed: type:todo, type:source, status:open, priority:high (also priority:>=medium), tag:backend or #backend, \
due:today|this-week|overdue|<date> (also >2026-01-01), created:<range>, updated:<range>, by:<author>, \
has:links|attachments|due|status, linked:<id>, in:files, is:archived (archived fragments are left out unless asked for) or is:all. \
Prefix a value with ! to negate it (status:!done). An empty query lists the most recently updated fragments.";

// ── Tool definitions ───────────────────────────────────────────────────

pub(super) fn tool(
    name: &str,
    title: &str,
    description: &str,
    schema: Value,
    annotations: Value,
) -> Value {
    let mut annotations = annotations;
    annotations["title"] = json!(title);
    annotations["openWorldHint"] = json!(false);
    json!({
        "name": name,
        "title": title,
        "description": description,
        "inputSchema": schema,
        "annotations": annotations,
    })
}

pub(super) fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

pub(super) fn read_only_hints() -> Value {
    json!({ "readOnlyHint": true })
}

pub(super) fn search_tool() -> Value {
    tool(
        "search",
        "Search parc",
        SEARCH_HELP,
        object(
            json!({
                "query": { "type": "string", "description": "Words and filters, e.g. `type:decision #search` or `status:open due:this-week`." },
                "limit": { "type": "integer", "minimum": 1, "maximum": MAX_LIMIT, "description": "Most results to return (default 20)." },
            }),
            &[],
        ),
        read_only_hints(),
    )
}

pub(super) fn recall_tool() -> Value {
    tool(
        "recall",
        "Recall related fragments",
        "Find fragments related to a saved fragment or to text being written, however long ago they were written. \
Each comes with why it matched (shared words, tags, links, similar meaning), its revision and short verbatim excerpts with line numbers. \
Pass `id` for a saved fragment, or `text` for a draft (with `id` too when the draft edits that fragment). \
No results means nothing is clearly related: say so rather than guess. \
When the meaning model is installed on this computer, a note that says the same thing in other words, or in another language, is found too; \
the result says when it isn't, and then such a note can be missed.",
        object(
            json!({
                "id": { "type": "string", "description": "Fragment ID or unique prefix." },
                "text": { "type": "string", "description": "Draft title and body. Its #tags and [[links]] count." },
                "tags": { "type": "array", "items": { "type": "string" }, "description": "The draft's tags, with text." },
                "limit": { "type": "integer", "minimum": 1, "maximum": recall::MAX_LIMIT, "description": "Most fragments to return (default 5)." },
            }),
            &[],
        ),
        read_only_hints(),
    )
}

pub(super) fn get_tool() -> Value {
    tool(
        "get_fragment",
        "Read a fragment",
        "Read one fragment in full: its Markdown file (frontmatter and body), its revision, attached files with their extracted-text status, and the fragments that link to it.",
        object(
            json!({ "id": { "type": "string", "description": "Fragment ID or unique prefix." } }),
            &["id"],
        ),
        read_only_hints(),
    )
}

pub(super) fn read_attachment_tool() -> Value {
    tool(
        "read_attachment",
        "Read extracted attachment text",
        "Read extracted text from an attached document (PDF pages, PPTX slides, or DOCX/HTML sections). \
Returns at most 5 parts per call within a character budget, along with total part count, so request only the pages or slides you need. \
Cite specific pages in answers as `[[ID]] p. 12`.",
        object(
            json!({
                "id": { "type": "string", "description": "Fragment ID or unique prefix." },
                "filename": { "type": "string", "description": "Attachment filename listed on the fragment." },
                "from": { "type": "integer", "minimum": 1, "description": "1-based first page, slide, or section (default 1)." },
                "to": { "type": "integer", "minimum": 1, "description": "1-based last page, slide, or section (capped at 5 parts per call)." },
            }),
            &["id", "filename"],
        ),
        read_only_hints(),
    )
}

pub(super) fn types_tool() -> Value {
    tool(
        "list_types",
        "List fragment types",
        "List the vault's fragment types with their fields, allowed values and defaults. Use it before creating or updating fields.",
        object(json!({}), &[]),
        read_only_hints(),
    )
}

pub(super) fn tags_tool() -> Value {
    tool(
        "list_tags",
        "List tags",
        "List every tag in use with how many fragments carry it, most used first.",
        object(json!({}), &[]),
        read_only_hints(),
    )
}

pub(super) fn create_tool() -> Value {
    tool(
        "create_fragment",
        "Create a fragment",
        "Create a note, todo, decision, risk, idea or other vault type. Fields the type defines (status, priority, due, …) go in `fields`; see list_types. \
         Body is Markdown; #hashtags in it become tags and [[id-prefix]] or [[Title]] link to other fragments.",
        object(
            json!({
                "type": { "type": "string", "description": "Type name or alias, e.g. note, todo, decision, risk, idea." },
                "title": { "type": "string" },
                "body": { "type": "string", "description": "Markdown body." },
                "tags": { "type": "array", "items": { "type": "string" } },
                "links": { "type": "array", "items": { "type": "string" }, "description": "IDs (or prefixes) of fragments to link to." },
                "fields": { "type": "object", "description": "Type-specific fields, e.g. {\"status\": \"open\", \"priority\": \"high\", \"due\": \"friday\"}. Dates accept words like today, tomorrow, friday, next-week." },
            }),
            &["type", "title"],
        ),
        json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false }),
    )
}

pub(super) fn update_tool() -> Value {
    tool(
        "update_fragment",
        "Update a fragment",
        "Change a fragment's title, body, tags or fields. `body` replaces the whole body; `append` adds a paragraph to the end instead. \
         `fields` sets type-specific fields; null removes an optional one. Pass the revision from get_fragment as `expected_revision` \
         to refuse the update if the fragment was saved since. Earlier versions stay in the fragment's history.",
        object(
            json!({
                "id": { "type": "string", "description": "Fragment ID or unique prefix." },
                "title": { "type": "string" },
                "body": { "type": "string", "description": "New Markdown body, replacing the old one." },
                "append": { "type": "string", "description": "Markdown to add at the end of the body." },
                "tags": { "type": "array", "items": { "type": "string" }, "description": "Replaces the frontmatter tags." },
                "fields": { "type": "object", "description": "Type-specific fields to set, e.g. {\"status\": \"done\"}." },
                "expected_revision": { "type": "string" },
            }),
            &["id"],
        ),
        json!({ "readOnlyHint": false, "destructiveHint": true, "idempotentHint": false }),
    )
}

pub(super) fn link_tool() -> Value {
    tool(
        "link_fragments",
        "Link two fragments",
        "Link two fragments to each other (both directions), e.g. a decision to the risk it addresses.",
        object(
            json!({
                "a": { "type": "string", "description": "Fragment ID or unique prefix." },
                "b": { "type": "string", "description": "Fragment ID or unique prefix." },
            }),
            &["a", "b"],
        ),
        json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true }),
    )
}

// ── Tool implementations ───────────────────────────────────────────────

pub(super) type ToolResult = Result<String, String>;

/// Refuse arguments the tool doesn't take, so a misspelt `content` for
/// `body` is an error the model can fix rather than silently dropped text.
/// A tool's arguments as `T`: an unknown name, a wrong type or a missing
/// one is told to the model in plain words. Null counts as not given.
pub(super) fn parse_args<T: serde::de::DeserializeOwned>(
    args: &Map<String, Value>,
) -> Result<T, String> {
    serde_json::from_value(Value::Object(args.clone()))
        .map_err(|e| format!("invalid arguments: {e}"))
}

/// `value`, refused when blank.
pub(super) fn required<'a>(value: &'a str, name: &str) -> Result<&'a str, String> {
    Some(value.trim())
        .filter(|v| !v.is_empty())
        .ok_or_else(|| format!("'{name}' is required"))
}

/// A count of at least one, or `default` when not given.
pub(super) fn positive(value: Option<u64>, name: &str, default: u64) -> Result<u64, String> {
    match value {
        None => Ok(default),
        Some(0) => Err(format!("'{name}' must be a positive integer")),
        Some(n) => Ok(n),
    }
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchArgs {
    query: Option<String>,
    limit: Option<u64>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RecallArgs {
    id: Option<String>,
    text: Option<String>,
    tags: Option<Vec<String>>,
    limit: Option<u64>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct IdArgs {
    id: String,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadAttachmentArgs {
    id: String,
    filename: String,
    from: Option<u64>,
    to: Option<u64>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateArgs {
    #[serde(rename = "type")]
    fragment_type: String,
    title: String,
    body: Option<String>,
    tags: Option<Vec<String>>,
    links: Option<Vec<String>>,
    fields: Option<Map<String, Value>>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateArgs {
    id: String,
    title: Option<String>,
    body: Option<String>,
    append: Option<String>,
    tags: Option<Vec<String>>,
    fields: Option<Map<String, Value>>,
    expected_revision: Option<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct LinkArgs {
    a: String,
    b: String,
}

/// Resolve an ID or prefix to a full ID. An ambiguous prefix lists what it
/// matches, so the model can pick one without another search.
pub(super) fn resolve_id(vault: &Path, id: &str) -> Result<String, String> {
    match fragment::resolve_id(vault, id) {
        Ok(full) => Ok(full),
        Err(parc_core::ParcError::AmbiguousId(prefix, count)) => {
            let upper = prefix.to_uppercase();
            let mut text = format!(
                "'{}' matches {} fragments; use a longer prefix:",
                prefix, count
            );
            let ids = fragment::list_fragment_ids(vault).map_err(|e| e.to_string())?;
            for candidate in ids.iter().filter(|c| c.starts_with(&upper)).take(10) {
                let title = fragment::read_fragment(vault, candidate)
                    .map(|f| format!("[{}]  {}", f.fragment_type, f.title))
                    .unwrap_or_default();
                text.push_str(&format!("\n- {}  {}", candidate, title));
            }
            Err(text)
        }
        Err(e) => Err(e.to_string()),
    }
}

pub(super) fn rpc_message(e: RpcError) -> String {
    match e.data {
        Some(Value::String(detail)) => detail,
        _ => e.message,
    }
}

pub(super) fn str_field<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or("")
}

pub(super) fn tags_text(value: &Value) -> String {
    value
        .get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .map(|t| format!("#{}", t))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

pub(super) fn warnings_text(value: &Value) -> String {
    value
        .get("warnings")
        .and_then(Value::as_array)
        .map(|w| {
            w.iter()
                .filter_map(Value::as_str)
                .map(|w| format!("\nwarning: {}", w))
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn search(
    conn: &parc_core::index::Connection,
    args: &Map<String, Value>,
    evidence: &mut Vec<Value>,
) -> ToolResult {
    let a: SearchArgs = parse_args(args)?;
    let query = a.query.as_deref().unwrap_or("").trim();
    let limit = positive(a.limit, "limit", DEFAULT_LIMIT)?.min(MAX_LIMIT);
    let results = methods::fragment::search_on(conn, json!({ "query": query, "limit": limit }))
        .map_err(rpc_message)?;
    let results = results.as_array().cloned().unwrap_or_default();
    if results.is_empty() {
        return Ok(if query.is_empty() {
            "The vault has no fragments yet.".to_string()
        } else {
            format!("No fragments match `{}`.", query)
        });
    }

    let mut text = format!(
        "{} fragment{}{}:\n",
        results.len(),
        if results.len() == 1 { "" } else { "s" },
        if results.len() as u64 == limit {
            " (limit reached; narrow the query or raise limit)"
        } else {
            ""
        }
    );
    for r in &results {
        let start = text.len();
        let mut kind = str_field(r, "type").to_string();
        if let Some(status) = r.get("status").and_then(Value::as_str) {
            kind = format!("{}, {}", kind, status);
        }
        if r.get("archived").and_then(Value::as_bool) == Some(true) {
            kind.push_str(", archived");
        }
        let updated = str_field(r, "updated_at");
        text.push_str(&format!(
            "\n{}  [{}]  {}",
            str_field(r, "id"),
            kind,
            str_field(r, "title")
        ));
        let tags = tags_text(r);
        if !tags.is_empty() {
            text.push_str(&format!("  {}", tags));
        }
        text.push_str(&format!(
            "  (updated {})",
            updated.get(..10).unwrap_or(updated)
        ));
        if let Some(snippet) = r.get("snippet").and_then(Value::as_str) {
            let snippet = snippet.split_whitespace().collect::<Vec<_>>().join(" ");
            if !snippet.is_empty() {
                text.push_str(&format!("\n    {}", snippet));
            }
        }
        if let Some(file_hits) = r.get("file_hits").and_then(Value::as_array) {
            for fh in file_hits {
                let fname = str_field(fh, "filename");
                let label = str_field(fh, "label");
                let snip = str_field(fh, "snippet")
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ");
                text.push_str(&format!("\n    {} ({}): {}", fname, label, snip));
            }
        }
        let id = str_field(r, "id");
        let rev: String = conn
            .query_row(
                "SELECT revision FROM fragment_files WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        evidence.push(json!({"id": id, "revision": rev, "start": start, "end": text.len()}));
    }
    Ok(text)
}

pub(super) fn recall(
    vault: &Path,
    conn: &parc_core::index::Connection,
    args: &Map<String, Value>,
    evidence: &mut Vec<Value>,
) -> ToolResult {
    let a: RecallArgs = parse_args(args)?;
    let mut params = json!({});
    if let Some(id) = a.id.as_deref().filter(|s| !s.trim().is_empty()) {
        params["id"] = json!(resolve_id(vault, id)?);
    }
    if let Some(text) = a.text {
        params["text"] = json!(text);
    }
    if let Some(tags) = a.tags {
        params["tags"] = json!(tags);
    }
    if let Some(limit) = a.limit {
        params["limit"] = json!(limit);
    }
    let ctx = methods::recall::context_on(vault, conn, params).map_err(rpc_message)?;
    let sources = ctx["sources"].as_array().cloned().unwrap_or_default();
    let meaning = &ctx["meaning"];
    let note = if meaning.is_null() {
        "\n(The meaning model isn't installed, so matching was by words, tags and links only.)"
            .to_string()
    } else {
        match meaning["pending"].as_u64().unwrap_or(0) {
            0 => String::new(),
            pending => format!(
                "\n(The meaning model hasn't read {pending} fragment{} yet; \
                 those were matched by words, tags and links only.)",
                if pending == 1 { "" } else { "s" }
            ),
        }
    };
    if sources.is_empty() {
        let searched = ctx["seed"]["words"].as_array().map_or(0, Vec::len);
        return Ok(
            if searched == 0 && ctx["seed"]["tags"].as_array().is_none_or(Vec::is_empty) {
                "Nothing to go on yet: the text has no words to search for.".to_string()
            } else {
                format!("Nothing in the vault is clearly related.{note}")
            },
        );
    }
    let mut text = format!(
        "{} related fragment{}{}:{note}\n",
        sources.len(),
        if sources.len() == 1 { "" } else { "s" },
        if ctx["truncated"] == true {
            " (more were found; raise limit to see them)"
        } else {
            ""
        }
    );
    for s in &sources {
        let start = text.len();
        let mut kind = str_field(s, "type").to_string();
        if let Some(status) = s.get("status").and_then(Value::as_str) {
            kind = format!("{}, {}", kind, status);
        }
        if s["archived"] == true {
            kind.push_str(", archived");
        }
        let created = str_field(s, "created_at");
        text.push_str(&format!(
            "\n{}  [{}]  {}  (created {}, revision {})",
            str_field(s, "id"),
            kind,
            str_field(s, "title"),
            created.get(..10).unwrap_or(created),
            str_field(s, "revision"),
        ));
        let reasons = &s["reasons"];
        let list = |key: &str| -> Vec<String> {
            reasons[key]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut why = Vec::new();
        if reasons["linked"] == true {
            why.push("linked".to_string());
        }
        let tags = list("shared_tags");
        if !tags.is_empty() {
            why.push(format!(
                "tags {}",
                tags.iter()
                    .map(|t| format!("#{t}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            ));
        }
        let words = list("shared_words");
        if !words.is_empty() {
            why.push(format!("words {}", words.join(", ")));
        }
        if reasons["similar"] == true {
            let s = reasons["similarity"].as_f64().unwrap_or(0.0);
            why.push(format!("similar meaning ({s:.2})"));
        }
        text.push_str(&format!("\n    why: {}", why.join("; ")));
        for e in s["excerpts"].as_array().into_iter().flatten() {
            let at = if let Some(att) = e.get("attachment").and_then(Value::as_str) {
                let loc = str_field(e, "label");
                if loc.is_empty() {
                    att.to_string()
                } else {
                    format!("{att} ({loc})")
                }
            } else {
                let column = e["column"].as_u64().unwrap_or(1);
                if column > 1 {
                    format!("line {}, from column {}", e["line"], column)
                } else {
                    format!("line {}", e["line"])
                }
            };
            text.push_str(&format!("\n    {}: \"{}\"", at, str_field(e, "text")));
        }
        evidence.push(
            json!({"id": s["id"], "revision": s["revision"], "start": start, "end": text.len()}),
        );
    }
    Ok(text)
}

pub(super) fn get_fragment(
    vault: &Path,
    conn: &parc_core::index::Connection,
    args: &Map<String, Value>,
    evidence: &mut Vec<Value>,
) -> ToolResult {
    let a: IdArgs = parse_args(args)?;
    let id = resolve_id(vault, required(&a.id, "id")?)?;
    let (frag, revision) = fragment::read_with_revision(vault, &id).map_err(|e| e.to_string())?;
    let backlinks =
        methods::link::backlinks_on(vault, conn, json!({ "id": frag.id })).map_err(rpc_message)?;

    let content = fragment::serialize_fragment(&frag).map_err(|e| e.to_string())?;
    let mut text = format!(
        "Fragment {} ({}), file fragments/{}.md, revision {}\n\n{}",
        frag.id,
        frag.fragment_type,
        frag.id,
        revision,
        content.trim_end()
    );
    evidence.push(json!({"id": frag.id, "revision": revision, "start": 0, "end": text.len()}));
    let backlinks = backlinks.as_array().cloned().unwrap_or_default();
    if !backlinks.is_empty() {
        text.push_str("\n\nLinked from:");
        for b in &backlinks {
            text.push_str(&format!(
                "\n- {}  [{}]  {}",
                str_field(b, "id"),
                str_field(b, "type"),
                str_field(b, "title")
            ));
        }
    }
    {
        if let Ok(atts) = parc_core::extract::list_status(conn, vault, &frag.id) {
            if !atts.is_empty() {
                text.push_str("\n\nAttachments:");
                for a in &atts {
                    let detail = match a.status.as_str() {
                        "ready" => {
                            let unit = match a.unit {
                                Some(parc_core::extract::PartUnit::Page) => "pages",
                                Some(parc_core::extract::PartUnit::Slide) => "slides",
                                Some(parc_core::extract::PartUnit::Section) => "sections",
                                None => "parts",
                            };
                            format!("ready, {} {}", a.parts, unit)
                        }
                        "no_text" => "no extractable text".to_string(),
                        "error" => format!("error: {}", a.error.as_deref().unwrap_or("unreadable")),
                        other => other.to_string(),
                    };
                    text.push_str(&format!(
                        "\n- {} ({} bytes, {})",
                        a.filename, a.size, detail
                    ));
                }
            }
        }
    }
    Ok(text)
}

pub(super) fn read_attachment(
    vault: &Path,
    conn: &parc_core::index::Connection,
    args: &Map<String, Value>,
    read_only: bool,
    evidence: &mut Vec<Value>,
) -> ToolResult {
    let a: ReadAttachmentArgs = parse_args(args)?;
    let id = resolve_id(vault, required(&a.id, "id")?)?;
    let filename = required(&a.filename, "filename")?;
    let from = usize::try_from(positive(a.from, "from", 1)?).unwrap_or(usize::MAX);
    let requested_to = match a.to {
        None => None,
        Some(to) => Some(usize::try_from(positive(Some(to), "to", 1)?).unwrap_or(usize::MAX)),
    };

    let read = if read_only {
        parc_core::extract::read_parts_read_only
    } else {
        parc_core::extract::read_parts
    };
    let extracted = read(vault, conn, &id, filename).map_err(|e| e.to_string())?;
    let Some(ext) = extracted else {
        return Ok(format!(
            "Attachment '{}' on {} has no extractable text.",
            filename, id
        ));
    };
    let total = ext.parts.len();
    if total == 0 {
        return Ok(format!(
            "Attachment '{}' on {} has no text content.",
            filename, id
        ));
    }
    if from > total {
        return Err(format!(
            "'from' ({from}) exceeds total parts ({total}) of '{}'",
            filename
        ));
    }
    let max_to = (from + MAX_ATTACHMENT_PARTS - 1).min(total);
    let to = requested_to.unwrap_or(max_to).min(max_to).max(from);
    let capped_parts = requested_to.is_some_and(|t| t > max_to);

    let unit_plural = match ext.unit {
        parc_core::extract::PartUnit::Page => "pages",
        parc_core::extract::PartUnit::Slide => "slides",
        parc_core::extract::PartUnit::Section => "sections",
    };
    let mut out = format!(
        "Attachment {} on {} ({} {} total; showing {}-{}):\n",
        filename, id, total, unit_plural, from, to
    );
    // Characters, as MAX_ATTACHMENT_CHARS counts them (not bytes).
    let mut budget = MAX_ATTACHMENT_CHARS;
    // The first part not shown in full, where the next call should start.
    let mut next = to + 1;
    let (_, revision) = fragment::read_with_revision(vault, &id).map_err(|e| e.to_string())?;
    for part in from..=to {
        let Some(body) = ext.parts.get(part - 1) else {
            continue;
        };
        let label = ext.unit.format_ref(part, Some(body));
        let header = format!("\n--- {} ---\n", label);
        let header_chars = header.chars().count();
        if budget < header_chars {
            next = part;
            break;
        }
        out.push_str(&header);
        budget -= header_chars;
        let start = out.len();
        let char_count = body.chars().count();
        if char_count < budget {
            out.push_str(body);
            evidence.push(json!({"id": id, "revision": revision, "filename": filename, "part": part, "part_revision": fragment::content_revision(body.as_bytes()), "unit": ext.unit, "start": start, "end": out.len()}));
            out.push('\n');
            budget -= char_count + 1;
        } else {
            let clipped: String = body.chars().take(budget).collect();
            out.push_str(&clipped);
            evidence.push(json!({"id": id, "revision": revision, "filename": filename, "part": part, "part_revision": fragment::content_revision(body.as_bytes()), "unit": ext.unit, "start": start, "end": out.len()}));
            out.push_str("\n… (truncated to character budget)\n");
            next = part;
            break;
        }
    }
    if next <= total {
        let why = if next <= to {
            "the character budget ran out".to_string()
        } else if capped_parts {
            format!(
                "at most {} {} are read per call",
                MAX_ATTACHMENT_PARTS, unit_plural
            )
        } else {
            "only those were asked for".to_string()
        };
        out.push_str(&format!(
            "\n({} {} not shown: {}. Call read_attachment with from: {} to continue.)",
            total - next + 1,
            unit_plural,
            why,
            next
        ));
    }
    Ok(out)
}

pub(super) fn list_types(vault: &Path, args: &Map<String, Value>) -> ToolResult {
    let NoArgs {} = parse_args(args)?;
    let schemas = methods::schema::list(vault, json!({})).map_err(rpc_message)?;
    let mut text =
        String::from("Fragment types (the body and title, tags and links are common to all):\n");
    for schema in schemas.as_array().into_iter().flatten() {
        text.push_str(&format!("\n{}", str_field(schema, "name")));
        if let Some(alias) = schema.get("alias").and_then(Value::as_str) {
            text.push_str(&format!(" (alias {})", alias));
        }
        if schema.get("enabled").and_then(Value::as_bool) == Some(false) {
            text.push_str(
                " [turned off: existing fragments can change, new ones can't be created]",
            );
        }
        let fields = schema
            .get("fields")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if fields.is_empty() {
            text.push_str(": no extra fields");
        }
        for field in &fields {
            let kind = match field.get("values").and_then(Value::as_array) {
                Some(values) => values
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" | "),
                None => str_field(field, "kind").to_string(),
            };
            text.push_str(&format!("\n  {}: {}", str_field(field, "name"), kind));
            if field.get("required").and_then(Value::as_bool) == Some(true) {
                text.push_str(", required");
            }
            if let Some(default) = field.get("default").and_then(Value::as_str) {
                text.push_str(&format!(", default {}", default));
            }
        }
    }
    Ok(text)
}

pub(super) fn list_tags(
    conn: &parc_core::index::Connection,
    args: &Map<String, Value>,
) -> ToolResult {
    let NoArgs {} = parse_args(args)?;
    let tags = methods::tags::list_on(conn).map_err(rpc_message)?;
    let tags = tags.as_array().cloned().unwrap_or_default();
    if tags.is_empty() {
        return Ok("No tags in use yet.".to_string());
    }
    Ok(tags
        .iter()
        .map(|t| {
            format!(
                "#{} ({})",
                str_field(t, "tag"),
                t.get("count").and_then(Value::as_u64).unwrap_or(0)
            )
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

pub(super) fn create_fragment(vault: &Path, args: &Map<String, Value>) -> ToolResult {
    let a: CreateArgs = parse_args(args)?;
    let mut params = json!({
        "type": required(&a.fragment_type, "type")?,
        "title": required(&a.title, "title")?,
        "fields": a.fields.unwrap_or_default(),
    });
    if let Some(body) = a.body {
        params["body"] = json!(body);
    }
    if let Some(tags) = a.tags {
        params["tags"] = json!(tags);
    }
    if let Some(links) = a.links {
        params["links"] = json!(links);
    }
    let saved = methods::fragment::create(vault, params).map_err(rpc_message)?;
    Ok(format!(
        "Created {} {}: {} (revision {}){}",
        str_field(&saved, "type"),
        str_field(&saved, "id"),
        str_field(&saved, "title"),
        str_field(&saved, "revision"),
        warnings_text(&saved)
    ))
}

pub(super) fn update_fragment(vault: &Path, args: &Map<String, Value>) -> ToolResult {
    let a: UpdateArgs = parse_args(args)?;
    let id = resolve_id(vault, required(&a.id, "id")?)?;
    let mut params = json!({ "id": id, "fields": a.fields.unwrap_or_default() });
    if let Some(title) = a.title {
        params["title"] = json!(title);
    }
    if let Some(tags) = a.tags {
        params["tags"] = json!(tags);
    }
    if let Some(revision) = a.expected_revision {
        params["expected_revision"] = json!(revision);
    }
    let has_body = a.body.is_some();
    if let Some(body) = a.body {
        params["body"] = json!(body);
    }

    if let Some(append) = a.append.as_deref() {
        if has_body {
            return Err("pass either 'body' or 'append', not both".into());
        }
        let (frag, revision) =
            fragment::read_with_revision(vault, &id).map_err(|e| e.to_string())?;
        let body = frag.body.trim_end();
        params["body"] = json!(if body.is_empty() {
            append.trim().to_string()
        } else {
            format!("{}\n\n{}", body, append.trim())
        });
        // The body was built from this revision: never write it over a newer save.
        if params.get("expected_revision").is_none() {
            params["expected_revision"] = json!(revision);
        }
    }

    let saved = methods::fragment::update(vault, params).map_err(|e| {
        if e.code == crate::jsonrpc::CONFLICT {
            "the fragment was saved since that revision; read it again with get_fragment and retry"
                .to_string()
        } else {
            rpc_message(e)
        }
    })?;
    Ok(format!(
        "Updated {} {}: {} (revision {}){}",
        str_field(&saved, "type"),
        str_field(&saved, "id"),
        str_field(&saved, "title"),
        str_field(&saved, "revision"),
        warnings_text(&saved)
    ))
}

pub(super) fn link_fragments(vault: &Path, args: &Map<String, Value>) -> ToolResult {
    let LinkArgs { a, b } = parse_args(args)?;
    let a = resolve_id(vault, required(&a, "a")?)?;
    let b = resolve_id(vault, required(&b, "b")?)?;
    let result =
        methods::link::link(vault, json!({ "id_a": a, "id_b": b })).map_err(rpc_message)?;
    let ids: Vec<&str> = result
        .get("linked")
        .and_then(Value::as_array)
        .map(|ids| ids.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    Ok(format!(
        "Linked {} and {} (both directions).{}",
        ids.first().copied().unwrap_or(&a),
        ids.get(1).copied().unwrap_or(&b),
        warnings_text(&result)
    ))
}
