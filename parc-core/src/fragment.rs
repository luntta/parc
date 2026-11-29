use std::collections::BTreeMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::config::Config;
use crate::error::ParcError;
use crate::schema::{FieldType, Schema};
use crate::secure_fs;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Fragment {
    pub id: String,
    pub fragment_type: String,
    pub title: String,
    pub tags: Vec<String>,
    pub links: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub created_by: Option<String>,
    pub extra_fields: BTreeMap<String, Value>,
    pub body: String,
}

/// The frontmatter keys every fragment has, held in [`Fragment`]'s own
/// members. Anything else in the frontmatter is an `extra_fields` entry, and an
/// `extra_fields` entry can't use one of these names.
pub const ENVELOPE_KEYS: [&str; 9] = [
    "id",
    "type",
    "title",
    "tags",
    "links",
    "attachments",
    "created_at",
    "updated_at",
    "created_by",
];

/// Generate a new ULID string.
pub fn new_id() -> String {
    ulid::Ulid::new().to_string()
}

/// Reject anything that isn't a valid ULID. Centralized so every filesystem
/// path built from an id is guarded against traversal.
pub fn validate_id(id: &str) -> Result<(), ParcError> {
    ulid::Ulid::from_string(id)
        .map_err(|_| ParcError::ValidationError(format!("invalid fragment id '{}'", id)))?;
    Ok(())
}

/// Create a new fragment with defaults from a schema.
pub fn new_fragment(
    fragment_type: &str,
    title: &str,
    schema: &Schema,
    config: &Config,
) -> Fragment {
    let now = Utc::now();
    let mut extra_fields = BTreeMap::new();

    for field in &schema.fields {
        if let Some(ref default) = field.default {
            extra_fields.insert(field.name.clone(), Value::String(default.clone()));
        }
    }

    let mut tags = config.default_tags.clone();
    tags.dedup();

    Fragment {
        id: new_id(),
        fragment_type: fragment_type.to_string(),
        title: title.to_string(),
        tags,
        links: Vec::new(),
        attachments: Vec::new(),
        created_at: now,
        updated_at: now,
        created_by: config.user.clone(),
        extra_fields,
        body: String::new(),
    }
}

