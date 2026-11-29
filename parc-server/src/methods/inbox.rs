use std::path::Path;

use crate::jsonrpc::RpcError;
use crate::methods::write;
use crate::router::map_parc_error;
use parc_core::{inbox, index, vault as vault_mod};
use serde_json::{json, Value};

pub fn sweep(vault: &Path, _params: Value) -> Result<Value, RpcError> {
    let mut writer = write::writer(vault);
    let report = inbox::sweep_deferred(&mut writer).map_err(map_parc_error)?;
    let mut result = json!(report);
    result["inbox_path"] = json!(vault_mod::inbox_dir(vault));
    Ok(write::with_warnings(result, &mut writer))
}

/// One index sync and one ordered query per vault, not one sync per source.
pub fn attachments(vault: &Path) -> Result<Value, RpcError> {
    let conn = index::open_index(vault).map_err(map_parc_error)?;
    let grouped = inbox::source_attachments(&conn).map_err(map_parc_error)?;
    Ok(json!(grouped))
}
