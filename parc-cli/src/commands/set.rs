use std::path::Path;

use anyhow::Result;
use parc_core::display::short_id;
use parc_core::fragment::read_fragment;
use parc_core::schema::{load_schemas, FieldType};
use serde_json::Value;

use crate::hooks::{cli_writer, report_warnings};

pub fn run(vault: &Path, id: &str, field: &str, value: &str, json: bool) -> Result<()> {
    let id_len = parc_core::config::load_config(vault)?.id_display_length;
    let schemas = load_schemas(vault)?;
    let mut fragment = read_fragment(vault, id)?;

    // Set the field
    match field {
        "title" => {
            fragment.title = value.to_string();
        }
        "type" => {
            fragment.fragment_type = value.to_string();
        }
        _ => {
            let schema = schemas.resolve(&fragment.fragment_type);
            if let Some(s) = schema {
                if !s.fields.iter().any(|f| f.name == field) {
                    return Err(parc_core::ParcError::ValidationError(format!(
                        "unknown field '{}' for type '{}'. Known fields: title, type, {}",
                        field,
                        fragment.fragment_type,
                        s.fields
                            .iter()
                            .map(|f| f.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ))
                    .into());
                }
            }
            let list = schema
                .and_then(|s| s.fields.iter().find(|f| f.name == field))
                .is_some_and(|f| f.field_type == FieldType::ListOfStrings);
            // From the command line: "" removes the field; a list is comma-separated.
            let given = if value.is_empty() {
                Value::Null
            } else if list {
                Value::Array(
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|item| !item.is_empty())
                        .map(|item| Value::String(item.to_string()))
                        .collect(),
                )
            } else {
                Value::String(value.to_string())
            };
            parc_core::fragment::apply_field(&mut fragment, schema, field, given)?;
        }
    }

    let mut writer = cli_writer(vault);
    let fragment = writer.update(fragment)?;
    report_warnings(&mut writer);

    if json {
        let json_val = serde_json::json!({
            "id": fragment.id,
            "field": field,
            "value": value,
            "updated": true,
        });
        println!("{}", serde_json::to_string_pretty(&json_val)?);
    } else {
        println!(
            "Updated {} field '{}' to '{}'",
            short_id(&fragment.id, id_len),
            field,
            value
        );
    }
    Ok(())
}