/// Parse a fragment from Markdown with YAML frontmatter.
pub fn parse_fragment(content: &str) -> Result<Fragment, ParcError> {
    let (frontmatter, body) = split_frontmatter(content)?;

    // Parse YAML into a generic map, then convert to JSON values
    let yaml_value: serde_yaml_ng::Value = serde_yaml_ng::from_str(&frontmatter)?;
    let json_value: Value = serde_json::to_value(&yaml_value)?;
    let map = json_value
        .as_object()
        .ok_or_else(|| ParcError::ValidationError("frontmatter must be a YAML mapping".into()))?;

    let id = map
        .get("id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ParcError::ValidationError("missing 'id' in frontmatter".into()))?
        .to_string();

    let fragment_type = map
        .get("type")
        .and_then(|v| v.as_str())
        .ok_or_else(|| ParcError::ValidationError("missing 'type' in frontmatter".into()))?
        .to_string();

    let title = map
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();

    let tags = map
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let links = map
        .get("links")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let attachments = map
        .get("attachments")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let created_at = map
        .get("created_at")
        .and_then(|v| v.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(Utc::now);

    let updated_at = map
        .get("updated_at")
        .and_then(|v| v.as_str())
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(Utc::now);

    let created_by = map
        .get("created_by")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    // Remaining fields go into extra_fields
    let mut extra_fields = BTreeMap::new();
    for (key, value) in map {
        if !ENVELOPE_KEYS.contains(&key.as_str()) {
            extra_fields.insert(key.clone(), value.clone());
        }
    }

    Ok(Fragment {
        id,
        fragment_type,
        title,
        tags,
        links,
        attachments,
        created_at,
        updated_at,
        created_by,
        extra_fields,
        body,
    })
}

/// Serialize a fragment to Markdown with YAML frontmatter. Built via
/// `serde_yaml_ng::Mapping` rather than hand-formatted strings — escapes every
/// value so attacker-controlled titles, tags, or extra-field contents cannot
/// inject new top-level frontmatter keys on round-trip. An `extra_fields` entry
/// named like an envelope key is refused rather than written over the real key.
pub fn serialize_fragment(fragment: &Fragment) -> Result<String, ParcError> {
    use serde_yaml_ng::Value as Y;

    let mut map = serde_yaml_ng::Mapping::new();
    map.insert(Y::from("id"), Y::from(fragment.id.as_str()));
    map.insert(Y::from("type"), Y::from(fragment.fragment_type.as_str()));
    map.insert(Y::from("title"), Y::from(fragment.title.as_str()));
    map.insert(
        Y::from("tags"),
        Y::Sequence(fragment.tags.iter().map(|t| Y::from(t.as_str())).collect()),
    );
    map.insert(
        Y::from("links"),
        Y::Sequence(fragment.links.iter().map(|l| Y::from(l.as_str())).collect()),
    );
    if !fragment.attachments.is_empty() {
        map.insert(
            Y::from("attachments"),
            Y::Sequence(
                fragment
                    .attachments
                    .iter()
                    .map(|a| Y::from(a.as_str()))
                    .collect(),
            ),
        );
    }
    for (key, value) in &fragment.extra_fields {
        if ENVELOPE_KEYS.contains(&key.as_str()) {
            return Err(reserved_field(key));
        }
        map.insert(Y::from(key.as_str()), json_to_yaml(value));
    }
    map.insert(
        Y::from("created_at"),
        Y::from(
            fragment
                .created_at
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                .as_str(),
        ),
    );
    map.insert(
        Y::from("updated_at"),
        Y::from(
            fragment
                .updated_at
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
                .as_str(),
        ),
    );
    if let Some(ref by) = fragment.created_by {
        map.insert(Y::from("created_by"), Y::from(by.as_str()));
    }

    let yaml = serde_yaml_ng::to_string(&Y::Mapping(map))?;

    let mut out = String::with_capacity(yaml.len() + fragment.body.len() + 16);
    out.push_str("---\n");
    out.push_str(&yaml);
    // serde_yaml_ng's Mapping output already ends with '\n'; the doc end marker
    // sits on its own line.
    out.push_str("---\n");
    if !fragment.body.is_empty() {
        let body = fragment.body.trim_start_matches(['\r', '\n']);
        out.push('\n');
        out.push_str(body);
    }
    Ok(out)
}

fn reserved_field(key: &str) -> ParcError {
    ParcError::ValidationError(format!(
        "'{key}' is part of every fragment's frontmatter and can't be a type field"
    ))
}

/// Convert a `serde_json::Value` (used for type-specific extra fields) into a
/// `serde_yaml_ng::Value` so it can be embedded in the frontmatter mapping.
fn json_to_yaml(value: &Value) -> serde_yaml_ng::Value {
    use serde_yaml_ng::Value as Y;
    match value {
        Value::Null => Y::Null,
        Value::Bool(b) => Y::Bool(*b),
        Value::Number(n) => {
            // serde_yaml_ng accepts numbers via its From<i64>/From<f64>/etc.
            if let Some(i) = n.as_i64() {
                Y::from(i)
            } else if let Some(u) = n.as_u64() {
                Y::from(u)
            } else if let Some(f) = n.as_f64() {
                Y::from(f)
            } else {
                Y::from(n.to_string())
            }
        }
        Value::String(s) => Y::from(s.as_str()),
        Value::Array(arr) => Y::Sequence(arr.iter().map(json_to_yaml).collect()),
        Value::Object(obj) => {
            let mut m = serde_yaml_ng::Mapping::new();
            for (k, v) in obj {
                m.insert(Y::from(k.as_str()), json_to_yaml(v));
            }
            Y::Mapping(m)
        }
    }
}

/// Splits `content` into its frontmatter and body. The frontmatter runs from a
/// first line of `---` to the next line of `---` (either may end in `\r\n` or
/// trailing spaces, but `----` or `---x` is not one), and the body is what
/// follows that line. A byte-order mark or blank lines before the first line
/// are skipped.
fn split_frontmatter(content: &str) -> Result<(String, String), ParcError> {
    let content = content.trim_start_matches('\u{feff}').trim_start();
    let is_fence = |line: &str| line.trim_end() == "---";
    let mut lines = content.split_inclusive('\n');
    let first = lines.next().unwrap_or_default();
    if !is_fence(first) {
        return Err(ParcError::ValidationError(
            "fragment must start with YAML frontmatter (---)".into(),
        ));
    }
    let mut offset = first.len();
    for line in lines {
        if is_fence(line) {
            let frontmatter = content[first.len()..offset].to_string();
            let body = content[offset + line.len()..].to_string();
            return Ok((frontmatter, body));
        }
        offset += line.len();
    }
    Err(ParcError::ValidationError(
        "no closing --- for frontmatter".into(),
    ))
}

// --- CRUD operations ---

/// Parse the contents of `fragments/<file_stem>.md`. Beyond [`parse_fragment`],
/// the file must be UTF-8 and its frontmatter `id` must match its name: a copy
/// such as `<id>.sync-conflict-….md` carries the original's ID and would
/// otherwise shadow the original.
pub fn parse_fragment_file(file_stem: &str, bytes: &[u8]) -> Result<Fragment, ParcError> {
    let content = std::str::from_utf8(bytes)
        .map_err(|_| ParcError::ParseError("the file is not UTF-8 text".into()))?;
    let fragment = parse_fragment(content)?;
    if fragment.id != file_stem {
        return Err(ParcError::ValidationError(format!(
            "its frontmatter id ({}) does not match the file name",
            fragment.id
        )));
    }
    Ok(fragment)
}

/// Write a new fragment to disk. Returns the fragment ID.
pub fn create_fragment(vault: &Path, fragment: &Fragment) -> Result<String, ParcError> {
    validate_id(&fragment.id)?;
    let content = serialize_fragment(fragment)?;
    let path = secure_fs::real_dir(vault, &["fragments"])?.join(format!("{}.md", fragment.id));
    secure_fs::write_private_new(&path, content)?;
    Ok(fragment.id.clone())
}

/// Read a fragment by full ID or unique prefix.
pub fn read_fragment(vault: &Path, id_or_prefix: &str) -> Result<Fragment, ParcError> {
    let (id, bytes) = read_fragment_bytes(vault, id_or_prefix)?;
    parse_fragment_file(&id, &bytes)
}

/// Parse and fingerprint one file snapshot, even if another client replaces it mid-read.
pub fn read_with_revision(
    vault: &Path,
    id_or_prefix: &str,
) -> Result<(Fragment, String), ParcError> {
    let (id, bytes) = read_fragment_bytes(vault, id_or_prefix)?;
    Ok((parse_fragment_file(&id, &bytes)?, content_revision(&bytes)))
}

fn read_fragment_bytes(vault: &Path, id_or_prefix: &str) -> Result<(String, Vec<u8>), ParcError> {
    let id = resolve_id(vault, id_or_prefix)?;
    let path = secure_fs::real_dir(vault, &["fragments"])?.join(format!("{id}.md"));
    Ok((id, secure_fs::read_regular(path)?))
}

/// Overwrite a fragment file. Saves a history snapshot before overwriting
/// if history is enabled in config.
pub fn write_fragment(vault: &Path, fragment: &Fragment) -> Result<(), ParcError> {
    validate_id(&fragment.id)?;

    // Save history snapshot of the current version before overwriting
    let config = crate::config::load_config(vault)?;
    if config.history_enabled {
        crate::history::save_snapshot(vault, &fragment.id)?;
    }

    let content = serialize_fragment(fragment)?;
    let path = secure_fs::real_dir(vault, &["fragments"])?.join(format!("{}.md", fragment.id));
    secure_fs::write_private_atomic(&path, content)?;
    Ok(())
}

/// Sets schema field `name` on `fragment` from a client's `value`, as the
/// CLI's `set` and the server's `fields` give it: a string for text, choice
/// and date fields (a date as `--due` takes it: `YYYY-MM-DD` or a shorthand
/// such as `tomorrow`), a list of strings for list fields, and null to remove
/// the field, which a required one refuses. A type without a schema takes any
/// string or list of strings. The fragment is validated when it is saved.
pub fn apply_field(
    fragment: &mut Fragment,
    schema: Option<&Schema>,
    name: &str,
    value: Value,
) -> Result<(), ParcError> {
    if ENVELOPE_KEYS.contains(&name) {
        return Err(reserved_field(name));
    }
    let def =
        match schema {
            Some(schema) => Some(schema.fields.iter().find(|f| f.name == name).ok_or_else(
                || {
                    ParcError::ValidationError(format!(
                        "unknown field '{}' for type '{}'",
                        name, fragment.fragment_type
                    ))
                },
            )?),
            None => None,
        };
    let value = match (value, def.map(|d| &d.field_type)) {
        (Value::Null, _) if def.is_some_and(|d| d.required) => {
            return Err(ParcError::ValidationError(format!(
                "field '{name}' is required"
            )))
        }
        (Value::Null, _) => {
            fragment.extra_fields.remove(name);
            return Ok(());
        }
        (Value::String(s), Some(FieldType::Date)) => {
            Value::String(crate::date::resolve_due_date(&s)?)
        }
        (Value::Array(items), Some(FieldType::ListOfStrings) | None)
            if items.iter().all(Value::is_string) =>
        {
            Value::Array(items)
        }
        (Value::String(s), Some(FieldType::String | FieldType::Enum(_)) | None) => Value::String(s),
        (_, kind) => {
            return Err(ParcError::ValidationError(format!(
                "field '{name}' expects {}",
                match kind {
                    Some(FieldType::ListOfStrings) => "a list of strings",
                    Some(_) => "a string",
                    None => "a string or a list of strings",
                }
            )))
        }
    };
    fragment.extra_fields.insert(name.to_string(), value);
    Ok(())
}

/// Rewrite a fragment as another schema type while preserving its content:
/// sets the type, applies `overrides`, fills in schema defaults for missing
/// fields, and validates the result. Does not touch disk; save the result with
/// [`crate::ops::Writer::update`].
pub fn apply_promotion(
    fragment: &mut Fragment,
    schema: &Schema,
    overrides: BTreeMap<String, Value>,
) -> Result<(), ParcError> {
    fragment.fragment_type = schema.name.clone();

    for (key, value) in overrides {
        fragment.extra_fields.insert(key, value);
    }

    for field in &schema.fields {
        if !fragment.extra_fields.contains_key(&field.name) {
            if let Some(default) = &field.default {
                fragment
                    .extra_fields
                    .insert(field.name.clone(), Value::String(default.clone()));
            }
        }
    }

    validate_fragment(fragment, schema)
}

/// Soft-delete: move fragment file to trash/.
pub fn delete_fragment(vault: &Path, id_or_prefix: &str) -> Result<String, ParcError> {
    let full_id = resolve_id(vault, id_or_prefix)?;
    let src = secure_fs::real_dir(vault, &["fragments"])?.join(format!("{}.md", full_id));
    let dst = secure_fs::real_dir(vault, &["trash"])?.join(format!("{}.md", full_id));
    secure_fs::rename_private_file(&src, &dst)?;
    Ok(full_id)
}

/// The fragments in the trash, most recently changed first. Only files named
/// by a valid ID whose frontmatter names them too (the ID a restore takes),
/// and never through a symlink; others are skipped.
pub fn list_trash(vault: &Path) -> Result<Vec<Fragment>, ParcError> {
    let trash = secure_fs::real_dir(vault, &["trash"])?;
    if !trash.is_dir() {
        return Ok(Vec::new());
    }
    let mut fragments = Vec::new();
    for entry in std::fs::read_dir(&trash)? {
        let path = entry?.path();
        if path.extension().is_none_or(|e| e != "md") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if validate_id(stem).is_err() {
            continue;
        }
        if let Ok(bytes) = secure_fs::read_regular(&path) {
            if let Ok(fragment) = parse_fragment_file(stem, &bytes) {
                fragments.push(fragment);
            }
        }
    }
    fragments.sort_by_key(|f| std::cmp::Reverse(f.updated_at));
    Ok(fragments)
}

/// A fingerprint of a fragment file's exact bytes. It changes with every save, even two
/// within the same second (which `updated_at`, kept to whole seconds, cannot tell apart),
/// so a client can name the version it read and have a stale write refused.
pub fn revision(vault: &Path, id_or_prefix: &str) -> Result<String, ParcError> {
    let (_, bytes) = read_fragment_bytes(vault, id_or_prefix)?;
    Ok(content_revision(&bytes))
}

/// Revision of the canonical bytes a Writer writes for this fragment. Do not
/// use for a file read from disk: an external editor can format it differently.
pub fn serialized_revision(fragment: &Fragment) -> Result<String, ParcError> {
    Ok(content_revision(serialize_fragment(fragment)?.as_bytes()))
}

/// The revision of a fragment file's bytes, as [`revision`] reports it.
pub fn content_revision(bytes: &[u8]) -> String {
    // FNV-1a: stable across builds and platforms, unlike std's hasher. Not a security boundary.
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3)
    });
    format!("{:016x}", hash)
}

