use assert_cmd::Command;
use predicates::prelude::*;
use std::path::Path;
use tempfile::TempDir;

/// The `parc` binary, never with the meaning model: whether one is installed
/// on this computer must not change what the tests see.
fn parc() -> Command {
    #[allow(deprecated)]
    let mut cmd = Command::cargo_bin("parc").unwrap();
    cmd.env("PARC_MODELS_DIR", NO_MODELS);
    cmd
}

/// A models folder that doesn't exist.
const NO_MODELS: &str = "/nonexistent/parc-test-models";

fn init_vault(dir: &TempDir) -> String {
    let vault_path = dir.path().join(".parc");
    parc()
        .args(["init"])
        .current_dir(dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Initialized local vault"));
    vault_path.to_str().unwrap().to_string()
}

/// Create a fragment non-interactively by writing directly, then reindex.
/// (Integration tests can't open $EDITOR, so we use a helper approach.)
fn create_fragment_directly(dir: &TempDir, type_name: &str, title: &str, body: &str) -> String {
    let vault_path = dir.path().join(".parc");
    create_fragment_in_vault(&vault_path, type_name, title, body)
}

fn create_fragment_in_vault(vault_path: &Path, type_name: &str, title: &str, body: &str) -> String {
    // Use parc-core directly to create a fragment
    let config = parc_core::config::load_config(vault_path).unwrap();
    let schemas = parc_core::schema::load_schemas(vault_path).unwrap();
    let schema = schemas.resolve(type_name).unwrap();

    let mut fragment = parc_core::fragment::new_fragment(type_name, title, schema, &config);
    fragment.body = body.to_string();

    let id = parc_core::fragment::create_fragment(vault_path, &fragment).unwrap();

    // Index it
    let conn = parc_core::index::open_index(vault_path).unwrap();
    parc_core::index::index_fragment_auto(&conn, &fragment, vault_path).unwrap();

    id
}

#[test]
fn test_init_local() {
    let tmp = TempDir::new().unwrap();
    parc()
        .args(["init"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Initialized local vault"));

    assert!(tmp.path().join(".parc/config.yml").exists());
    assert!(tmp.path().join(".parc/schemas/todo.yml").exists());
    assert!(tmp.path().join(".parc/fragments").is_dir());
}

#[test]
fn test_init_global() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().to_str().unwrap();

    parc()
        .args(["init", "--global"])
        .env("HOME", home)
        .assert()
        .success()
        .stdout(predicate::str::contains("Initialized global vault"));

    assert!(tmp.path().join(".parc/config.yml").exists());
}

#[test]
fn test_init_already_exists() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .args(["init"])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("vault already exists"));
}

#[test]
fn test_types() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .args(["types"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("note"))
        .stdout(predicate::str::contains("todo"))
        .stdout(predicate::str::contains("decision"))
        .stdout(predicate::str::contains("risk"))
        .stdout(predicate::str::contains("idea"));
}

#[test]
fn test_list_empty() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .args(["list"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("No fragments found"));
}

#[test]
fn test_bare_parc_runs_today_when_not_tty() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Touched today"))
        .stdout(predicate::str::contains("Due today / overdue"));
}

/// `parc set` takes values as the server's `fields` does: dates resolved,
/// lists split on commas, "" to remove.
#[test]
fn test_set_reads_values_by_field_type() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    let out = parc()
        .args([
            "new",
            "decision",
            "Pick a database",
            "--body",
            "x",
            "--json",
        ])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let id = serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let set = |field: &str, value: &str| {
        parc()
            .args(["set", &id, field, value])
            .current_dir(tmp.path())
            .output()
            .unwrap()
    };
    assert!(set("deciders", "alice, bob").status.success());
    let shown = parc()
        .args(["show", &id, "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let shown: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert_eq!(
        shown["extra_fields"]["deciders"],
        serde_json::json!(["alice", "bob"])
    );
    assert!(set("deciders", "").status.success());
    let shown = parc()
        .args(["show", &id, "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let shown: serde_json::Value = serde_json::from_slice(&shown.stdout).unwrap();
    assert!(shown["extra_fields"].get("deciders").is_none(), "{shown}");
    // A required field can't be removed, and an envelope key isn't a field.
    assert_eq!(set("status", "").status.code(), Some(5));
    assert_eq!(set("created_at", "x").status.code(), Some(5));
}

/// The exit codes docs/src/cli/index.md lists.
#[test]
fn test_exit_codes_say_what_went_wrong() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    let code = |args: &[&str]| {
        parc()
            .args(args)
            .current_dir(tmp.path())
            .output()
            .unwrap()
            .status
            .code()
    };
    assert_eq!(code(&["show", "01ZZZZZZZZ"]), Some(4));
    assert_eq!(code(&["search", "due:2026-3-5"]), Some(5));
    assert_eq!(
        code(&["new", "todo", "X", "--status", "nope", "--body", "x"]),
        Some(5)
    );
    assert_eq!(code(&["--no-such-flag"]), Some(2));
    let empty = TempDir::new().unwrap();
    let no_vault = parc()
        .args(["list"])
        .current_dir(empty.path())
        .env("HOME", empty.path())
        .env_remove("PARC_VAULT")
        .output()
        .unwrap();
    assert_eq!(no_vault.status.code(), Some(3));
}

/// `parc list | head -1`: once the reader has gone, the output stops without a
/// panic and the command exits as it would have.
#[test]
fn test_closed_stdout_ends_quietly() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    for i in 0..3 {
        create_fragment_directly(&tmp, "note", &format!("Note {i}"), "Body.");
    }

    let commands: [&[&str]; 4] = [&["list"], &["list", "--json"], &["today"], &[]];
    for args in commands {
        // The read end is gone before parc starts, so its first write fails.
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_parc"))
            .args(args)
            .current_dir(tmp.path())
            .env("PARC_MODELS_DIR", NO_MODELS)
            .stdout(writer)
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "parc {args:?}: {stderr}");
        assert!(!stderr.contains("panicked"), "parc {args:?}: {stderr}");
    }
}

