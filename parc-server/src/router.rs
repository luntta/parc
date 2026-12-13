use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::background::VaultWorkers;
use crate::jsonrpc::RpcError;
use crate::methods;

/// Methods that only read, which may run side by side. Every other method
/// takes the router's write lock, so a check and the write it guards (an
/// `expected_revision`, a settings merge) can't interleave with another
/// request's: a method that isn't listed here is treated as a write.
const READ_METHODS: &[&str] = &[
    "fragment.get",
    "fragment.export_html",
    "fragment.list",
    "fragment.search",
    "fragment.grep",
    "fragment.backlinks",
    "fragment.link_context",
    "recall.context",
    "meaning.status",
    "fragment.attachments",
    "attachment.list",
    "attachment.locate",
    // Extracting text writes only caches (a sidecar, index rows) that two
    // requests make alike, and can take a while: it doesn't block writes.
    "attachment.text",
    "inbox.attachments",
    "trash.list",
    "vault.info",
    "vault.links",
    "vault.doctor",
    "vault.background",
    "schema.list",
    "schema.get",
    "schema.builtin",
    "schema.usage",
    "settings.get",
    "tags.list",
    "history.list",
    "history.get",
];

pub struct Router {
    pub vault_path: PathBuf,
    /// Held by every write; see [`READ_METHODS`].
    writes: std::sync::Mutex<()>,
    /// Meaning vectors and attachment text kept up to date, in a long-running server.
    workers: Option<VaultWorkers>,
}

impl Router {
    pub fn new(vault_path: PathBuf) -> Self {
        Router {
            vault_path,
            writes: std::sync::Mutex::new(()),
            workers: None,
        }
    }

    /// A router for a long-running server, which also keeps the vault's
    /// meaning vectors and attachment text up to date in the background.
    pub fn with_meaning(vault_path: PathBuf) -> Self {
        Router {
            workers: Some(VaultWorkers::spawn(&vault_path)),
            writes: std::sync::Mutex::new(()),
            vault_path,
        }
    }

    pub fn dispatch(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let result = if READ_METHODS.contains(&method) {
            self.route(method, params)
        } else {
            // A write that panicked leaves nothing half-held: the lock guards no data.
            let _write = self.writes.lock().unwrap_or_else(|e| e.into_inner());
            self.route(method, params)
        };
        if let Some(workers) = &self.workers {
            workers.nudge();
        }
        result
    }

    fn route(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let vault = &self.vault_path;

        match method {
            // Fragment methods
            "fragment.create" => methods::fragment::create(vault, params),
            "fragment.export_html" => methods::fragment::export_html(vault, params),
            "fragment.get" => methods::fragment::get(vault, params),
            "fragment.update" => methods::fragment::update(vault, params),
            "fragment.promote" => methods::fragment::promote(vault, params),
            "fragment.delete" => methods::fragment::delete(vault, params),
            "fragment.archive" => methods::fragment::archive(vault, params),
            "trash.list" => methods::trash::list(vault, params),
            "trash.restore" => methods::trash::restore(vault, params),
            "trash.purge" => methods::trash::purge(vault, params),
            "fragment.list" => methods::fragment::list(vault, params),
            "fragment.search" => methods::fragment::search(vault, params),
            "fragment.grep" => methods::fragment::grep(vault, params),

            // Link methods
            "fragment.link" => methods::link::link(vault, params),
            "fragment.unlink" => methods::link::unlink(vault, params),
            "fragment.link_context" => methods::link::context(vault, params),
            "fragment.backlinks" => methods::link::backlinks(vault, params),

            // Recall: related fragments for a fragment or a draft
            "recall.context" => methods::recall::context(vault, params),
            "meaning.status" => methods::meaning::status(vault, params),

            // Attachment methods
            "fragment.attach" => methods::attachment::attach(vault, params),
            "fragment.detach" => methods::attachment::detach(vault, params),
            "fragment.attachments" | "attachment.list" => {
                methods::attachment::attachments(vault, params)
            }
            "attachment.move" => methods::attachment::move_attachment(vault, params),
            "attachment.text" => methods::attachment::text(vault, params),
            "attachment.locate" => methods::attachment::locate(vault, params),

            // Inbox
            "inbox.sweep" => methods::inbox::sweep(vault, params),
            "inbox.attachments" => methods::inbox::attachments(vault),

            // Vault methods
            "vault.info" => methods::vault::info(vault, params),
            "vault.links" => methods::vault::links(vault, params),
            "vault.reindex" => methods::vault::reindex(vault, params),
            "vault.doctor" => methods::vault::doctor(vault, params),
            "vault.background" => methods::vault::background(vault, params),

            // Schema methods
            "schema.list" => methods::schema::list(vault, params),
            "schema.get" => methods::schema::get(vault, params),
            "schema.builtin" => methods::schema::builtin(vault, params),
            "schema.usage" => methods::schema::usage(vault, params),
            "schema.save" => methods::schema::save(vault, params),
            "schema.delete" => methods::schema::delete(vault, params),

            // Vault settings (config.yml)
            "settings.get" => methods::settings::get(vault, params),
            "settings.update" => methods::settings::update(vault, params),

            // Tags
            "tags.list" => methods::tags::list(vault, params),

            // History
            "history.list" => methods::history::list(vault, params),
            "history.get" => methods::history::get(vault, params),
            "history.restore" => methods::history::restore(vault, params),

            _ => Err(RpcError::method_not_found(method)),
        }
    }
}

pub fn extract_params<T: DeserializeOwned>(params: Value) -> Result<T, RpcError> {
    serde_json::from_value(params).map_err(|e| RpcError::invalid_params(&e.to_string()))
}

pub fn map_parc_error(e: parc_core::ParcError) -> RpcError {
    use parc_core::ParcError;
    match e {
        // The request was well formed but asked for what can't be done: a
        // value the schema refuses, an unknown type, a pre-hook veto, a
        // fragment that doesn't exist, an ID prefix that names several, a
        // query that doesn't parse. The client can correct these.
        ParcError::RevisionConflict {
            updated_at,
            revision,
        } => RpcError::conflict(&updated_at, &revision),
        ParcError::ValidationError(_)
        | ParcError::SchemaNotFound(_)
        | ParcError::FragmentNotFound(_)
        | ParcError::AmbiguousId(..)
        | ParcError::ParseError(_) => RpcError::invalid_params(&e.to_string()),
        _ => RpcError::internal_error(&e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dispatch_unknown_method() {
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = tmp.path().join(".parc");
        parc_core::vault::init_vault(&vault).unwrap();
        let router = Router::new(vault);
        let result = router.dispatch("nonexistent.method", Value::Null);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.code, -32601);
    }
}