/// The IDs of the fragments in the vault: the `.md` files in `fragments/` named
/// by a valid ID, sorted. A copy such as `<id>.sync-conflict-….md` is left out,
/// so it can't make its original's ID ambiguous.
pub fn list_fragment_ids(vault: &Path) -> Result<Vec<String>, ParcError> {
    let mut ids = list_fragment_file_stems(vault)?;
    ids.retain(|stem| validate_id(stem).is_ok());
    Ok(ids)
}

/// The name (without `.md`) of every `.md` file in `fragments/`, sorted,
/// including names that aren't fragment IDs. `parc doctor` reports those.
pub fn list_fragment_file_stems(vault: &Path) -> Result<Vec<String>, ParcError> {
    let fragments_dir = secure_fs::real_dir(vault, &["fragments"])?;
    if !fragments_dir.is_dir() {
        return Ok(Vec::new());
    }

    let mut ids = Vec::new();
    for entry in std::fs::read_dir(&fragments_dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_file() && path.extension().is_some_and(|e| e == "md") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                ids.push(stem.to_string());
            }
        }
    }
    ids.sort();
    Ok(ids)
}

/// Every fragment in `fragments/` that can be read, in ID order. Files that
/// can't be read or parsed are skipped; `parc doctor` reports them.
pub fn read_all(vault: &Path) -> Result<Vec<Fragment>, ParcError> {
    let mut fragments = Vec::new();
    for id in list_fragment_ids(vault)? {
        let path = secure_fs::real_dir(vault, &["fragments"])?.join(format!("{}.md", id));
        if let Ok(bytes) = secure_fs::read_regular(&path) {
            if let Ok(fragment) = parse_fragment_file(&id, &bytes) {
                fragments.push(fragment);
            }
        }
    }
    Ok(fragments)
}

