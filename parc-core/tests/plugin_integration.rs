#![cfg(feature = "wasm-plugins")]

use std::path::PathBuf;

use parc_core::config::Config;
use parc_core::plugin;
use parc_core::plugin::manager::PluginManager;
use parc_core::plugin::runtime::WasmRuntime;

/// Points HOME at a private folder, so approvals stay out of the developer's
/// own home. Every test calls it first: HOME is set once, before any test of
/// this binary reads it (setting it while another thread reads it races).
fn isolated_home() {
    static HOME: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("HOME", dir.path());
        dir
    });
}

fn approve(vault: &std::path::Path) {
    isolated_home();
    parc_core::trust::grant(vault).unwrap();
}

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("plugins")
        .join("echo-plugin")
}

fn setup_vault_with_plugin() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::TempDir::new().unwrap();
    let vault = tmp.path().join(".parc");
    parc_core::vault::init_vault(&vault).unwrap();

    // Copy plugin files into vault
    let plugins_dir = vault.join("plugins");
    std::fs::create_dir_all(&plugins_dir).unwrap();

    let fixture_dir = fixtures_dir();
    std::fs::copy(fixture_dir.join("echo.wasm"), plugins_dir.join("echo.wasm")).unwrap();
    std::fs::copy(fixture_dir.join("echo.toml"), plugins_dir.join("echo.toml")).unwrap();

    (tmp, vault)
}

#[test]
fn test_load_manifest() {
    isolated_home();
    let manifest_path = fixtures_dir().join("echo.toml");
    let manifest = plugin::load_manifest(&manifest_path).unwrap();
    assert_eq!(manifest.plugin.name, "echo");
    assert_eq!(manifest.plugin.version, "0.1.0");
    assert!(manifest.capabilities.read_fragments);
    assert!(!manifest.capabilities.write_fragments);
    assert!(manifest.capabilities.allows_hook("post-create"));
    assert!(!manifest.capabilities.allows_hook("pre-create"));
}

#[test]
fn test_discover_plugins_in_vault() {
    isolated_home();
    let (_tmp, vault) = setup_vault_with_plugin();
    let discovered = plugin::discover_plugins(&vault).unwrap();
    assert_eq!(discovered.len(), 1);
    assert_eq!(discovered[0].manifest.plugin.name, "echo");
}

#[test]
fn test_validate_manifest_ok() {
    isolated_home();
    let (_tmp, vault) = setup_vault_with_plugin();
    let discovered = plugin::discover_plugins(&vault).unwrap();
    assert!(plugin::validate_manifest(&discovered[0].manifest, &vault).is_ok());
}

#[test]
fn test_load_and_init_plugin() {
    isolated_home();
    let fixture_dir = fixtures_dir();
    let wasm_bytes = std::fs::read(fixture_dir.join("echo.wasm")).unwrap();
    let manifest = plugin::load_manifest(&fixture_dir.join("echo.toml")).unwrap();

    let runtime = WasmRuntime::new().unwrap();
    let tmp = tempfile::TempDir::new().unwrap();
    let vault = tmp.path().join(".parc");
    parc_core::vault::init_vault(&vault).unwrap();

    let instance = runtime.load_plugin(manifest, &wasm_bytes, &vault, "{}");
    assert!(instance.is_ok());
}

#[test]
fn test_plugin_event_handler() {
    isolated_home();
    let fixture_dir = fixtures_dir();
    let wasm_bytes = std::fs::read(fixture_dir.join("echo.wasm")).unwrap();
    let manifest = plugin::load_manifest(&fixture_dir.join("echo.toml")).unwrap();

    let runtime = WasmRuntime::new().unwrap();
    let tmp = tempfile::TempDir::new().unwrap();
    let vault = tmp.path().join(".parc");
    parc_core::vault::init_vault(&vault).unwrap();

    let mut instance = runtime
        .load_plugin(manifest, &wasm_bytes, &vault, "{}")
        .unwrap();

    let result = instance
        .call_event("post-create", r#"{"id":"test"}"#)
        .unwrap();
    assert!(result.is_some());
    let output = result.unwrap();
    assert!(output.contains("event=post-create"));
    assert!(output.contains("fragment="));
}

#[test]
fn test_plugin_command_handler() {
    isolated_home();
    let fixture_dir = fixtures_dir();
    let wasm_bytes = std::fs::read(fixture_dir.join("echo.wasm")).unwrap();
    let manifest = plugin::load_manifest(&fixture_dir.join("echo.toml")).unwrap();

    let runtime = WasmRuntime::new().unwrap();
    let tmp = tempfile::TempDir::new().unwrap();
    let vault = tmp.path().join(".parc");
    parc_core::vault::init_vault(&vault).unwrap();

    let mut instance = runtime
        .load_plugin(manifest, &wasm_bytes, &vault, "{}")
        .unwrap();

    let output = instance
        .call_command("echo", r#"["hello","world"]"#)
        .unwrap();
    assert!(output.contains("cmd=echo"));
    assert!(output.contains("args="));
}

#[test]
fn test_plugin_manager_load_all() {
    isolated_home();
    let (_tmp, vault) = setup_vault_with_plugin();
    assert!(PluginManager::load_all(&vault, &Config::default())
        .unwrap()
        .plugins
        .is_empty());
    approve(&vault);
    let config = Config::default();
    let manager = PluginManager::load_all(&vault, &config).unwrap();
    assert_eq!(manager.plugins.len(), 1);
}

#[test]
fn test_plugin_manager_list_commands() {
    isolated_home();
    let (_tmp, vault) = setup_vault_with_plugin();
    approve(&vault);
    let config = Config::default();
    let manager = PluginManager::load_all(&vault, &config).unwrap();
    let commands = manager.list_commands();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].command, "echo");
    assert_eq!(commands[0].plugin_name, "echo");
}