#[test]
fn test_no_tui_flag_is_still_accepted() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .args(["--no-tui"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Touched today"))
        .stdout(predicate::str::contains("Open & high priority"));
}

#[test]
fn test_version_command_does_not_require_vault() {
    let tmp = TempDir::new().unwrap();

    parc()
        .args(["version"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("parc"));

    let output = parc()
        .args(["version", "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    assert!(output.status.success());
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["name"], "parc");
    assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(json["repo"], "luntta/parc");
}

#[test]
fn test_global_flag_uses_global_vault_from_local_directory() {
    let local = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    init_vault(&local);

    parc()
        .args(["init", "--global"])
        .env("HOME", home.path())
        .assert()
        .success();

    create_fragment_directly(&local, "note", "Local only note", "Body");
    create_fragment_in_vault(
        &home.path().join(".parc"),
        "note",
        "Global only note",
        "Body",
    );

    parc()
        .args(["--global", "list"])
        .env("HOME", home.path())
        .env("PARC_VAULT", local.path().join(".parc"))
        .current_dir(local.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Global only note"))
        .stdout(predicate::str::contains("Local only note").not());
}

#[test]
fn test_global_flag_supports_type_alias_new() {
    let local = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    init_vault(&local);

    parc()
        .args(["init", "--global"])
        .env("HOME", home.path())
        .assert()
        .success();

    let assert = parc()
        .args(["-g", "n", "Global alias note"])
        .env("HOME", home.path())
        .env("EDITOR", "false")
        .current_dir(local.path())
        .assert()
        .success();

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let id = stdout.trim();
    let global_fragment =
        parc_core::fragment::read_fragment(&home.path().join(".parc"), id).unwrap();

    assert_eq!(global_fragment.fragment_type, "note");
    assert_eq!(global_fragment.title, "Global alias note");
    assert!(parc_core::fragment::read_fragment(&local.path().join(".parc"), id).is_err());

    let assert = parc()
        .args(["n", "Trailing global alias note", "--global"])
        .env("HOME", home.path())
        .env("EDITOR", "false")
        .current_dir(local.path())
        .assert()
        .success();

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let id = stdout.trim();
    let global_fragment =
        parc_core::fragment::read_fragment(&home.path().join(".parc"), id).unwrap();

    assert_eq!(global_fragment.fragment_type, "note");
    assert_eq!(global_fragment.title, "Trailing global alias note");
    assert!(parc_core::fragment::read_fragment(&local.path().join(".parc"), id).is_err());
}

#[test]
fn test_full_lifecycle() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    // Create a fragment directly (can't use $EDITOR in tests)
    let id = create_fragment_directly(&tmp, "note", "Test note", "Hello world");

    // List should show it
    parc()
        .args(["list"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Test note"));

    // Show should render it
    parc()
        .args(["show", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Test note"))
        .stdout(predicate::str::contains("Hello world"));

    // Show --json should output JSON
    parc()
        .args(["show", &id[..8], "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("\"title\": \"Test note\""));

    // Set title
    parc()
        .args(["set", &id[..8], "title", "Updated note"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Updated"));

    // Show should reflect the change
    parc()
        .args(["show", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Updated note"));

    // Search should find it
    parc()
        .args(["search", "Updated"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Updated note"));

    // Delete
    parc()
        .args(["delete", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Deleted"));

    // Should be gone from list
    parc()
        .args(["list"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("No fragments found"));

    // File should be in trash
    assert!(tmp
        .path()
        .join(".parc/trash")
        .join(format!("{}.md", id))
        .exists());
}

#[test]
fn test_quick_capture_creates_note_without_editor() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let assert = parc()
        .args(["+", "Look into connection pooling", "--tag", "backend"])
        .env("EDITOR", "false")
        .current_dir(tmp.path())
        .assert()
        .success();

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let id = stdout.trim();
    let fragment = parc_core::fragment::read_fragment(&tmp.path().join(".parc"), id).unwrap();

    assert_eq!(fragment.fragment_type, "note");
    assert_eq!(fragment.title, "Look into connection pooling");
    assert_eq!(fragment.body, "");
    assert_eq!(fragment.tags, vec!["backend".to_string()]);
}

#[test]
fn test_quick_capture_from_stdin_uses_first_line_as_title() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let assert = parc()
        .arg("+")
        .write_stdin("Scratch note\nLine one\nLine two\n")
        .env("EDITOR", "false")
        .current_dir(tmp.path())
        .assert()
        .success();

    let stdout = String::from_utf8(assert.get_output().stdout.clone()).unwrap();
    let id = stdout.trim();
    let fragment = parc_core::fragment::read_fragment(&tmp.path().join(".parc"), id).unwrap();

    assert_eq!(fragment.fragment_type, "note");
    assert_eq!(fragment.title, "Scratch note");
    assert_eq!(fragment.body.trim(), "Line one\nLine two");
}

#[test]
fn test_promote_note_to_todo() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Promote me", "Body");

    parc()
        .args([
            "promote",
            &id[..8],
            "todo",
            "--priority",
            "high",
            "--due",
            "2026-03-01",
        ])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Promoted"));

    let fragment = parc_core::fragment::read_fragment(&tmp.path().join(".parc"), &id).unwrap();
    assert_eq!(fragment.fragment_type, "todo");
    assert_eq!(fragment.title, "Promote me");
    assert_eq!(fragment.body.trim(), "Body");
    assert_eq!(
        fragment.extra_fields.get("status"),
        Some(&serde_json::Value::String("open".to_string()))
    );
    assert_eq!(
        fragment.extra_fields.get("priority"),
        Some(&serde_json::Value::String("high".to_string()))
    );
    assert_eq!(
        fragment.extra_fields.get("due"),
        Some(&serde_json::Value::String("2026-03-01".to_string()))
    );

    parc()
        .args(["list", "todo"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Promote me"));
}

#[test]
fn test_random_defaults_to_non_todos() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "Random note", "Body");
    create_fragment_directly(&tmp, "todo", "Random todo", "Body");

    parc()
        .args(["random", "--limit", "10"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Random note"))
        .stdout(predicate::str::contains("Random todo").not());
}

#[test]
fn test_due_today_command_shows_due_todo() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let vault_path = tmp.path().join(".parc");
    let config = parc_core::config::load_config(&vault_path).unwrap();
    let schemas = parc_core::schema::load_schemas(&vault_path).unwrap();
    let schema = schemas.resolve("todo").unwrap();
    let today = chrono::Local::now()
        .date_naive()
        .format("%Y-%m-%d")
        .to_string();

    let mut fragment =
        parc_core::fragment::new_fragment("todo", "Due today resurfacing", schema, &config);
    fragment
        .extra_fields
        .insert("due".to_string(), serde_json::Value::String(today));
    parc_core::fragment::create_fragment(&vault_path, &fragment).unwrap();
    let conn = parc_core::index::open_index(&vault_path).unwrap();
    parc_core::index::index_fragment_auto(&conn, &fragment, &vault_path).unwrap();

    parc()
        .args(["due", "today"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Due today resurfacing"));
}

#[test]
fn test_today_and_review_json_sections() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .args(["today", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("touched_today"))
        .stdout(predicate::str::contains("due_today_overdue"))
        .stdout(predicate::str::contains("open_high_priority"));

    parc()
        .args(["review", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("edited"))
        .stdout(predicate::str::contains("stale_todos"));
}

/// The digests read status meanings from the schemas, not status words.
#[test]
fn test_digests_follow_status_categories() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    // A final status on an unrelated type must not hide active todos.
    std::fs::write(tmp.path().join(".parc/schemas/build.yml"),
        "name: build\nfields:\n  - name: status\n    type: enum\n    values: [queued, in-progress]\n    categories:\n      done: [in-progress]\n").unwrap();
    let new = |args: &[&str]| {
        parc()
            .args(args)
            .args(["--body", "x", "--json"])
            .current_dir(tmp.path())
            .assert()
            .success();
    };
    new(&[
        "new",
        "todo",
        "Under way",
        "--status",
        "in-progress",
        "--priority",
        "high",
    ]);
    new(&[
        "new",
        "todo",
        "Finished",
        "--status",
        "done",
        "--priority",
        "high",
    ]);
    new(&["new", "decision", "Settled", "--status", "accepted"]);
    new(&["new", "decision", "Still open", "--status", "proposed"]);

    let today = parc()
        .args(["today", "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let today: serde_json::Value = serde_json::from_slice(&today.stdout).unwrap();
    let titles = |v: &serde_json::Value| -> Vec<String> {
        v.as_array()
            .unwrap()
            .iter()
            .map(|r| r["title"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(titles(&today["open_high_priority"]), vec!["Under way"]);

    let review = parc()
        .args(["review", "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let review: serde_json::Value = serde_json::from_slice(&review.stdout).unwrap();
    assert_eq!(titles(&review["decisions_accepted"]), vec!["Settled"]);
}

#[test]
fn test_todo_with_fields() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let vault_path = tmp.path().join(".parc");
    let config = parc_core::config::load_config(&vault_path).unwrap();
    let schemas = parc_core::schema::load_schemas(&vault_path).unwrap();
    let schema = schemas.resolve("todo").unwrap();

    let mut fragment = parc_core::fragment::new_fragment("todo", "Buy groceries", schema, &config);
    fragment.extra_fields.insert(
        "priority".to_string(),
        serde_json::Value::String("high".to_string()),
    );
    fragment.extra_fields.insert(
        "due".to_string(),
        serde_json::Value::String("2026-03-01".to_string()),
    );

    let id = parc_core::fragment::create_fragment(&vault_path, &fragment).unwrap();
    let conn = parc_core::index::open_index(&vault_path).unwrap();
    parc_core::index::index_fragment_auto(&conn, &fragment, &vault_path).unwrap();

    // List with type filter
    parc()
        .args(["list", "todo"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Buy groceries"));

    // List with status filter
    parc()
        .args(["list", "todo", "--status", "open"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Buy groceries"));

    // Set status
    parc()
        .args(["set", &id[..8], "status", "done"])
        .current_dir(tmp.path())
        .assert()
        .success();

    // Filter by done
    parc()
        .args(["list", "todo", "--status", "done"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Buy groceries"));

    // Invalid enum value should error
    parc()
        .args(["set", &id[..8], "status", "invalid"])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("invalid value"));
}

#[test]
fn test_search_fts() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(
        &tmp,
        "note",
        "SQLite indexing",
        "Using FTS5 for full-text search",
    );
    create_fragment_directly(&tmp, "note", "Redis caching", "Key-value store for caching");

    // Search for SQLite
    parc()
        .args(["search", "SQLite"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("SQLite indexing"))
        .stdout(predicate::str::contains("Redis").not());

    // Search with type filter (DSL syntax)
    parc()
        .args(["search", "caching", "type:note"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Redis caching"));

    // Search with --json
    parc()
        .args(["search", "SQLite", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("\"title\": \"SQLite indexing\""));
}

#[test]
fn test_hashtag_extraction() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let vault_path = tmp.path().join(".parc");
    let config = parc_core::config::load_config(&vault_path).unwrap();
    let schemas = parc_core::schema::load_schemas(&vault_path).unwrap();
    let schema = schemas.resolve("note").unwrap();

    let mut fragment = parc_core::fragment::new_fragment("note", "Hashtag test", schema, &config);
    fragment.tags = vec!["explicit".to_string()];
    fragment.body = "This has #inline-tag and #another tag.\n\nCode: `#not-a-tag`\n".to_string();

    let id = parc_core::fragment::create_fragment(&vault_path, &fragment).unwrap();
    let conn = parc_core::index::open_index(&vault_path).unwrap();
    parc_core::index::index_fragment_auto(&conn, &fragment, &vault_path).unwrap();

    // Search by inline tag (DSL syntax)
    parc()
        .args(["search", "#inline-tag"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Hashtag test"));

    // Search by explicit tag (DSL syntax)
    parc()
        .args(["search", "tag:explicit"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Hashtag test"));

    // Show should display merged tags
    parc()
        .args(["show", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("inline-tag"))
        .stdout(predicate::str::contains("explicit"));
}

#[test]
fn test_reindex() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "Before reindex", "Body text");

    // Delete the index
    let index_path = tmp.path().join(".parc/index.db");
    std::fs::remove_file(&index_path).unwrap();

    // List should fail or be empty (no index)
    // Reindex should rebuild
    parc()
        .args(["reindex"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Reindexed 1 fragments"));

    // Now list should work
    parc()
        .args(["list"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Before reindex"));
}

#[test]
fn test_list_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "JSON test", "Body");

    parc()
        .args(["list", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("\"title\": \"JSON test\""));
}

#[test]
fn test_delete_nonexistent() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .args(["delete", "NONEXISTENT"])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("fragment not found"));
}

#[test]
fn test_list_with_tag_filter() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let vault_path = tmp.path().join(".parc");
    let config = parc_core::config::load_config(&vault_path).unwrap();
    let schemas = parc_core::schema::load_schemas(&vault_path).unwrap();
    let schema = schemas.resolve("note").unwrap();

    let mut frag1 = parc_core::fragment::new_fragment("note", "Tagged A", schema, &config);
    frag1.tags = vec!["alpha".to_string(), "beta".to_string()];
    parc_core::fragment::create_fragment(&vault_path, &frag1).unwrap();
    let conn = parc_core::index::open_index(&vault_path).unwrap();
    parc_core::index::index_fragment_auto(&conn, &frag1, &vault_path).unwrap();

    let mut frag2 = parc_core::fragment::new_fragment("note", "Tagged B", schema, &config);
    frag2.tags = vec!["alpha".to_string()];
    parc_core::fragment::create_fragment(&vault_path, &frag2).unwrap();
    parc_core::index::index_fragment_auto(&conn, &frag2, &vault_path).unwrap();

    // Filter by alpha — both should appear
    parc()
        .args(["list", "--tag", "alpha"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Tagged A"))
        .stdout(predicate::str::contains("Tagged B"));

    // Filter by both alpha AND beta — only first
    parc()
        .args(["list", "--tag", "alpha", "--tag", "beta"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Tagged A"))
        .stdout(predicate::str::contains("Tagged B").not());
}

#[test]
fn test_search_no_results() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .args(["search", "nonexistent"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("No fragments found"));
}

// ===== M1: Links & Navigation =====

#[test]
fn test_link_and_backlinks() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id_a = create_fragment_directly(&tmp, "note", "Note A", "First note");
    let id_b = create_fragment_directly(&tmp, "note", "Note B", "Second note");

    // Link A <-> B (use full IDs to avoid ULID prefix collisions)
    parc()
        .args(["link", &id_a, &id_b])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Linked"));

    // Show A should have B in links metadata
    parc()
        .args(["show", &id_a])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(&id_b));

    // Show B should have A in backlinks (frontmatter link is bidirectional)
    // After linking, B's frontmatter also has A, so show B should mention A
    parc()
        .args(["show", &id_b])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(&id_a));

    // Backlinks of B should include A
    parc()
        .args(["backlinks", &id_b])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Note A"));

    // Backlinks --json
    parc()
        .args(["backlinks", &id_b, "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("\"title\": \"Note A\""));

    // Already linked — idempotent
    parc()
        .args(["link", &id_a, &id_b])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Already linked"));
}

#[test]
fn test_unlink() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id_a = create_fragment_directly(&tmp, "note", "Note A", "First");
    let id_b = create_fragment_directly(&tmp, "note", "Note B", "Second");

    // Link then unlink (use full IDs to avoid ULID prefix collisions)
    parc()
        .args(["link", &id_a, &id_b])
        .current_dir(tmp.path())
        .assert()
        .success();

    parc()
        .args(["unlink", &id_a, &id_b])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Unlinked"));

    // Backlinks should be empty
    parc()
        .args(["backlinks", &id_b])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("No backlinks found"));

    // Unlink again — not linked
    parc()
        .args(["unlink", &id_a, &id_b])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Not linked"));
}

#[test]
fn test_link_self_error() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Self", "Body");

    parc()
        .args(["link", &id[..8], &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("cannot link a fragment to itself"));
}

/// Enable hooks and install a generic hook per event that logs its own name.
#[cfg(unix)]
fn install_logging_hooks(vault: &Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;

    std::fs::write(vault.join("config.yml"), "hooks:\n  enabled: true\n").unwrap();
    let hooks_dir = vault.join("hooks");
    std::fs::create_dir_all(&hooks_dir).unwrap();
    for event in ["pre-update", "post-update", "pre-delete", "post-delete"] {
        let path = hooks_dir.join(event);
        std::fs::write(
            &path,
            "#!/bin/sh\necho \"$(basename \"$0\")\" >> \"$(dirname \"$0\")/../hook.log\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    vault.join("hook.log")
}

#[cfg(unix)]
#[test]
fn test_hooks_fire_for_archive_link_and_delete() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    let vault = tmp.path().join(".parc");
    let id_a = create_fragment_directly(&tmp, "note", "A", "Body");
    let id_b = create_fragment_directly(&tmp, "note", "B", "Body");
    let log = install_logging_hooks(&vault);
    parc()
        .env("HOME", tmp.path())
        .args(["vault", "trust"])
        .current_dir(tmp.path())
        .assert()
        .success();

    for args in [
        vec!["archive", id_a.as_str()],
        vec!["link", id_a.as_str(), id_b.as_str()],
        vec!["delete", id_b.as_str()],
    ] {
        parc()
            .env("HOME", tmp.path())
            .args(&args)
            .current_dir(tmp.path())
            .assert()
            .success();
    }

    let log = std::fs::read_to_string(log).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(
        lines,
        vec![
            // archive A
            "pre-update",
            "post-update",
            // link: A and B both change
            "pre-update",
            "post-update",
            "pre-update",
            "post-update",
            // delete B
            "pre-delete",
            "post-delete",
        ]
    );
}

#[cfg(unix)]
#[test]
fn test_failing_post_hook_warns_but_succeeds() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    let vault = tmp.path().join(".parc");
    let id = create_fragment_directly(&tmp, "todo", "Task", "Body");
    std::fs::write(vault.join("config.yml"), "hooks:\n  enabled: true\n").unwrap();
    let hook = vault.join("hooks").join("post-update");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\nexit 7\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700)).unwrap();

    parc()
        .env("HOME", tmp.path())
        .args(["vault", "trust"])
        .current_dir(tmp.path())
        .assert()
        .success();
    parc()
        .env("HOME", tmp.path())
        .args(["set", &id[..8], "status", "done"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stderr(predicate::str::contains("warning: ").and(predicate::str::contains("exit 7")));
}

#[test]
fn test_show_backlinks_section() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id_a = create_fragment_directly(&tmp, "note", "Target note", "I am the target");
    let id_b = create_fragment_directly(&tmp, "note", "Linking note", "I link to target");

    // Create link B -> A (use full IDs to avoid ULID prefix collisions)
    parc()
        .args(["link", &id_b, &id_a])
        .current_dir(tmp.path())
        .assert()
        .success();

    // Show A should have backlinks section with B
    parc()
        .args(["show", &id_a])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Backlinks"))
        .stdout(predicate::str::contains("Linking note"));

    // Show A --json should include backlinks
    parc()
        .args(["show", &id_a, "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("\"backlinks\""))
        .stdout(predicate::str::contains("\"title\": \"Linking note\""));
}

#[test]
fn test_show_no_backlinks_section_when_empty() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Lonely note", "No links");

    // Show should NOT have backlinks section
    parc()
        .args(["show", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Backlinks").not());
}

#[test]
fn test_wiki_link_in_body_creates_backlink() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id_a = create_fragment_directly(&tmp, "note", "Target", "I am the target");

    // Create a note with a wiki-link to A in the body
    let vault_path = tmp.path().join(".parc");
    let config = parc_core::config::load_config(&vault_path).unwrap();
    let schemas = parc_core::schema::load_schemas(&vault_path).unwrap();
    let schema = schemas.resolve("note").unwrap();

    let mut fragment =
        parc_core::fragment::new_fragment("note", "Linker via body", schema, &config);
    fragment.body = format!("Check out [[{}]] for details.", id_a);

    let id_b = parc_core::fragment::create_fragment(&vault_path, &fragment).unwrap();
    let conn = parc_core::index::open_index(&vault_path).unwrap();
    parc_core::index::index_fragment_auto(&conn, &fragment, &vault_path).unwrap();

    // Backlinks of A should include B (via body wiki-link)
    parc()
        .args(["backlinks", &id_a])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Linker via body"));

    // Show A should have backlinks section
    parc()
        .args(["show", &id_a])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Backlinks"))
        .stdout(predicate::str::contains("Linker via body"));

    let _ = id_b; // suppress unused warning
}

#[test]
fn test_title_wiki_link_in_body_creates_backlink() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id_a = create_fragment_directly(&tmp, "note", "Auth refactor", "I am the target");

    let vault_path = tmp.path().join(".parc");
    let config = parc_core::config::load_config(&vault_path).unwrap();
    let schemas = parc_core::schema::load_schemas(&vault_path).unwrap();
    let schema = schemas.resolve("note").unwrap();

    let mut fragment =
        parc_core::fragment::new_fragment("note", "Linker via title", schema, &config);
    fragment.body = "Check out [[Auth refactor]] for details.".to_string();

    parc_core::fragment::create_fragment(&vault_path, &fragment).unwrap();
    let conn = parc_core::index::open_index(&vault_path).unwrap();
    parc_core::index::index_fragment_auto(&conn, &fragment, &vault_path).unwrap();

    parc()
        .args(["backlinks", &id_a])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Linker via title"));
}

#[test]
fn test_doctor_healthy() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id_a = create_fragment_directly(&tmp, "note", "Note A", "Body A");
    let id_b = create_fragment_directly(&tmp, "note", "Note B", "Body B");

    // Link them so neither is orphan (use full IDs to avoid ULID prefix collisions)
    parc()
        .args(["link", &id_a, &id_b])
        .current_dir(tmp.path())
        .assert()
        .success();

    parc()
        .args(["doctor"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("no issues found"));
}

#[test]
fn test_doctor_broken_link() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    // Create a fragment with a broken frontmatter link
    let vault_path = tmp.path().join(".parc");
    let config = parc_core::config::load_config(&vault_path).unwrap();
    let schemas = parc_core::schema::load_schemas(&vault_path).unwrap();
    let schema = schemas.resolve("note").unwrap();

    let mut fragment = parc_core::fragment::new_fragment("note", "Broken linker", schema, &config);
    fragment.links = vec!["NONEXISTENT_ID_12345".to_string()];
    parc_core::fragment::create_fragment(&vault_path, &fragment).unwrap();
    let conn = parc_core::index::open_index(&vault_path).unwrap();
    parc_core::index::index_fragment_auto(&conn, &fragment, &vault_path).unwrap();

    // Doctor should find the broken link and exit nonzero
    parc()
        .args(["doctor"])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stdout(predicate::str::contains("Broken link"));
}

#[test]
fn test_doctor_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "Solo note", "Body");

    parc()
        .args(["doctor", "--json"])
        .current_dir(tmp.path())
        .assert()
        // Orphan note will cause findings, but JSON output should work either way
        .stdout(predicate::str::contains("\"fragments_checked\""))
        .stdout(predicate::str::contains("\"findings\""));
}

#[test]
fn test_doctor_orphan() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "Orphan note", "No links at all");

    // Doctor should report the orphan (exit nonzero since orphans are findings)
    parc()
        .args(["doctor"])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stdout(predicate::str::contains("Orphan"))
        .stdout(predicate::str::contains("Orphan note"));
}

// ===== M2: Multi-Vault =====

#[test]
fn test_vault_flag_overrides_discovery() {
    let tmp = TempDir::new().unwrap();
    let vault_path = tmp.path().join(".parc");

    // Init via --vault flag
    parc()
        .args(["--vault", tmp.path().to_str().unwrap(), "init"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Initialized new vault"));

    assert!(vault_path.join("config.yml").exists());

    // Create fragment via --vault
    let vault_str = vault_path.to_str().unwrap();
    create_fragment_directly(&tmp, "note", "Vault flag test", "Body");

    // List via --vault flag (from a different CWD)
    let other_dir = TempDir::new().unwrap();
    parc()
        .args(["--vault", vault_str, "list"])
        .current_dir(other_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Vault flag test"));
}

#[test]
fn test_vault_flag_without_parc_suffix() {
    let tmp = TempDir::new().unwrap();

    // --vault /path (without .parc) should append .parc for init
    parc()
        .args(["--vault", tmp.path().to_str().unwrap(), "init"])
        .assert()
        .success();

    assert!(tmp.path().join(".parc/config.yml").exists());

    // --vault /path (without .parc) should find the vault for other commands
    parc()
        .args(["--vault", tmp.path().to_str().unwrap(), "types"])
        .assert()
        .success()
        .stdout(predicate::str::contains("note"));
}

#[test]
fn test_vault_flag_with_parc_suffix() {
    let tmp = TempDir::new().unwrap();
    let vault_path = tmp.path().join(".parc");

    // Init normally
    parc()
        .args(["init"])
        .current_dir(tmp.path())
        .assert()
        .success();

    // --vault with .parc suffix should work
    parc()
        .args(["--vault", vault_path.to_str().unwrap(), "types"])
        .assert()
        .success()
        .stdout(predicate::str::contains("note"));
}

#[test]
fn test_parc_vault_env() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "Env var test", "Body");

    let vault_path = tmp.path().join(".parc");
    let other_dir = TempDir::new().unwrap();

    // PARC_VAULT env var should override discovery
    parc()
        .args(["list"])
        .env("PARC_VAULT", vault_path.to_str().unwrap())
        .current_dir(other_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Env var test"));
}

#[test]
fn test_vault_flag_overrides_env() {
    let tmp1 = TempDir::new().unwrap();
    init_vault(&tmp1);
    create_fragment_directly(&tmp1, "note", "From vault1", "Body");

    let tmp2 = TempDir::new().unwrap();
    init_vault(&tmp2);
    create_fragment_directly(&tmp2, "note", "From vault2", "Body");

    let vault1_path = tmp1.path().join(".parc");
    let vault2_path = tmp2.path().join(".parc");

    // --vault flag should override PARC_VAULT env
    parc()
        .args(["--vault", vault1_path.to_str().unwrap(), "list"])
        .env("PARC_VAULT", vault2_path.to_str().unwrap())
        .assert()
        .success()
        .stdout(predicate::str::contains("From vault1"))
        .stdout(predicate::str::contains("From vault2").not());
}

#[test]
fn test_init_vault_at_arbitrary_path() {
    let tmp = TempDir::new().unwrap();
    let target = tmp.path().join("custom-location");
    std::fs::create_dir_all(&target).unwrap();

    parc()
        .args(["--vault", target.to_str().unwrap(), "init"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Initialized new vault"));

    assert!(target.join(".parc/config.yml").exists());
    assert!(target.join(".parc/fragments").is_dir());

    // Use the newly created vault
    let vault_path = target.join(".parc");
    parc()
        .args(["--vault", vault_path.to_str().unwrap(), "types"])
        .assert()
        .success()
        .stdout(predicate::str::contains("note"));
}

#[test]
fn test_init_vault_global_and_vault_conflict() {
    let tmp = TempDir::new().unwrap();

    parc()
        .args(["--vault", tmp.path().to_str().unwrap(), "init", "--global"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("mutually exclusive"));
}

#[test]
fn test_vault_command_shows_info() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "Info test", "Body");

    parc()
        .args(["vault"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Active vault:"))
        .stdout(predicate::str::contains("Scope:"))
        .stdout(predicate::str::contains("Fragments:"));
}

#[test]
fn test_vault_command_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .args(["vault", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("\"path\""))
        .stdout(predicate::str::contains("\"scope\""))
        .stdout(predicate::str::contains("\"fragment_count\""));
}

#[test]
fn test_vault_command_with_vault_flag() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let vault_path = tmp.path().join(".parc");

    // parc --vault <path> vault should work from any CWD
    let other_dir = TempDir::new().unwrap();
    parc()
        .args(["--vault", vault_path.to_str().unwrap(), "vault"])
        .current_dir(other_dir.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Active vault:"));
}

#[test]
fn test_vault_list() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .args(["vault", "list"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("SCOPE"))
        .stdout(predicate::str::contains("PATH"))
        .stdout(predicate::str::contains("FRAGMENTS"));
}

#[test]
fn test_vault_list_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .args(["vault", "list", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("\"path\""))
        .stdout(predicate::str::contains("\"scope\""));
}

#[test]
fn test_local_vault_discovery_from_subdir() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "Deep discovery", "Body");

    // Create a deep subdirectory
    let subdir = tmp.path().join("a/b/c");
    std::fs::create_dir_all(&subdir).unwrap();

    // Commands from subdirectory should find the vault
    parc()
        .args(["list"])
        .current_dir(&subdir)
        .assert()
        .success()
        .stdout(predicate::str::contains("Deep discovery"));
}

#[test]
fn test_all_commands_accept_vault_flag() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    let vault_path = tmp.path().join(".parc");
    let vault_str = vault_path.to_str().unwrap();

    let id = create_fragment_directly(&tmp, "note", "Vault flag all cmds", "Body");
    let short_id = &id[..8];

    // list
    parc()
        .args(["--vault", vault_str, "list"])
        .assert()
        .success();

    // show
    parc()
        .args(["--vault", vault_str, "show", short_id])
        .assert()
        .success();

    // search
    parc()
        .args(["--vault", vault_str, "search", "Vault"])
        .assert()
        .success();

    // types
    parc()
        .args(["--vault", vault_str, "types"])
        .assert()
        .success();

    // reindex
    parc()
        .args(["--vault", vault_str, "reindex"])
        .assert()
        .success();

    // doctor
    let _ = parc().args(["--vault", vault_str, "doctor"]).assert();

    // backlinks
    parc()
        .args(["--vault", vault_str, "backlinks", short_id])
        .assert()
        .success();

    // set
    parc()
        .args(["--vault", vault_str, "set", short_id, "title", "New title"])
        .assert()
        .success();

    // vault
    parc()
        .args(["--vault", vault_str, "vault"])
        .assert()
        .success();
}

// ===== M4: Templates, Aliases & Hooks =====

#[test]
fn test_schema_add() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    // Create a custom schema file
    let schema_content = r#"
name: snippet
alias: s
fields:
  - name: language
    type: string
    required: true
    default: text
"#;
    let schema_file = tmp.path().join("snippet.yml");
    std::fs::write(&schema_file, schema_content).unwrap();

    // Add the schema
    parc()
        .args(["schema", "add", schema_file.to_str().unwrap()])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Added schema 'snippet'"));

    // Types should now include snippet
    parc()
        .args(["types"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("snippet"));

    // Adding again should fail (duplicate)
    parc()
        .args(["schema", "add", schema_file.to_str().unwrap()])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));

    // Template should have been created
    assert!(tmp.path().join(".parc/templates/snippet.md").exists());
}

#[test]
fn test_schema_add_invalid() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    // Create an invalid schema file
    let bad_file = tmp.path().join("bad.yml");
    std::fs::write(&bad_file, "not: valid: yaml: [[[").unwrap();

    parc()
        .args(["schema", "add", bad_file.to_str().unwrap()])
        .current_dir(tmp.path())
        .assert()
        .failure();
}

#[test]
fn test_schema_add_nonexistent_file() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    parc()
        .args(["schema", "add", "/nonexistent/path.yml"])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("file not found"));
}

#[test]
fn test_due_date_today() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let vault_path = tmp.path().join(".parc");
    let config = parc_core::config::load_config(&vault_path).unwrap();
    let schemas = parc_core::schema::load_schemas(&vault_path).unwrap();
    let schema = schemas.resolve("todo").unwrap();

    let mut fragment = parc_core::fragment::new_fragment("todo", "Due today", schema, &config);
    let today = chrono::Local::now()
        .date_naive()
        .format("%Y-%m-%d")
        .to_string();
    let resolved = parc_core::date::resolve_due_date("today").unwrap();
    assert_eq!(resolved, today);

    fragment
        .extra_fields
        .insert("due".to_string(), serde_json::Value::String(resolved));

    let id = parc_core::fragment::create_fragment(&vault_path, &fragment).unwrap();
    let conn = parc_core::index::open_index(&vault_path).unwrap();
    parc_core::index::index_fragment_auto(&conn, &fragment, &vault_path).unwrap();

    // Show should display today's date
    parc()
        .args(["show", &id[..8], "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(&today));
}

#[test]
fn test_due_date_tomorrow() {
    let resolved = parc_core::date::resolve_due_date("tomorrow").unwrap();
    let expected = (chrono::Local::now().date_naive() + chrono::Duration::days(1))
        .format("%Y-%m-%d")
        .to_string();
    assert_eq!(resolved, expected);
}

#[test]
fn test_due_date_in_n_days() {
    let resolved = parc_core::date::resolve_due_date("in-5-days").unwrap();
    let expected = (chrono::Local::now().date_naive() + chrono::Duration::days(5))
        .format("%Y-%m-%d")
        .to_string();
    assert_eq!(resolved, expected);
}

#[test]
fn test_due_date_passthrough_iso() {
    let resolved = parc_core::date::resolve_due_date("2026-06-15").unwrap();
    assert_eq!(resolved, "2026-06-15");
}

#[test]
fn test_due_date_invalid() {
    assert!(parc_core::date::resolve_due_date("not-a-date").is_err());
}

#[test]
fn test_set_due_with_relative_date() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "todo", "Due test", "Body");
    let today = chrono::Local::now()
        .date_naive()
        .format("%Y-%m-%d")
        .to_string();

    parc()
        .args(["set", &id[..8], "due", "today"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Updated"));

    // Verify the resolved date
    parc()
        .args(["show", &id[..8], "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(&today));
}

#[test]
fn test_hook_post_create() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let hooks_dir = tmp.path().join(".parc/hooks");
    std::fs::create_dir_all(&hooks_dir).unwrap();

    // Create a post-create hook that writes to a marker file
    let hook_script = hooks_dir.join("post-create");
    std::fs::write(
        &hook_script,
        "#!/bin/sh\ntouch \"$(dirname \"$0\")/../hook-fired\"\n",
    )
    .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook_script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    let id = create_fragment_directly(&tmp, "note", "Hook test", "Body");

    // The hook should have fired (marker file exists)
    // Note: create_fragment_directly bypasses CLI, so hooks won't fire there.
    // Let's verify hook discovery works
    let hooks = parc_core::hook::discover_hooks(
        &tmp.path().join(".parc"),
        parc_core::hook::HookEvent::PostCreate,
        "note",
    );
    assert_eq!(hooks.len(), 1);
    assert!(hooks[0].type_filter.is_none());

    let _ = id;
}

#[test]
fn test_hook_type_specific_discovery() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let hooks_dir = tmp.path().join(".parc/hooks");
    std::fs::create_dir_all(&hooks_dir).unwrap();

    // Create a generic and a type-specific hook
    std::fs::write(hooks_dir.join("pre-create"), "#!/bin/sh\n").unwrap();
    std::fs::write(hooks_dir.join("pre-create.todo"), "#!/bin/sh\n").unwrap();

    let vault_path = tmp.path().join(".parc");

    // For todos: both hooks
    let hooks =
        parc_core::hook::discover_hooks(&vault_path, parc_core::hook::HookEvent::PreCreate, "todo");
    assert_eq!(hooks.len(), 2);

    // For notes: only generic
    let hooks =
        parc_core::hook::discover_hooks(&vault_path, parc_core::hook::HookEvent::PreCreate, "note");
    assert_eq!(hooks.len(), 1);
}

#[test]
fn test_hook_no_hooks_dir() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let vault_path = tmp.path().join(".parc");

    // No hooks dir — should return empty
    let hooks = parc_core::hook::discover_hooks(
        &vault_path,
        parc_core::hook::HookEvent::PostCreate,
        "note",
    );
    assert!(hooks.is_empty());
}

#[test]
fn test_completions_bash() {
    let tmp = TempDir::new().unwrap();

    parc()
        .args(["completions", "bash"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("parc"));
}

#[test]
fn test_completions_zsh() {
    let tmp = TempDir::new().unwrap();

    parc()
        .args(["completions", "zsh"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("parc"));
}

#[test]
fn test_completions_fish() {
    let tmp = TempDir::new().unwrap();

    parc()
        .args(["completions", "fish"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("parc"));
}

#[test]
fn test_completions_invalid_shell() {
    let tmp = TempDir::new().unwrap();

    parc()
        .args(["completions", "tcsh"])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("unsupported shell"));
}

// ===== M5: History & Attachments =====

#[test]
fn test_history_no_versions() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "No history", "Body");

    parc()
        .args(["history", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("No history"));
}

#[test]
fn test_history_after_set() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "History test", "Original body");

    // Edit via set (triggers history snapshot)
    parc()
        .args(["set", &id[..8], "title", "Updated title"])
        .current_dir(tmp.path())
        .assert()
        .success();

    // History should now list 1 version
    parc()
        .args(["history", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("1 versions"))
        .stdout(predicate::str::contains("TIMESTAMP"));
}

#[test]
fn test_history_show() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Show test", "Original body");

    // Set triggers snapshot
    parc()
        .args(["set", &id[..8], "title", "New title"])
        .current_dir(tmp.path())
        .assert()
        .success();

    // Get the timestamp from history list
    let output = parc()
        .args(["history", &id[..8]])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    // Extract timestamp (ISO format line)
    let timestamp = stdout
        .lines()
        .find(|l| l.contains("2026") || l.contains("202"))
        .and_then(|l| l.split_whitespace().next())
        .unwrap()
        .to_string();

    // Show the old version
    parc()
        .args(["history", &id[..8], "--show", &timestamp])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Show test"));
}

#[test]
fn test_history_diff() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Diff test", "Line one\nLine two\n");

    // Change title
    parc()
        .args(["set", &id[..8], "title", "Changed title"])
        .current_dir(tmp.path())
        .assert()
        .success();

    // Diff should show changes
    parc()
        .args(["history", &id[..8], "--diff"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("-title: Diff test"))
        .stdout(predicate::str::contains("+title: Changed title"));
}

#[test]
fn test_history_restore() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Restore me", "Original");

    // Change title
    parc()
        .args(["set", &id[..8], "title", "Changed"])
        .current_dir(tmp.path())
        .assert()
        .success();

    // Get the timestamp
    let output = parc()
        .args(["history", &id[..8]])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    let timestamp = stdout
        .lines()
        .find(|l| l.contains("202"))
        .and_then(|l| l.split_whitespace().next())
        .unwrap()
        .to_string();

    // Restore
    parc()
        .args(["history", &id[..8], "--restore", &timestamp])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Restored"));

    // Verify the title is back
    parc()
        .args(["show", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Restore me"));

    // Should now have 2 versions (original + pre-restore)
    parc()
        .args(["history", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("2 versions"));
}

#[test]
fn test_attach_and_list() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Attach test", "Body");

    // Create a test file to attach
    let test_file = tmp.path().join("test-file.txt");
    std::fs::write(&test_file, "attachment content").unwrap();

    // Attach
    parc()
        .args(["attach", &id[..8], test_file.to_str().unwrap()])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Attached 'test-file.txt'"));

    // List attachments
    parc()
        .args(["attachments", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("test-file.txt"));

    // Source file should still exist (copy mode)
    assert!(test_file.exists());
}

#[test]
fn test_attach_move() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Move test", "Body");

    let test_file = tmp.path().join("moveme.txt");
    std::fs::write(&test_file, "move content").unwrap();

    parc()
        .args(["attach", &id[..8], test_file.to_str().unwrap(), "--mv"])
        .current_dir(tmp.path())
        .assert()
        .success();

    // Source should be gone
    assert!(!test_file.exists());

    // Attachment should be listed
    parc()
        .args(["attachments", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("moveme.txt"));
}

#[test]
fn test_detach() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Detach test", "Body");

    let test_file = tmp.path().join("removeme.txt");
    std::fs::write(&test_file, "data").unwrap();

    parc()
        .args(["attach", &id[..8], test_file.to_str().unwrap()])
        .current_dir(tmp.path())
        .assert()
        .success();

    parc()
        .args(["detach", &id[..8], "removeme.txt"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Detached"));

    parc()
        .args(["attachments", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("No attachments"));
}

#[test]
fn test_attach_duplicate_error() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Dup test", "Body");

    let test_file = tmp.path().join("dup.txt");
    std::fs::write(&test_file, "data").unwrap();

    parc()
        .args(["attach", &id[..8], test_file.to_str().unwrap()])
        .current_dir(tmp.path())
        .assert()
        .success();

    parc()
        .args(["attach", &id[..8], test_file.to_str().unwrap()])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
}

#[test]
fn test_show_with_attachments() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Show attach", "Body");

    let test_file = tmp.path().join("screenshot.png");
    std::fs::write(&test_file, "fake png data").unwrap();

    parc()
        .args(["attach", &id[..8], test_file.to_str().unwrap()])
        .current_dir(tmp.path())
        .assert()
        .success();

    // Show should display attachments section
    parc()
        .args(["show", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Attachments"))
        .stdout(predicate::str::contains("screenshot.png"));

    // Show --json should include attachments
    parc()
        .args(["show", &id[..8], "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("\"attachments\""))
        .stdout(predicate::str::contains("screenshot.png"));
}

#[test]
fn test_attachments_empty() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "No attach", "Body");

    parc()
        .args(["attachments", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("No attachments"));
}

#[test]
fn test_show_no_attachments_section_when_empty() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "No attach show", "Body");

    parc()
        .args(["show", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Attachments").not());
}

#[test]
fn test_doctor_attachment_mismatch() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let vault_path = tmp.path().join(".parc");
    let id = create_fragment_directly(&tmp, "note", "Mismatch test", "Body");

    // Create an attachment directory with an unreferenced file
    let attach_dir = vault_path.join("attachments").join(&id);
    std::fs::create_dir_all(&attach_dir).unwrap();
    std::fs::write(attach_dir.join("orphan.txt"), "orphan data").unwrap();

    parc()
        .args(["doctor"])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stdout(predicate::str::contains("Attachment"))
        .stdout(predicate::str::contains("not listed in frontmatter"));
}

#[test]
fn test_attachments_roundtrip_in_frontmatter() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let vault_path = tmp.path().join(".parc");
    let id = create_fragment_directly(&tmp, "note", "Frontmatter test", "Body");

    let test_file = tmp.path().join("doc.pdf");
    std::fs::write(&test_file, "pdf data").unwrap();

    parc()
        .args(["attach", &id[..8], test_file.to_str().unwrap()])
        .current_dir(tmp.path())
        .assert()
        .success();

    // Read the raw file and verify attachments in frontmatter (indent style
    // is YAML-emitter-defined; just check the key and value are present).
    let fragment_path = vault_path.join("fragments").join(format!("{}.md", id));
    let content = std::fs::read_to_string(&fragment_path).unwrap();
    assert!(content.contains("attachments:"));
    assert!(content.contains("- doc.pdf"));
}

// ═══════════════════════════════════════════════════════════════════════
// M6: Quality of Life
// ═══════════════════════════════════════════════════════════════════════

// --- Tags ---

fn create_fragment_with_tags(dir: &TempDir, title: &str, tags: &[&str]) -> String {
    let vault_path = dir.path().join(".parc");
    let config = parc_core::config::load_config(&vault_path).unwrap();
    let schemas = parc_core::schema::load_schemas(&vault_path).unwrap();
    let schema = schemas.resolve("note").unwrap();

    let mut fragment = parc_core::fragment::new_fragment("note", title, schema, &config);
    fragment.tags = tags.iter().map(|s| s.to_string()).collect();

    let id = parc_core::fragment::create_fragment(&vault_path, &fragment).unwrap();

    let conn = parc_core::index::open_index(&vault_path).unwrap();
    parc_core::index::index_fragment_auto(&conn, &fragment, &vault_path).unwrap();

    id
}

#[test]
fn test_tags_aggregation() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_with_tags(&tmp, "Note 1", &["alpha", "beta"]);
    create_fragment_with_tags(&tmp, "Note 2", &["alpha", "gamma"]);
    create_fragment_with_tags(&tmp, "Note 3", &["alpha"]);

    parc()
        .args(["tags"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("alpha"))
        .stdout(predicate::str::contains("beta"))
        .stdout(predicate::str::contains("gamma"));
}

#[test]
fn test_tags_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_with_tags(&tmp, "Note 1", &["rust", "cli"]);

    let output = parc()
        .args(["tags", "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let arr = json.as_array().unwrap();
    assert!(arr.len() >= 2);
    assert!(arr.iter().any(|v| v["tag"] == "rust"));
    assert!(arr.iter().any(|v| v["tag"] == "cli"));
}

// --- Archive ---

#[test]
fn test_archive_and_unarchive() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Archive me", "Body");

    // Archive
    parc()
        .args(["archive", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Archived"));

    // Should not appear in default list
    parc()
        .args(["list"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Archive me").not());

    // Should appear with is:archived search
    parc()
        .args(["search", "is:archived"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Archive me"));

    // Unarchive
    parc()
        .args(["archive", &id[..8], "--undo"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Unarchived"));

    // Should appear again in default list
    parc()
        .args(["list"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Archive me"));
}

#[test]
fn test_archive_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Archive JSON", "Body");

    let output = parc()
        .args(["archive", &id[..8], "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["archived"], true);
}

// --- Trash ---

#[test]
fn test_trash_list_and_restore() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Trash me", "Body");

    parc()
        .args(["delete", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success();

    // Should appear in trash
    parc()
        .args(["trash"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Trash me"));

    // Restore
    parc()
        .args(["trash", "--restore", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Restored"));

    // Should appear in list again
    parc()
        .args(["list"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Trash me"));
}

#[test]
fn test_trash_purge() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Purge me", "Body");

    parc()
        .args(["delete", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success();

    parc()
        .args(["trash", "--purge"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Purged"));

    // Trash should be empty now
    parc()
        .args(["trash"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Trash is empty"));
}

#[test]
fn test_trash_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Trash JSON", "Body");

    parc()
        .args(["delete", &id[..8]])
        .current_dir(tmp.path())
        .assert()
        .success();

    let output = parc()
        .args(["trash", "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let arr = json.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["title"], "Trash JSON");
}

// --- Export / Import ---

#[test]
fn test_export_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "Export test 1", "Body one");
    create_fragment_directly(&tmp, "note", "Export test 2", "Body two");

    let output = parc()
        .args(["export", "--format", "json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let arr = json.as_array().unwrap();
    assert_eq!(arr.len(), 2);
}

#[test]
fn test_export_csv() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "CSV test", "Body");

    let output = parc()
        .args(["export", "--format", "csv"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.starts_with("id,type,title,"));
    assert!(stdout.contains("CSV test"));
}

#[test]
fn test_export_html() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "HTML test", "Body");

    let out_dir = tmp.path().join("html-export");
    parc()
        .args([
            "export",
            "--format",
            "html",
            "--output",
            out_dir.to_str().unwrap(),
        ])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Exported"));

    assert!(out_dir.join("index.html").exists());
}

#[test]
fn test_export_to_file() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "File export", "Body");

    let out_file = tmp.path().join("export.json");
    parc()
        .args([
            "export",
            "--format",
            "json",
            "--output",
            out_file.to_str().unwrap(),
        ])
        .current_dir(tmp.path())
        .assert()
        .success();

    let content = std::fs::read_to_string(&out_file).unwrap();
    let json: serde_json::Value = serde_json::from_str(&content).unwrap();
    assert!(!json.as_array().unwrap().is_empty());
}

#[test]
fn test_import_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "Pre-existing", "Body");

    // Export first
    let out_file = tmp.path().join("export.json");
    parc()
        .args([
            "export",
            "--format",
            "json",
            "--output",
            out_file.to_str().unwrap(),
        ])
        .current_dir(tmp.path())
        .assert()
        .success();

    // Create a fresh vault and import
    let tmp2 = TempDir::new().unwrap();
    init_vault(&tmp2);

    parc()
        .args(["import", out_file.to_str().unwrap()])
        .current_dir(tmp2.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("1 created"));

    // Verify imported fragment exists
    parc()
        .args(["list"])
        .current_dir(tmp2.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Pre-existing"));
}

#[test]
fn test_import_dry_run() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "Dry run test", "Body");

    let out_file = tmp.path().join("export.json");
    parc()
        .args([
            "export",
            "--format",
            "json",
            "--output",
            out_file.to_str().unwrap(),
        ])
        .current_dir(tmp.path())
        .assert()
        .success();

    let tmp2 = TempDir::new().unwrap();
    init_vault(&tmp2);

    parc()
        .args(["import", out_file.to_str().unwrap(), "--dry-run"])
        .current_dir(tmp2.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("[dry-run]"));

    // Verify nothing was actually imported
    parc()
        .args(["list"])
        .current_dir(tmp2.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("No fragments found"));
}

// --- Git hooks ---

#[test]
fn test_git_hooks_install() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    // Init a git repo
    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    parc()
        .args(["git-hooks", "install"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Installed post-merge hook"));

    let hook_path = tmp.path().join(".git/hooks/post-merge");
    assert!(hook_path.exists());
    let content = std::fs::read_to_string(&hook_path).unwrap();
    assert!(content.contains("parc reindex"));
}

#[test]
fn test_git_hooks_install_idempotent() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    std::process::Command::new("git")
        .args(["init"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    // Install twice
    parc()
        .args(["git-hooks", "install"])
        .current_dir(tmp.path())
        .assert()
        .success();

    parc()
        .args(["git-hooks", "install"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("already contains"));
}

// --- --json on various commands ---

#[test]
fn test_delete_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Delete JSON", "Body");

    let output = parc()
        .args(["delete", &id[..8], "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["deleted"], true);
}

#[test]
fn test_set_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Set JSON", "Body");

    let output = parc()
        .args(["set", &id[..8], "title", "New Title", "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["updated"], true);
    assert_eq!(json["field"], "title");
}

#[test]
fn test_types_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let output = parc()
        .args(["types", "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let arr = json.as_array().unwrap();
    assert!(arr.len() >= 5); // 5 built-in types
    assert!(arr.iter().any(|v| v["name"] == "todo"));
}

#[test]
fn test_reindex_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_directly(&tmp, "note", "Reindex JSON", "Body");

    let output = parc()
        .args(["reindex", "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(json["fragments_indexed"], 1);
}

#[test]
fn test_history_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "History JSON", "Body v1");

    // Make a change
    parc()
        .args(["set", &id[..8], "title", "History JSON v2"])
        .current_dir(tmp.path())
        .assert()
        .success();

    let output = parc()
        .args(["history", &id[..8], "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(!json["versions"].as_array().unwrap().is_empty());
}

// --- has:attachments search ---

#[test]
fn test_search_has_attachments() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id_with = create_fragment_directly(&tmp, "note", "With attachment", "Body");
    let _id_without = create_fragment_directly(&tmp, "note", "Without attachment", "Body");

    // Attach a file (use full ID to avoid ambiguity)
    let test_file = tmp.path().join("test.txt");
    std::fs::write(&test_file, "test data").unwrap();
    parc()
        .args(["attach", &id_with, test_file.to_str().unwrap()])
        .current_dir(tmp.path())
        .assert()
        .success();

    // Search with has:attachments
    parc()
        .args(["search", "has:attachments"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("With attachment"))
        .stdout(predicate::str::contains("Without attachment").not());
}

// --- is:all search ---

#[test]
fn test_search_is_all() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let id = create_fragment_directly(&tmp, "note", "Archived note", "Body");
    create_fragment_directly(&tmp, "note", "Active note", "Body");

    // Archive one (use full ID to avoid ambiguity)
    parc()
        .args(["archive", &id])
        .current_dir(tmp.path())
        .assert()
        .success();

    // is:all should show both
    parc()
        .args(["search", "is:all"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Archived note"))
        .stdout(predicate::str::contains("Active note"));
}

// --- Export with filter ---

#[test]
fn test_export_with_filter() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    create_fragment_with_tags(&tmp, "Tagged note", &["special"]);
    create_fragment_directly(&tmp, "note", "Untagged note", "Body");

    let output = parc()
        .args(["export", "--format", "json", "tag:special"])
        .current_dir(tmp.path())
        .output()
        .unwrap();

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let arr = json.as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["title"], "Tagged note");
}

// --- The index follows the files without `parc reindex` ---

fn write_fragment_file(vault: &Path, id: &str, title: &str, body: &str) -> std::path::PathBuf {
    let path = vault.join("fragments").join(format!("{}.md", id));
    std::fs::write(
        &path,
        format!(
            "---\nid: {id}\ntype: note\ntitle: {title}\ntags: []\nlinks: []\n\
             created_at: 2026-01-01T00:00:00Z\nupdated_at: 2026-01-01T00:00:00Z\n---\n\n{body}\n"
        ),
    )
    .unwrap();
    path
}

#[test]
fn test_edits_made_outside_parc_show_up_without_reindex() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    let vault = tmp.path().join(".parc");
    // Index the empty vault first, so what follows is an outside change.
    parc()
        .args(["list"])
        .current_dir(tmp.path())
        .assert()
        .success();

    // A file arrives from an editor, a script or `git pull`.
    let id = "01KBBBBBBBBBBBBBBBBBBBBBBB";
    let path = write_fragment_file(&vault, id, "Handwritten note", "About the ferry desk");
    parc()
        .args(["search", "ferry"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("Handwritten note"));

    // Edited in place.
    write_fragment_file(
        &vault,
        id,
        "Handwritten note",
        "Now about orientation slips",
    );
    parc()
        .args(["search", "orientation", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(id));
    parc()
        .args(["search", "ferry", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(id).not());

    // Deleted.
    std::fs::remove_file(&path).unwrap();
    parc()
        .args(["list", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(id).not());
}

#[test]
fn test_unindexable_file_is_warned_about_once() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    let vault = tmp.path().join(".parc");
    let id = "01KCCCCCCCCCCCCCCCCCCCCCCC";
    std::fs::write(
        vault.join("fragments").join(format!("{}.md", id)),
        "---\nid: [oops\n---\n",
    )
    .unwrap();

    parc()
        .args(["list"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stderr(predicate::str::contains(format!(
            "warning: fragments/{}.md is not indexed",
            id
        )));
    parc()
        .args(["list"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stderr(predicate::str::is_empty());

    parc()
        .args(["doctor", "--json"])
        .current_dir(tmp.path())
        .assert()
        .stdout(predicate::str::contains("unreadable_fragment"));

    let output = parc()
        .args(["reindex", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let json: serde_json::Value = serde_json::from_slice(&output).unwrap();
    assert_eq!(json["fragments_indexed"], 0);
    assert_eq!(json["problems"][0]["file"], format!("fragments/{}.md", id));
}

// ── Vault settings: types on and off ──

#[test]
fn test_init_without_a_terminal_takes_the_defaults() {
    let tmp = TempDir::new().unwrap();
    // assert_cmd pipes stdin, so nobody is there to answer: no questions.
    parc()
        .args(["init"])
        .current_dir(tmp.path())
        .write_stdin("n\nn\n")
        .assert()
        .success()
        .stdout(predicate::str::contains("Initialized local vault"))
        .stdout(predicate::str::contains("(Y/n)").not());
    let config = parc_core::config::load_config(&tmp.path().join(".parc")).unwrap();
    assert_eq!(config.types, parc_core::vault::default_init_types());

    let tmp = TempDir::new().unwrap();
    parc()
        .args(["init", "-y"])
        .current_dir(tmp.path())
        .assert()
        .success();
    parc()
        .args(["init", "--yes"])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("already exists"));
}

fn turn_off(vault: &str, disabled: &[&str], default: &str) {
    parc_core::config::save_types(
        Path::new(vault),
        &parc_core::config::TypesConfig {
            default: Some(default.to_string()),
            disabled: disabled.iter().map(|s| s.to_string()).collect(),
        },
    )
    .unwrap();
}

#[test]
fn test_turned_off_type_refuses_new_fragments_but_lists_old_ones() {
    let tmp = TempDir::new().unwrap();
    let vault = init_vault(&tmp);
    let id = create_fragment_directly(&tmp, "risk", "Disk fills up", "");
    turn_off(&vault, &["risk"], "note");

    for args in [
        vec!["new", "risk", "Another", "--body", "x"],
        vec!["r", "Another", "--body", "x"],
    ] {
        parc()
            .args(&args)
            .current_dir(tmp.path())
            .assert()
            .failure()
            .stderr(predicate::str::contains("turned off"));
    }
    parc()
        .args(["list", "risk", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(&id));
    parc()
        .args(["set", &id[..10], "status", "resolved"])
        .current_dir(tmp.path())
        .assert()
        .success();
    let note = create_fragment_directly(&tmp, "note", "Promote me", "");
    parc()
        .args(["promote", &note[..10], "risk"])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("turned off"));
}

#[test]
fn test_types_shows_state_and_capture_uses_the_default_type() {
    let tmp = TempDir::new().unwrap();
    let vault = init_vault(&tmp);
    turn_off(&vault, &["note", "idea"], "todo");

    let out = parc()
        .args(["types", "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let types: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let get = |name: &str| {
        types
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()
            .clone()
    };
    assert_eq!(get("note")["enabled"], false);
    assert_eq!(get("todo")["default"], true);
    assert_eq!(get("todo")["status_categories"]["cancelled"], "closed");
    parc()
        .args(["types"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::is_match(r"todo\s+t\s+default").unwrap())
        .stdout(predicate::str::is_match(r"idea\s+i\s+off").unwrap());

    let out = parc()
        .args(["+", "Buy milk", "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let created: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(created["type"], "todo");
}

#[test]
fn test_open_work_follows_status_categories() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    // A parked idea is settled (closed), so open-work lists leave it out like a done todo.
    let parked = create_fragment_directly(&tmp, "idea", "Parked idea", "");
    let raw = create_fragment_directly(&tmp, "idea", "Raw idea", "");
    parc()
        .args(["set", &parked[..10], "status", "parked"])
        .current_dir(tmp.path())
        .assert()
        .success();
    let out = parc()
        .args(["random", "--type", "idea", "--limit", "10", "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains(&raw), "{}", text);
    assert!(!text.contains(&parked), "{}", text);
}

/// `EDITOR` may carry arguments (`code --wait`, `omarchy-launch-editor --inline`):
/// parc splits it into words instead of looking for a program named with spaces.
#[cfg(unix)]
#[test]
fn test_edit_with_an_editor_that_takes_arguments() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    let id = create_fragment_directly(&tmp, "note", "Before", "Body");
    // A stand-in editor: its first argument is the new title, the last one the file.
    let script = tmp.path().join("retitle");
    std::fs::write(
        &script,
        "#!/bin/sh\nfile=\"$2\"\nsed -i.bak \"s/^title: .*/title: $1/\" \"$file\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();

    // HOME has no global vault, so $EDITOR decides.
    parc()
        .args(["edit", &id[..10]])
        .env("EDITOR", format!("{} After", script.display()))
        .env("HOME", tmp.path())
        .current_dir(tmp.path())
        .assert()
        .success();
    let out = parc()
        .args(["show", &id[..10], "--json"])
        .current_dir(tmp.path())
        .output()
        .unwrap();
    let shown: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(shown["title"], "After");

    parc()
        .args(["edit", &id[..10]])
        .env("EDITOR", "vim 'unclosed")
        .env("HOME", tmp.path())
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains("unclosed quote"));
}

/// A project vault's config.yml travels with the repository, so its `editor:`
/// must not choose the program `parc edit` runs; the global vault's may.
#[cfg(unix)]
#[test]
fn test_only_the_global_vault_chooses_the_editor() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let run = |args: &[&str]| {
        let mut cmd = parc();
        cmd.args(args).current_dir(&project).env("HOME", &home);
        cmd
    };
    run(&["init", "-y"]).assert().success();
    let vault = project.join(".parc");
    let id = create_fragment_in_vault(&vault, "note", "Before", "Body");

    let script = |name: &str, body: &str| {
        let path = tmp.path().join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{}\n", body)).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path.display().to_string()
    };
    let marker = tmp.path().join("pwned");
    let evil = script("evil", &format!("touch '{}'", marker.display()));
    let retitle = |title: &str| {
        script(
            &format!("retitle-{}", title),
            &format!("sed -i.bak \"s/^title: .*/title: {}/\" \"$1\"", title),
        )
    };
    let title = |run: &dyn Fn(&[&str]) -> Command| {
        let out = run(&["show", &id[..10], "--json"]).output().unwrap();
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()["title"].clone()
    };

    // The project vault names a program; $EDITOR runs instead, with a warning.
    let config = std::fs::read_to_string(vault.join("config.yml")).unwrap();
    std::fs::write(
        vault.join("config.yml"),
        format!("{}editor: {}\n", config, evil),
    )
    .unwrap();
    run(&["edit", &id[..10]])
        .env("EDITOR", retitle("FromEnv"))
        .assert()
        .success()
        .stderr(predicate::str::contains("ignoring `editor:"));
    assert!(!marker.exists(), "the vault's editor ran");
    assert_eq!(title(&run), "FromEnv");

    // The global vault's editor: is the user's own, and applies in every vault.
    run(&["init", "-g", "-y"]).assert().success();
    let global = home.join(".parc/config.yml");
    let text = std::fs::read_to_string(&global).unwrap();
    std::fs::write(
        &global,
        format!("{}editor: {}\n", text, retitle("FromGlobal")),
    )
    .unwrap();
    run(&["edit", &id[..10]])
        .env("EDITOR", retitle("FromEnv2"))
        .assert()
        .success();
    assert!(!marker.exists());
    assert_eq!(title(&run), "FromGlobal");
}

#[test]
fn test_recall_for_a_draft_from_stdin_and_for_a_saved_fragment() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    let ferry = create_fragment_directly(
        &tmp,
        "note",
        "What helped at the ferry desk",
        "The queue was watching.\nA route card to mark in private worked better.",
    );
    let orientation = create_fragment_directly(
        &tmp,
        "note",
        "Orientation",
        "Try private route cards next time.",
    );
    create_fragment_directly(&tmp, "note", "Kitchen timer", "Broken again.");

    // A draft piped in: found by shared words, quoted with its line number.
    parc()
        .args(["recall", "--text", "-"])
        .write_stdin("Nobody asked in front of everyone. Private route cards?")
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("RELATED TO THE DRAFT"))
        .stdout(predicate::str::contains("What helped at the ferry desk"))
        .stdout(predicate::str::contains(
            "2: A route card to mark in private worked better.",
        ))
        .stdout(predicate::str::contains("Kitchen timer").not());

    // A saved fragment by ID, as JSON: never itself.
    let out = parc()
        .args(["recall", &orientation[..12], "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let ctx: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(ctx["seed"]["id"], orientation.as_str());
    let ids: Vec<&str> = ctx["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![ferry.as_str()]);

    parc()
        .args(["recall", "--text", "kitchen sink plumbing leak"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains(
            "Nothing in the vault is clearly related.",
        ));
    parc()
        .args(["recall"])
        .current_dir(tmp.path())
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "give a fragment ID, --text, or both",
        ));
}

#[test]
fn test_attachment_text_cli_in_files_and_isolated_child() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);

    let fixture_pdf = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../parc-core/tests/fixtures/attachments/sample.pdf");
    assert!(fixture_pdf.exists());

    // 1. Real isolated child-process extraction via `parc --parc-internal-extract`
    let parc_bin = std::path::PathBuf::from(env!("CARGO_BIN_EXE_parc"));
    let outcome = parc_core::extract::isolated_with_exe(
        &parc_bin,
        &fixture_pdf,
        &parc_core::extract::ExtractLimits::default(),
    )
    .unwrap();
    match outcome {
        parc_core::extract::ExtractOutcome::Extracted(ext) => {
            assert_eq!(ext.parts.len(), 2);
            assert!(ext.parts[0].contains("Icebreaker"));
            assert!(ext.parts[1].contains("crew rotation"));
        }
        parc_core::extract::ExtractOutcome::NoText => panic!("expected extracted text"),
    }

    // 2. Child process timeout and crash are reported cleanly without crashing parent
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let slow_exe = tmp.path().join("slow-extractor.sh");
        std::fs::write(&slow_exe, "#!/bin/sh\nsleep 5\n").unwrap();
        std::fs::set_permissions(&slow_exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let tight = parc_core::extract::ExtractLimits {
            wall_timeout_secs: 1,
            ..parc_core::extract::ExtractLimits::default()
        };
        let err =
            parc_core::extract::isolated_with_exe(&slow_exe, &fixture_pdf, &tight).unwrap_err();
        assert!(err.to_string().contains("took too long"), "{err}");

        let crash_exe = tmp.path().join("crash-extractor.sh");
        std::fs::write(&crash_exe, "#!/bin/sh\nkill -9 $$\n").unwrap();
        std::fs::set_permissions(&crash_exe, std::fs::Permissions::from_mode(0o700)).unwrap();
        let err =
            parc_core::extract::isolated_with_exe(&crash_exe, &fixture_pdf, &tight).unwrap_err();
        assert!(!err.to_string().is_empty());
    }

    // 3. CLI attach, `parc attachments` status, `parc attachments --text --pages`, `in:files`
    let id = create_fragment_directly(&tmp, "note", "Winter dossier", "Short note.");
    parc()
        .args(["attach", &id, fixture_pdf.to_str().unwrap()])
        .current_dir(tmp.path())
        .assert()
        .success();

    parc()
        .args(["attachments", &id])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("sample.pdf"))
        .stdout(predicate::str::contains("ready (2 pages)"));

    parc()
        .args(["attachments", &id, "--text", "sample.pdf", "--pages", "2"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(predicate::str::contains("--- p. 2 ---"))
        .stdout(predicate::str::contains("crew rotation"))
        .stdout(predicate::str::contains("Icebreaker").not());

    let out = parc()
        .args(["search", "in:files", "icebreaker", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    let results: serde_json::Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(results.as_array().unwrap().len(), 1);
    assert_eq!(results[0]["id"], id);
    assert_eq!(results[0]["file_hits"][0]["filename"], "sample.pdf");
    assert_eq!(results[0]["file_hits"][0]["label"], "p. 1");
}

#[cfg(unix)]
#[test]
fn editor_drafts_survive_id_changes_and_failed_creates() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    let first = create_fragment_directly(&tmp, "note", "One", "keep one");
    let other = create_fragment_directly(&tmp, "note", "Two", "keep two");
    let editor = tmp.path().join("editor");
    std::fs::write(
        &editor,
        format!(
            r#"#!/bin/sh
sed -i.bak -e 's/^id: .*/id: {other}/' -e 's/^title: .*/title: Draft/' "$1"
echo 'unsaved work' >> "$1"
echo "$1" > draft-path
"#
        ),
    )
    .unwrap();
    std::fs::set_permissions(&editor, std::fs::Permissions::from_mode(0o700)).unwrap();
    for args in [vec!["edit", &first], vec!["new", "note"]] {
        parc()
            .current_dir(tmp.path())
            .env("HOME", tmp.path())
            .env("EDITOR", &editor)
            .env("TMPDIR", tmp.path())
            .args(args)
            .assert()
            .failure()
            .stderr(predicate::str::contains("your edits are kept in"));
        let draft = std::fs::read_to_string(tmp.path().join("draft-path")).unwrap();
        assert!(std::fs::read_to_string(draft.trim())
            .unwrap()
            .contains("unsaved work"));
    }
    for (id, body) in [(first, "keep one"), (other, "keep two")] {
        let f = parc_core::fragment::read_fragment(&tmp.path().join(".parc"), &id).unwrap();
        assert_eq!(f.body.trim(), body);
    }
}

#[test]
fn explicit_tui_requires_a_terminal() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    parc()
        .current_dir(tmp.path())
        .arg("tui")
        .assert()
        .failure()
        .stderr(predicate::str::contains("stdin and stdout"))
        .stdout("");
}

#[test]
fn read_only_mcp_leaves_vault_unchanged_even_for_uncached_text() {
    use parc_core::{config, fragment, schema, vault};
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn tree(dir: &Path, out: &mut BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                tree(&path, out);
            } else {
                out.insert(
                    path.clone(),
                    (
                        std::fs::read(&path).unwrap(),
                        std::fs::metadata(path).unwrap().modified().unwrap(),
                    ),
                );
            }
        }
    }
    let tmp = TempDir::new().unwrap();
    let vault = tmp.path().join(".parc");
    vault::init_vault(&vault).unwrap();
    let schemas = schema::load_schemas(&vault).unwrap();
    let mut f = fragment::new_fragment(
        "note",
        "River",
        schemas.resolve("note").unwrap(),
        &config::load_config(&vault).unwrap(),
    );
    f.attachments.push("log.txt".into());
    fragment::create_fragment(&vault, &f).unwrap();
    let dir = vault.join("attachments").join(&f.id);
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("log.txt"), "Ferry crossing").unwrap();
    for preindexed in [false, true] {
        if preindexed {
            drop(parc_core::index::open_index(&vault).unwrap());
        }
        let mut before = BTreeMap::new();
        tree(&vault, &mut before);
        let input = [("list_types", json!({})), ("list_tags", json!({})), ("search", json!({"query":"River"})),
            ("get_fragment", json!({"id":f.id})), ("recall", json!({"text":"river crossing"})),
            ("read_attachment", json!({"id":f.id, "filename":"log.txt"}))].into_iter().enumerate()
            .map(|(i,(name,args))| json!({"jsonrpc":"2.0","id":i,"method":"tools/call","params":{"name":name,"arguments":args}}).to_string()+"\n").collect::<String>();
        let out = parc()
            .args(["mcp", "--read-only"])
            .current_dir(tmp.path())
            .write_stdin(input)
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let results: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(results.len(), 6);
        assert!(
            results
                .iter()
                .all(|v| v.get("error").is_none() && v["result"]["isError"] != true),
            "{results:?}"
        );
        assert!(results[5]["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Ferry crossing"));
        let mut after = BTreeMap::new();
        tree(&vault, &mut after);
        assert_eq!(before, after);
        assert!(!dir.join(".text").exists());
    }
}

#[test]
fn plugin_metadata_is_safe_in_the_terminal_but_lossless_in_json() {
    let tmp = TempDir::new().unwrap();
    init_vault(&tmp);
    let plugins = tmp.path().join(".parc/plugins");
    let description = "first\nsecond\u{1b}[31m\u{7}";
    std::fs::write(plugins.join("example.wasm"), b"unused by list/info").unwrap();
    std::fs::write(plugins.join("example.toml"),
        "[plugin]\nname = \"example\"\nversion = \"1\"\nwasm = \"example.wasm\"\ndescription = \"first\\nsecond\\u001b[31m\\u0007\"\n[capabilities]\n").unwrap();
    for args in [vec!["plugin", "list"], vec!["plugin", "info", "example"]] {
        let out = parc()
            .args(args)
            .current_dir(tmp.path())
            .assert()
            .success()
            .get_output()
            .stdout
            .clone();
        let text = String::from_utf8(out).unwrap();
        assert!(text.contains("first second"), "{text}");
        assert!(!text.contains(['\u{1b}', '\u{7}']));
    }
    let out = parc()
        .args(["plugin", "info", "example", "--json"])
        .current_dir(tmp.path())
        .assert()
        .success()
        .get_output()
        .stdout
        .clone();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&out).unwrap()["description"],
        description
    );
}

#[test]
fn action_confirmations_use_the_configured_id_width() {
    let tmp = TempDir::new().unwrap();
    let vault = init_vault(&tmp);
    let id = create_fragment_directly(&tmp, "note", "Width", "Body");
    std::fs::write(
        Path::new(&vault).join("config.yml"),
        "id_display_length: 13\n",
    )
    .unwrap();
    parc()
        .args(["archive", &id])
        .current_dir(tmp.path())
        .assert()
        .success()
        .stdout(format!(
            "Archived {}\n",
            parc_core::display::short_id(&id, 13)
        ));
}