/// Refuses an empty ID prefix, which every ID starts with: in a vault of one
/// fragment it would name that fragment, and a delete would delete it.
pub fn check_id_prefix(prefix: &str) -> Result<(), ParcError> {
    if prefix.trim().is_empty() {
        return Err(ParcError::ValidationError(
            "an ID (or the start of one) is needed".into(),
        ));
    }
    Ok(())
}

/// Resolve an ID prefix to a full ID. A full ID whose file exists resolves
/// without listing the folder.
pub fn resolve_id(vault: &Path, prefix: &str) -> Result<String, ParcError> {
    check_id_prefix(prefix)?;
    let upper_prefix = prefix.to_uppercase();
    if validate_id(&upper_prefix).is_ok() {
        let path = secure_fs::real_dir(vault, &["fragments"])?.join(format!("{upper_prefix}.md"));
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            return Ok(upper_prefix);
        }
    }
    let ids = list_fragment_ids(vault)?;
    let matches: Vec<&String> = ids
        .iter()
        .filter(|id| id.starts_with(&upper_prefix))
        .collect();

    match matches.len() {
        0 => Err(ParcError::FragmentNotFound(prefix.to_string())),
        1 => Ok(matches[0].clone()),
        n => Err(ParcError::AmbiguousId(prefix.to_string(), n)),
    }
}

