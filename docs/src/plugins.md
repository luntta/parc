---
layout: layouts/doc.njk
title: Plugins
eyebrow: Reference · §06
---

Extend parc with WebAssembly plugins. Plugins are `.wasm` binaries packaged with TOML manifests, installed into `<vault>/plugins/`. They can hook into the fragment lifecycle, validate fragments, render custom output, and add new top-level CLI subcommands.

Plugins require the `wasm-plugins` cargo feature:

```bash
cargo install --path parc-cli --features wasm-plugins
```

Plugin manifest types and the management subcommands work without the feature — only runtime loading and execution require it. The default builds carry zero `wasmtime` overhead.

## Plugin commands

```bash
parc plugin list                              # list installed plugins
parc plugin info <name>                       # show plugin details
parc plugin install <path> [--manifest file]  # install a plugin
parc plugin remove <name> [--force]           # remove a plugin
```

`install` accepts either a directory containing `plugin.toml` and a `.wasm` file or a path directly to the manifest with `--manifest`.

## Manifest format

```toml
# .parc/plugins/my-plugin/plugin.toml
[plugin]
name = "my-plugin"
version = "0.1.0"
description = "Does something useful"
author = "alice"
wasm = "my-plugin.wasm"

[capabilities]
read_fragments = true
write_fragments = false
hooks = ["post-create", "pre-update"]
validate = ["todo"]
render = ["note"]
extend_cli = ["my-command"]

[config]
# Optional plugin-specific defaults — overridden by <vault>/config.yml#plugins.my-plugin
default_setting = "value"
```

## Capability sandbox

Plugins run in a `wasmtime` sandbox. They can only do what their manifest declares. parc verifies the requested capabilities at install time and again at load time.

| Capability | Effect |
|------------|--------|
| `read_fragments` | Plugin can call `parc_host_fragment_get`, `parc_host_fragment_list`, `parc_host_fragment_search` |
| `write_fragments` | Plugin can call `parc_host_fragment_create`, `parc_host_fragment_update` |
| `hooks = [...]` | Plugin is invoked for these lifecycle events |
| `validate = [...]` | Plugin's `validate(type, fragment)` is called for these types after schema validation |
| `render = [...]` | Plugin's `render(type, fragment)` is called when displaying these types |
| `extend_cli = [...]` | Plugin adds these names as top-level CLI subcommands |

Plugins have no filesystem access beyond what parc gives them through the `parc_host` namespace, no network, no environment variables, no spawning processes.

## Lifecycle hooks

| Hook | When | Can mutate? |
|------|------|-------------|
| `pre-create` | Before a new fragment is written | Yes (return modified fragment) |
| `post-create` | After a new fragment is written | No (read-only) |
| `pre-update` | Before an edit lands | Yes |
| `post-update` | After an edit lands | No |
| `pre-delete` | Before a soft-delete | Can abort by returning an error |
| `post-delete` | After a soft-delete | No |

A plugin returning an error from a `pre-*` hook aborts the operation and propagates the error to the user.

Hooks fire for every write, whichever way it arrives: `parc` commands (`new`, `edit`, `set`, `archive`, `promote`, `link`/`unlink`, `delete`), actions in `parc tui` (including checkbox toggles), and the JSON-RPC server. Linking two fragments is an update to both, so `pre-update`/`post-update` run once for each side that changed.

## Extending the CLI

A plugin that declares `extend_cli = ["weekly-review"]` exposes itself as `parc weekly-review`. parc dispatches the subcommand and any arguments to the plugin's `cli_dispatch(args: Vec<String>)` function.

```bash
parc weekly-review                  # dispatched to the plugin
parc weekly-review --since monday   # arguments are forwarded as-is
```

What the plugin writes with `parc_host_output` is printed to stdout, with terminal control characters removed.

## Compiling a plugin

A plugin is a WebAssembly module, for example a Rust crate with `crate-type = ["cdylib"]` built with `cargo build --target wasm32-unknown-unknown --release`. Install the resulting `.wasm` plus a `plugin.toml` with `parc plugin install ./target/wasm32-unknown-unknown/release/`. There is no SDK crate: a plugin exports the functions below and imports the host's from the `parc_host` module. Text passes as UTF-8 `(ptr, len)` pairs in the plugin's memory.

**Exports** (all but `parc_alloc` are optional):

| Function | Called |
|----------|--------|
| `memory` | The plugin's linear memory |
| `parc_alloc(len) -> ptr` | To place text in the plugin's memory before a call |
| `parc_free(ptr, len)` | After a call, for that text |
| `parc_plugin_init(config_ptr, config_len) -> i32` | Once, when loaded, with the plugin's config as JSON |
| `parc_on_event(event_ptr, event_len, fragment_ptr, fragment_len) -> i32` | For each hook event the manifest names, with the fragment as JSON. In a `pre-*` event, output a fragment as JSON to save that instead |
| `parc_validate(fragment_ptr, fragment_len) -> i32` | Return non-zero to refuse the fragment; each line of output is an error |
| `parc_render(fragment_ptr, fragment_len) -> i32` | Output what to show instead of the fragment |
| `parc_command(cmd_ptr, cmd_len, args_ptr, args_len) -> i32` | For `parc <command>`, with the arguments as a JSON array |

**Imports** from `parc_host`:

| Function | Does |
|----------|------|
| `parc_host_output(ptr, len)` | Adds to the plugin's answer to the current call |
| `parc_host_log(level, ptr, len)` | Logs a line (level 0 debug … 3 error); the CLI shows it as a warning, the server returns it with the result's warnings |
| `parc_host_fragment_get(id_ptr, id_len) -> len` | The fragment (any unique ID prefix) as JSON |
| `parc_host_fragment_search(query_ptr, query_len) -> len` | The results of a [search query]({{ '/search-dsl/' | url }}) as JSON, as `parc search --json` prints them |
| `parc_host_fragment_list(ptr, len) -> len` | Every fragment ID, as a JSON array (the argument is unused) |
| `parc_host_fragment_create(json_ptr, json_len) -> len` | Saves a new fragment given as JSON; the result is `{"fragment": …, "warnings": […]}` |
| `parc_host_fragment_update(json_ptr, json_len) -> len` | Saves changes to an existing fragment; the same result |
| `parc_host_read_result(ptr, len) -> copied` | Copies the last fragment call's result into the plugin's memory |

A fragment call returns the length of its result, or -1 when the manifest doesn't allow it or it fails. The result isn't in the plugin's memory yet: allocate that many bytes and call `parc_host_read_result` to copy it there. A call doesn't touch what the plugin has output so far. Creating and updating save as every other write does: the fragment is checked against its type, hook scripts run and the index follows. Plugins aren't called for a plugin's own writes.

## Configuration

Per-plugin settings live under the `plugins` key in the vault's `config.yml`:

```yaml
plugins:
  my-plugin:
    api_url: https://example.invalid
    threshold: 5
```

parc passes the matching subtree as JSON to the plugin's `parc_plugin_init` when it loads the plugin, which the CLI does for each command, so a change to `config.yml` takes effect with the next one.

## When plugins make sense

Plugins are the right tool for:

- Custom validation that can't be expressed in a YAML schema
- Custom output rendering — e.g. PlantUML / Mermaid → ASCII art for terminal display
- Wiring parc into another tool's lifecycle — e.g. push new todos to an external tracker
- Adding domain-specific subcommands that share parc's vault, schema, and indexing infrastructure

For one-off scripts, the JSON-RPC server is usually a better fit — no Rust required, no `.wasm` build pipeline, and the same surface area.
