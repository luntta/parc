use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::BTreeMap;

use crate::error::ParcError;
use crate::fragment::{self, Fragment};
use crate::ops::Writer;

#[derive(Debug, Clone)]
pub enum ImportStatus {
    Created,
    Skipped(String),
    Error(String),
}

#[derive(Debug, Clone)]
pub struct ImportResult {
    pub id: String,
    pub title: String,
    pub status: ImportStatus,
}

/// Import fragments from a JSON string. Returns results for each entry.
/// Each is created through `writer`, as any new fragment is: validated, its
/// type turned on, hooks run, indexed. If `dry_run` is true, entries are
/// validated as they would be but nothing is written and no hook runs.
pub fn import_json(
    writer: &mut Writer,
    json_str: &str,
    dry_run: bool,
) -> Result<Vec<ImportResult>, ParcError> {
    let entries: Vec<Value> =
        serde_json::from_str(json_str).map_err(|e| ParcError::ParseError(e.to_string()))?;

    let vault = writer.vault().to_path_buf();
    let existing_ids = fragment::list_fragment_ids(&vault)?;
    let types = crate::config::load_config(&vault)?.types;
    let mut results = Vec::new();

    for entry in &entries {
        let obj = match entry.as_object() {
            Some(o) => o,
            None => {
                results.push(ImportResult {
                    id: String::new(),
                    title: String::new(),
                    status: ImportStatus::Error("entry is not an object".into()),
                });
                continue;
            }
        };

        let title = obj
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let fragment_type = match obj.get("type").and_then(|v| v.as_str()) {
            Some(t) => t.to_string(),
            None => {
                results.push(ImportResult {
                    id: String::new(),
                    title,
                    status: ImportStatus::Error("missing 'type' field".into()),
                });
                continue;
            }
        };

        // Use the original id only if it's a valid ULID and not already taken;
        // otherwise mint a fresh one. Prevents path-traversal via crafted ids.
        let original_id = obj.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let id = if original_id.is_empty()
            || existing_ids.contains(&original_id.to_string())
            || fragment::validate_id(original_id).is_err()
        {
            fragment::new_id()
        } else {
            original_id.to_string()
        };

        let tags: Vec<String> = obj
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        let links: Vec<String> = obj
            .get("links")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        let attachments: Vec<String> = obj
            .get("attachments")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        let created_at = obj
            .get("created_at")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(Utc::now);

        let updated_at = obj
            .get("updated_at")
            .and_then(|v| v.as_str())
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.with_timezone(&Utc))
            .unwrap_or_else(Utc::now);

        let created_by = obj
            .get("created_by")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());

        let body = obj
            .get("body")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        let extra_fields: BTreeMap<String, Value> = obj
            .get("extra_fields")
            .and_then(|v| v.as_object())
            .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
            .unwrap_or_default();

        let frag = Fragment {
            id: id.clone(),
            fragment_type,
            title: title.clone(),
            tags,
            links,
            attachments,
            created_at,
            updated_at,
            created_by,
            extra_fields,
            body,
        };

        let outcome = if dry_run {
            types
                .check_enabled(&frag.fragment_type)
                .and_then(|()| fragment::validate_fragment_in_vault(&vault, &frag))
        } else {
            writer.create(frag).map(|_| ())
        };
        results.push(ImportResult {
            id,
            title,
            status: match outcome {
                Ok(()) => ImportStatus::Created,
                Err(e) => ImportStatus::Error(e.to_string()),
            },
        });
    }

    Ok(results)
}