/// Validate a fragment against its schema.
pub fn validate_fragment(fragment: &Fragment, schema: &Schema) -> Result<(), ParcError> {
    if let Some(key) = fragment
        .extra_fields
        .keys()
        .find(|key| ENVELOPE_KEYS.contains(&key.as_str()))
    {
        return Err(reserved_field(key));
    }
    for field in &schema.fields {
        let value = fragment.extra_fields.get(&field.name);

        if field.required && value.is_none() {
            // Check if there's a default — if so, it's fine
            if field.default.is_none() {
                return Err(ParcError::ValidationError(format!(
                    "required field '{}' is missing",
                    field.name
                )));
            }
        }

        if let Some(val) = value {
            match &field.field_type {
                FieldType::Enum(values) => {
                    if let Some(s) = val.as_str() {
                        if !values.contains(&s.to_string()) {
                            return Err(ParcError::ValidationError(format!(
                                "invalid value '{}' for field '{}': allowed values are {:?}",
                                s, field.name, values
                            )));
                        }
                    }
                }
                FieldType::Date => {
                    if let Some(s) = val.as_str() {
                        // Accept YYYY-MM-DD format
                        if crate::date::parse_ymd(s).is_none() {
                            return Err(ParcError::ValidationError(format!(
                                "invalid date '{}' for field '{}': expected YYYY-MM-DD",
                                s, field.name
                            )));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Validate a fragment against its vault schema when the schema exists.
/// Unknown custom types are accepted, matching the editor path's behavior.
pub fn validate_fragment_in_vault(vault: &Path, fragment: &Fragment) -> Result<(), ParcError> {
    let schemas = crate::schema::load_schemas(vault)?;
    if let Some(schema) = schemas.resolve(&fragment.fragment_type) {
        validate_fragment(fragment, schema)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_fragment() -> Fragment {
        let mut extra = BTreeMap::new();
        extra.insert("status".to_string(), Value::String("open".to_string()));
        extra.insert("priority".to_string(), Value::String("high".to_string()));

        Fragment {
            id: "01JQ7V3XKP5GQZ2N8R6T1WBMVH".to_string(),
            fragment_type: "todo".to_string(),
            title: "Test task".to_string(),
            tags: vec!["backend".to_string(), "search".to_string()],
            links: vec!["01JQ7V4Y".to_string()],
            attachments: Vec::new(),
            created_at: DateTime::parse_from_rfc3339("2026-02-21T10:30:00Z")
                .unwrap()
                .with_timezone(&Utc),
            updated_at: DateTime::parse_from_rfc3339("2026-02-21T10:30:00Z")
                .unwrap()
                .with_timezone(&Utc),
            created_by: Some("alice".to_string()),
            extra_fields: extra,
            body: "Body content with #inline-tag.\n".to_string(),
        }
    }

    #[test]
    fn test_validate_id() {
        assert!(validate_id("01JQ7V3XKP5GQZ2N8R6T1WBMVH").is_ok());
        assert!(validate_id("../../../etc/passwd").is_err());
        assert!(validate_id("../config").is_err());
        assert!(validate_id("").is_err());
        assert!(validate_id("01JQ7V3XKP5GQZ2N8R6T1WBMV").is_err()); // 25 chars
        assert!(validate_id("01JQ7V3XKP5GQZ2N8R6T1WBMV/").is_err()); // slash
        assert!(validate_id("01JQ7V3XKP5GQZ2N8R6T1WBMVHX").is_err()); // 27 chars
    }

    #[test]
    fn test_create_fragment_rejects_bad_id() {
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = tmp.path().join(".parc");
        crate::vault::init_vault(&vault).unwrap();

        let mut frag = make_test_fragment();
        frag.id = "../../../tmp/pwned".to_string();
        let result = create_fragment(&vault, &frag);
        assert!(matches!(result, Err(ParcError::ValidationError(_))));
        assert!(!tmp.path().join("tmp/pwned.md").exists());
    }

    #[test]
    fn test_serialize_resists_yaml_injection() {
        // A title carrying a newline + fake-key payload must NOT round-trip
        // as a new top-level frontmatter key. The YAML emitter has to quote
        // or block-scalar-encode the value.
        let mut frag = make_test_fragment();
        frag.title = "ok\ncreated_by: attacker".to_string();
        frag.extra_fields.insert(
            "status".to_string(),
            Value::String("open\nadmin: true".to_string()),
        );

        let serialized = serialize_fragment(&frag).unwrap();
        let parsed = parse_fragment(&serialized).unwrap();

        // Values come back intact; injected keys do NOT appear at top level.
        assert_eq!(parsed.title, "ok\ncreated_by: attacker");
        assert_eq!(parsed.created_by.as_deref(), Some("alice")); // unchanged
        assert_eq!(
            parsed.extra_fields.get("status"),
            Some(&Value::String("open\nadmin: true".to_string()))
        );
        assert!(!parsed.extra_fields.contains_key("admin"));
    }

    #[test]
    fn an_extra_field_cannot_overwrite_the_envelope() {
        let mut frag = make_test_fragment();
        frag.extra_fields.insert(
            "id".to_string(),
            Value::String("01AAAAAAAAAAAAAAAAAAAAAAAA".into()),
        );
        assert!(matches!(
            serialize_fragment(&frag),
            Err(ParcError::ValidationError(_))
        ));
        let schema = crate::schema::parse_schema("name: note\nfields: []\n").unwrap();
        assert!(validate_fragment(&frag, &schema).is_err());
    }

    #[test]
    fn frontmatter_fences_are_whole_lines() {
        let (fm, body) = split_frontmatter("---\nid: x\n---\n\nBody\n").unwrap();
        assert_eq!((fm.as_str(), body.as_str()), ("id: x\n", "\nBody\n"));
        // A value line starting with --- doesn't close the frontmatter.
        let (fm, body) = split_frontmatter("---\nnote: a\n----\nb: c\n---\nBody").unwrap();
        assert_eq!(
            (fm.as_str(), body.as_str()),
            ("note: a\n----\nb: c\n", "Body")
        );
        assert!(split_frontmatter("----\nid: x\n---\n").is_err());
        assert!(split_frontmatter("---x\nid: x\n---\n").is_err());
        // Empty frontmatter splits (parsing then reports the missing id).
        assert_eq!(
            split_frontmatter("---\n---\nBody").unwrap(),
            (String::new(), "Body".into())
        );
        assert_eq!(
            split_frontmatter("\u{feff}---\n---\n").unwrap(),
            (String::new(), String::new())
        );
    }

    #[test]
    fn a_crlf_file_round_trips_without_gaining_lines() {
        let frag = make_test_fragment();
        let crlf = serialize_fragment(&frag).unwrap().replace('\n', "\r\n");
        let once = serialize_fragment(&parse_fragment(&crlf).unwrap()).unwrap();
        let twice = serialize_fragment(&parse_fragment(&once).unwrap()).unwrap();
        assert_eq!(once, twice);
        assert_eq!(
            parse_fragment(&once).unwrap().body.trim_start(),
            frag.body.trim_start().replace('\n', "\r\n")
        );
    }

    #[test]
    fn a_sync_conflict_copy_does_not_make_its_id_ambiguous() {
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = tmp.path().join(".parc");
        crate::vault::init_vault(&vault).unwrap();
        let frag = make_test_fragment();
        create_fragment(&vault, &frag).unwrap();
        let fragments = vault.join("fragments");
        std::fs::copy(
            fragments.join(format!("{}.md", frag.id)),
            fragments.join(format!("{}.sync-conflict-20261128-1.md", frag.id)),
        )
        .unwrap();

        assert_eq!(list_fragment_ids(&vault).unwrap(), vec![frag.id.clone()]);
        assert_eq!(list_fragment_file_stems(&vault).unwrap().len(), 2);
        assert_eq!(resolve_id(&vault, &frag.id).unwrap(), frag.id);
        assert_eq!(resolve_id(&vault, &frag.id[..10]).unwrap(), frag.id);
        assert_eq!(
            resolve_id(&vault, &frag.id.to_lowercase()).unwrap(),
            frag.id
        );
    }

    #[test]
    fn test_round_trip() {
        let fragment = make_test_fragment();
        let serialized = serialize_fragment(&fragment).unwrap();
        let parsed = parse_fragment(&serialized).unwrap();

        assert_eq!(parsed.id, fragment.id);
        assert_eq!(parsed.fragment_type, fragment.fragment_type);
        assert_eq!(parsed.title, fragment.title);
        assert_eq!(parsed.tags, fragment.tags);
        assert_eq!(parsed.links, fragment.links);
        assert_eq!(parsed.created_by, fragment.created_by);
        assert_eq!(parsed.extra_fields, fragment.extra_fields);
        assert_eq!(parsed.body.trim(), fragment.body.trim());
    }

    #[test]
    fn test_crud() {
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = tmp.path().join(".parc");
        crate::vault::init_vault(&vault).unwrap();

        let fragment = make_test_fragment();
        create_fragment(&vault, &fragment).unwrap();

        // Read by full ID
        let read = read_fragment(&vault, &fragment.id).unwrap();
        assert_eq!(read.title, "Test task");

        // Read by prefix
        let read_prefix = read_fragment(&vault, "01JQ7V3X").unwrap();
        assert_eq!(read_prefix.id, fragment.id);

        // Delete
        delete_fragment(&vault, "01JQ7V3X").unwrap();
        assert!(read_fragment(&vault, &fragment.id).is_err());
        assert!(vault
            .join("trash")
            .join(format!("{}.md", fragment.id))
            .exists());
    }

    #[test]
    fn test_validate_enum() {
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = tmp.path().join(".parc");
        crate::vault::init_vault(&vault).unwrap();
        let schema = crate::schema::load_schemas(&vault).unwrap();
        let todo_schema = schema.resolve("todo").unwrap();

        let mut fragment = make_test_fragment();
        assert!(validate_fragment(&fragment, todo_schema).is_ok());

        fragment
            .extra_fields
            .insert("status".to_string(), Value::String("invalid".to_string()));
        assert!(validate_fragment(&fragment, todo_schema).is_err());
    }

    #[test]
    fn test_apply_promotion_preserves_content_and_applies_defaults() {
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = tmp.path().join(".parc");
        crate::vault::init_vault(&vault).unwrap();
        let config = crate::config::load_config(&vault).unwrap();
        let schemas = crate::schema::load_schemas(&vault).unwrap();
        let note_schema = schemas.resolve("note").unwrap();
        let todo_schema = schemas.resolve("todo").unwrap();

        let mut fragment = new_fragment("note", "Capture", note_schema, &config);
        fragment.tags = vec!["backend".to_string()];
        fragment.links = vec!["01JQ7V3XKP5GQZ2N8R6T1WBMVH".to_string()];
        fragment.body = "Look into connection pooling".to_string();

        let mut overrides = BTreeMap::new();
        overrides.insert("priority".to_string(), Value::String("high".to_string()));

        apply_promotion(&mut fragment, todo_schema, overrides).unwrap();

        assert_eq!(fragment.fragment_type, "todo");
        assert_eq!(fragment.title, "Capture");
        assert_eq!(fragment.tags, vec!["backend"]);
        assert_eq!(fragment.links, vec!["01JQ7V3XKP5GQZ2N8R6T1WBMVH"]);
        assert_eq!(fragment.body.trim(), "Look into connection pooling");
        assert_eq!(
            fragment.extra_fields.get("status"),
            Some(&Value::String("open".to_string()))
        );
        assert_eq!(
            fragment.extra_fields.get("priority"),
            Some(&Value::String("high".to_string()))
        );
    }

    #[test]
    fn test_apply_promotion_rejects_invalid_override() {
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = tmp.path().join(".parc");
        crate::vault::init_vault(&vault).unwrap();
        let config = crate::config::load_config(&vault).unwrap();
        let schemas = crate::schema::load_schemas(&vault).unwrap();

        let mut fragment =
            new_fragment("note", "Capture", schemas.resolve("note").unwrap(), &config);
        let mut overrides = BTreeMap::new();
        overrides.insert(
            "priority".to_string(),
            Value::String("urgent!!".to_string()),
        );

        assert!(
            apply_promotion(&mut fragment, schemas.resolve("todo").unwrap(), overrides).is_err()
        );
    }
}
