use std::path::Path;

use wasmtime::*;

use crate::error::ParcError;
use crate::fragment::Fragment;
use crate::hook::{HookStderr, ScriptRunner};
use crate::ops::Writer;

use super::runtime::PluginState;

/// Bounds-check a (ptr, len) pair from guest WebAssembly. Returns the
/// `start..end` byte range only if both are non-negative and the range fits
/// inside `mem_len`. Centralized so every host import handler has identical
/// guard logic — overflow-safe and signed-pointer-safe.
fn guest_range(ptr: i32, len: i32, mem_len: usize) -> Option<std::ops::Range<usize>> {
    if ptr < 0 || len < 0 {
        return None;
    }
    let start = ptr as usize;
    let end = start.checked_add(len as usize)?;
    if end > mem_len {
        return None;
    }
    Some(start..end)
}

/// Register all host functions under the "parc_host" namespace.
pub fn register_host_functions(linker: &mut Linker<PluginState>) -> Result<(), ParcError> {
    // parc_host_output(ptr: i32, len: i32)
    linker
        .func_wrap(
            "parc_host",
            "parc_host_output",
            |mut caller: Caller<'_, PluginState>, ptr: i32, len: i32| {
                let memory = match caller.get_export("memory").and_then(|e| e.into_memory()) {
                    Some(m) => m,
                    None => return,
                };
                let data = memory.data(&caller);
                let range = match guest_range(ptr, len, data.len()) {
                    Some(r) => r,
                    None => return,
                };
                let bytes = data[range].to_vec();
                caller.data_mut().append_output(&bytes);
            },
        )
        .map_err(|e| ParcError::PluginError(format!("failed to link parc_host_output: {}", e)))?;

    // parc_host_log(level: i32, ptr: i32, len: i32)
    linker
        .func_wrap(
            "parc_host",
            "parc_host_log",
            |mut caller: Caller<'_, PluginState>, level: i32, ptr: i32, len: i32| {
                let Some(msg) = guest_string(&mut caller, ptr, len) else {
                    return;
                };
                let level_str = match level {
                    0 => "DEBUG",
                    1 => "INFO",
                    2 => "WARN",
                    3 => "ERROR",
                    _ => "LOG",
                };
                let plugin_name = caller.data().manifest.plugin.name.clone();
                // Handed to the frontend as a warning, which shows it as it shows others.
                caller
                    .data_mut()
                    .log(format!("[{plugin_name}][{level_str}] {msg}"));
            },
        )
        .map_err(|e| ParcError::PluginError(format!("failed to link parc_host_log: {}", e)))?;

    // parc_host_read_result(ptr: i32, len: i32) -> i32
    //
    // Copies up to `len` bytes of the last fragment call's result into guest
    // memory at `ptr` and returns how many it copied, or -1 for a bad range.
    // A fragment call returns its result's length, so a plugin allocates that
    // much and reads it here.
    linker
        .func_wrap(
            "parc_host",
            "parc_host_read_result",
            |mut caller: Caller<'_, PluginState>, ptr: i32, len: i32| -> i32 {
                let Some(memory) = caller.get_export("memory").and_then(|e| e.into_memory()) else {
                    return -1;
                };
                let n = caller
                    .data()
                    .result_buffer
                    .len()
                    .min(usize::try_from(len).unwrap_or(0));
                // `n` is at most `len`, so it fits an i32.
                let Some(range) = guest_range(ptr, n as i32, memory.data_size(&caller)) else {
                    return -1;
                };
                let bytes = caller.data().result_buffer[..n].to_vec();
                memory.data_mut(&mut caller)[range].copy_from_slice(&bytes);
                n as i32
            },
        )
        .map_err(|e| {
            ParcError::PluginError(format!("failed to link parc_host_read_result: {}", e))
        })?;

    // parc_host_fragment_get(id_ptr: i32, id_len: i32) -> i32
    // Result: the fragment as JSON.
    fragment_call(
        linker,
        "parc_host_fragment_get",
        Access::Read,
        |vault, id| {
            Ok(serde_json::to_value(crate::fragment::read_fragment(
                vault, id,
            )?)?)
        },
    )?;

    // parc_host_fragment_search(query_ptr: i32, query_len: i32) -> i32
    // Result: the search results as JSON, as `parc search --json` prints them.
    fragment_call(
        linker,
        "parc_host_fragment_search",
        Access::Read,
        |vault, query| {
            let parsed = crate::search::parse_query(query)?;
            let conn = crate::index::open_index(vault)?;
            Ok(serde_json::to_value(crate::search::search(
                &conn, &parsed,
            )?)?)
        },
    )?;

    // parc_host_fragment_list(params_ptr: i32, params_len: i32) -> i32
    // Result: a JSON array of every fragment ID. The params are unused.
    fragment_call(
        linker,
        "parc_host_fragment_list",
        Access::Read,
        |vault, _| {
            Ok(serde_json::to_value(crate::fragment::list_fragment_ids(
                vault,
            )?)?)
        },
    )?;

    // parc_host_fragment_create(json_ptr: i32, json_len: i32) -> i32
    // Result: `{"fragment": <as saved>, "warnings": [...]}`.
    fragment_call(
        linker,
        "parc_host_fragment_create",
        Access::Write,
        |vault, json| {
            let fragment: Fragment = serde_json::from_str(json)?;
            let mut writer = plugin_writer(vault);
            let saved = writer.create(fragment)?;
            Ok(serde_json::json!({ "fragment": saved, "warnings": writer.take_warnings() }))
        },
    )?;

    // parc_host_fragment_update(json_ptr: i32, json_len: i32) -> i32
    // Result: `{"fragment": <as saved>, "warnings": [...]}`. The fragment must exist.
    fragment_call(
        linker,
        "parc_host_fragment_update",
        Access::Write,
        |vault, json| {
            let fragment: Fragment = serde_json::from_str(json)?;
            crate::fragment::validate_id(&fragment.id)?;
            if crate::fragment::resolve_id(vault, &fragment.id)? != fragment.id {
                return Err(ParcError::FragmentNotFound(fragment.id));
            }
            let mut writer = plugin_writer(vault);
            let saved = writer.update(fragment)?;
            Ok(serde_json::json!({ "fragment": saved, "warnings": writer.take_warnings() }))
        },
    )?;

    Ok(())
}