#[test]
fn test_plugin_manager_execute_command() {
    isolated_home();
    let (_tmp, vault) = setup_vault_with_plugin();
    approve(&vault);
    let config = Config::default();
    let mut manager = PluginManager::load_all(&vault, &config).unwrap();
    let output = manager
        .execute_command("echo", "echo", &["hello".into()])
        .unwrap();
    assert!(output.contains("cmd=echo"));
}

#[test]
fn test_plugin_manager_dispatch_post_event() {
    isolated_home();
    let (_tmp, vault) = setup_vault_with_plugin();
    approve(&vault);
    let config = Config::default();
    let mut manager = PluginManager::load_all(&vault, &config).unwrap();

    let fragment = parc_core::fragment::Fragment {
        id: "TEST123".into(),
        fragment_type: "note".into(),
        title: "Test".into(),
        tags: vec![],
        links: vec![],
        attachments: vec![],
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        created_by: None,
        extra_fields: std::collections::BTreeMap::new(),
        body: "test body".into(),
    };

    // Post events never fail the operation; problems come back as warnings.
    let warnings = manager.dispatch_post_event(parc_core::hook::HookEvent::PostCreate, &fragment);
    assert!(warnings.is_empty(), "unexpected warnings: {:?}", warnings);
}

#[test]
fn test_plugin_install_remove() {
    isolated_home();
    let (_tmp, vault) = setup_vault_with_plugin();

    // Verify plugin exists
    let discovered = plugin::discover_plugins(&vault).unwrap();
    assert_eq!(discovered.len(), 1);

    // Remove plugin files
    let plugins_dir = vault.join("plugins");
    std::fs::remove_file(plugins_dir.join("echo.wasm")).unwrap();
    std::fs::remove_file(plugins_dir.join("echo.toml")).unwrap();

    // Verify plugin is gone
    let discovered = plugin::discover_plugins(&vault).unwrap();
    assert_eq!(discovered.len(), 0);
}

#[test]
fn test_capability_hook_filtering() {
    isolated_home();
    let manifest = plugin::PluginManifest {
        plugin: plugin::PluginMeta {
            name: "test".into(),
            version: "0.1.0".into(),
            description: "".into(),
            wasm: "test.wasm".into(),
        },
        capabilities: plugin::PluginCapabilities {
            hooks: vec!["post-create".into()],
            render: vec!["note".into()],
            validate: vec!["*".into()],
            ..Default::default()
        },
    };

    assert!(manifest.capabilities.allows_hook("post-create"));
    assert!(!manifest.capabilities.allows_hook("pre-create"));
    assert!(!manifest.capabilities.allows_hook("post-update"));

    assert!(manifest.capabilities.allows_render("note"));
    assert!(!manifest.capabilities.allows_render("todo"));

    assert!(manifest.capabilities.allows_validate("note"));
    assert!(manifest.capabilities.allows_validate("todo"));
    assert!(manifest.capabilities.allows_validate("anything"));
}

#[test]
fn test_empty_plugin_manager() {
    isolated_home();
    let manager = PluginManager::empty().unwrap();
    assert!(manager.plugins.is_empty());
    assert!(manager.list_commands().is_empty());
}

#[test]
fn test_doctor_plugin_checks() {
    isolated_home();
    let (_tmp, vault) = setup_vault_with_plugin();

    // Healthy vault with valid plugin
    let findings = parc_core::doctor::check_plugins(&vault);
    assert!(
        findings.is_empty(),
        "expected no findings, got: {:?}",
        findings
    );

    // Break the plugin by removing the wasm
    std::fs::remove_file(vault.join("plugins").join("echo.wasm")).unwrap();
    let findings = parc_core::doctor::check_plugins(&vault);
    assert_eq!(findings.len(), 1);
    assert!(matches!(
        &findings[0],
        parc_core::doctor::DoctorFinding::PluginIssue { plugin_name, .. } if plugin_name == "echo"
    ));
}

// ── Fragment host functions ────────────────────────────────────────────