#[derive(Clone, Copy)]
enum Access {
    Read,
    Write,
}

/// A plugin's writes go through a [`Writer`] as every save does, with the
/// vault's hook scripts but no plugins, so a plugin's own write can't call
/// plugins again.
fn plugin_writer(vault: &Path) -> Writer {
    Writer::new(vault, ScriptRunner::new(HookStderr::Capture))
}

/// The guest's `len` bytes at `ptr`, as text.
fn guest_string(caller: &mut Caller<'_, PluginState>, ptr: i32, len: i32) -> Option<String> {
    let memory = caller.get_export("memory")?.into_memory()?;
    let data = memory.data(&*caller);
    let range = guest_range(ptr, len, data.len())?;
    Some(String::from_utf8_lossy(&data[range]).into_owned())
}

/// Links a fragment host function `name(ptr, len) -> i32`: the guest's text
/// at `ptr` goes to `call`, whose answer becomes the result (read with
/// `parc_host_read_result`) and its length the return value. A call the
/// plugin's capabilities don't allow, or one that fails, returns -1 and
/// leaves no result. The plugin's output (`parc_host_output`) is untouched.
fn fragment_call(
    linker: &mut Linker<PluginState>,
    name: &'static str,
    access: Access,
    call: impl Fn(&Path, &str) -> Result<serde_json::Value, ParcError> + Send + Sync + 'static,
) -> Result<(), ParcError> {
    linker
        .func_wrap(
            "parc_host",
            name,
            move |mut caller: Caller<'_, PluginState>, ptr: i32, len: i32| -> i32 {
                caller.data_mut().result_buffer.clear();
                let capabilities = &caller.data().manifest.capabilities;
                let allowed = match access {
                    Access::Read => capabilities.read_fragments,
                    Access::Write => capabilities.write_fragments,
                };
                if !allowed {
                    return -1;
                }
                let Some(arg) = guest_string(&mut caller, ptr, len) else {
                    return -1;
                };
                let vault = caller.data().vault_path.clone();
                match call(&vault, &arg).and_then(|value| Ok(serde_json::to_vec(&value)?)) {
                    Ok(bytes) => caller.data_mut().set_result(bytes),
                    Err(_) => -1,
                }
            },
        )
        .map_err(|e| ParcError::PluginError(format!("failed to link {name}: {e}")))?;
    Ok(())
}