/// A vault with the `host` test plugin (tests/fixtures/plugins/host-plugin),
/// which makes the host call its command names and outputs
/// `before;<ok|err>;<result>`.
fn vault_with_host_plugin(write: bool) -> (tempfile::TempDir, PathBuf, PluginManager) {
    let tmp = tempfile::TempDir::new().unwrap();
    let vault = tmp.path().join(".parc");
    parc_core::vault::init_vault(&vault).unwrap();
    let src = fixtures_dir().with_file_name("host-plugin");
    let plugins_dir = vault.join("plugins");
    let manifest = std::fs::read_to_string(src.join("host.toml")).unwrap();
    let manifest = if write {
        manifest
    } else {
        manifest.replace("write_fragments = true", "write_fragments = false")
    };
    std::fs::write(plugins_dir.join("host.toml"), manifest).unwrap();
    std::fs::copy(src.join("host.wasm"), plugins_dir.join("host.wasm")).unwrap();
    approve(&vault);
    let manager = PluginManager::load_all(&vault, &Config::default()).unwrap();
    assert_eq!(manager.plugins.len(), 1, "host plugin should load");
    (tmp, vault, manager)
}

fn host_call(manager: &mut PluginManager, call: &str, arg: &str) -> (String, serde_json::Value) {
    // Straight to the instance: the plugin hands its argument to the host
    // call as it is, where execute_command would wrap it in a JSON array.
    let out = manager.plugins[0].call_command(call, arg).unwrap();
    let rest = out
        .strip_prefix("before;")
        .expect("host calls keep earlier output");
    let (status, result) = rest.split_once(';').unwrap_or((rest, ""));
    let value = serde_json::from_str(result).unwrap_or(serde_json::Value::Null);
    (status.to_string(), value)
}

#[test]
fn fragment_host_calls_return_readable_results_and_write_through_the_writer() {
    isolated_home();
    let (_tmp, vault, mut manager) = vault_with_host_plugin(true);
    let mut frag = parc_core::fragment::new_fragment(
        "note",
        "From a plugin",
        parc_core::schema::load_schemas(&vault)
            .unwrap()
            .resolve("note")
            .unwrap(),
        &Config::default(),
    );
    frag.body = "Written by the host plugin.".into();
    let json = serde_json::to_string(&frag).unwrap();

    let (status, created) = host_call(&mut manager, "create", &json);
    assert_eq!(status, "ok");
    assert_eq!(created["fragment"]["id"], frag.id.as_str());
    // Through the Writer: indexed at once, so search finds it.
    let conn = parc_core::index::open_index(&vault).unwrap();
    let q = parc_core::search::parse_query("plugin").unwrap();
    assert_eq!(parc_core::search::search(&conn, &q).unwrap().len(), 1);

    let (status, got) = host_call(&mut manager, "get", &frag.id);
    assert_eq!(status, "ok");
    assert_eq!(got["title"], "From a plugin");

    let (status, ids) = host_call(&mut manager, "list", "");
    assert_eq!((status.as_str(), ids), ("ok", serde_json::json!([frag.id])));

    let (status, found) = host_call(&mut manager, "search", "host plugin");
    assert_eq!(status, "ok");
    assert_eq!(found[0]["id"], frag.id.as_str());

    let mut changed = frag.clone();
    changed.title = "Changed by a plugin".into();
    let (status, updated) = host_call(
        &mut manager,
        "update",
        &serde_json::to_string(&changed).unwrap(),
    );
    assert_eq!(status, "ok");
    assert_eq!(updated["fragment"]["title"], "Changed by a plugin");
    assert_eq!(
        parc_core::fragment::read_fragment(&vault, &frag.id)
            .unwrap()
            .title,
        "Changed by a plugin"
    );

    // An update can't create a fragment, and an invalid one is refused.
    let mut unknown = frag.clone();
    unknown.id = parc_core::fragment::new_id();
    assert_eq!(
        host_call(
            &mut manager,
            "update",
            &serde_json::to_string(&unknown).unwrap()
        )
        .0,
        "err"
    );
    let mut bad = frag.clone();
    bad.fragment_type = "todo".into();
    bad.extra_fields
        .insert("status".into(), serde_json::json!("not-a-status"));
    assert_eq!(
        host_call(
            &mut manager,
            "update",
            &serde_json::to_string(&bad).unwrap()
        )
        .0,
        "err"
    );

    // The plugin's log line comes back as a warning instead of being printed.
    assert!(manager
        .take_warnings()
        .iter()
        .any(|w| w.contains("[host][INFO] host plugin called")));
}

#[test]
fn fragment_host_calls_respect_capabilities() {
    isolated_home();
    let (_tmp, vault, mut manager) = vault_with_host_plugin(false);
    let frag = parc_core::fragment::new_fragment(
        "note",
        "Refused",
        parc_core::schema::load_schemas(&vault)
            .unwrap()
            .resolve("note")
            .unwrap(),
        &Config::default(),
    );
    let (status, _) = host_call(
        &mut manager,
        "create",
        &serde_json::to_string(&frag).unwrap(),
    );
    assert_eq!(status, "err");
    assert!(parc_core::fragment::list_fragment_ids(&vault)
        .unwrap()
        .is_empty());
    // Reading is still allowed.
    assert_eq!(host_call(&mut manager, "list", "").0, "ok");
}
