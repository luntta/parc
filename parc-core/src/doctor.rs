use std::collections::HashSet;
use std::path::Path;

use crate::attachment;
use crate::error::ParcError;
use crate::fragment::{self, Fragment};
use crate::link;
use crate::schema::{load_schemas, SchemaRegistry};

#[derive(Debug)]
pub enum DoctorFinding {
    BrokenLink {
        source_id: String,
        source_title: String,
        target_ref: String,
    },
    AmbiguousLink {
        source_id: String,
        source_title: String,
        target_ref: String,
        matches: Vec<String>,
    },
    OrphanFragment {
        id: String,
        title: String,
    },
    SchemaViolation {
        id: String,
        title: String,
        message: String,
    },
    AttachmentMismatch {
        fragment_id: String,
        detail: String,
    },
    VaultSizeWarning {
        total_bytes: u64,
    },
    PluginIssue {
        plugin_name: String,
        detail: String,
    },
    /// A file in `fragments/` that can't be read as a fragment, so it is not
    /// in the index and no other check sees it.
    UnreadableFragment {
        file_name: String,
        reason: String,
    },
}

#[derive(Debug)]
pub struct DoctorReport {
    pub findings: Vec<DoctorFinding>,
    pub fragments_checked: usize,
}

impl DoctorReport {
    pub fn is_healthy(&self) -> bool {
        self.findings.is_empty()
    }
}

/// How many of `sorted_ids` start with `prefix` (case-insensitive), found by
/// binary search rather than a scan: 0, 1, or 2 for "several".
fn ids_with_prefix<'a>(sorted_ids: &'a [String], prefix: &str) -> (usize, Option<&'a String>) {
    let upper = prefix.to_uppercase();
    let from = sorted_ids.partition_point(|id| id.as_str() < upper.as_str());
    let mut matching = sorted_ids[from..]
        .iter()
        .take_while(|id| id.starts_with(&upper));
    let first = matching.next();
    (first.map_or(0, |_| 1 + matching.take(1).count()), first)
}

/// The fragments' IDs and titles, for resolving body wiki-links in one pass
/// (a binary search per link, not a scan of every fragment).
fn resolver(fragments: &[Fragment]) -> link::LinkResolver {
    link::LinkResolver::new(fragments.iter().map(|fragment| link::FragmentRef {
        id: fragment.id.clone(),
        title: fragment.title.clone(),
    }))
}

/// `ids`, sorted for [`ids_with_prefix`].
fn sorted(ids: &[String]) -> Vec<String> {
    let mut ids = ids.to_vec();
    ids.sort();
    ids
}

/// Check for broken links: frontmatter links and body wiki-links
/// that reference non-existent fragment IDs.
pub fn check_broken_links(fragments: &[Fragment], all_ids: &[String]) -> Vec<DoctorFinding> {
    let mut findings = Vec::new();
    let resolver = resolver(fragments);
    let all_ids = sorted(all_ids);

    for frag in fragments {
        // Check frontmatter links
        for link_id in &frag.links {
            let found = ids_with_prefix(&all_ids, link_id).0 > 0;
            if !found {
                findings.push(DoctorFinding::BrokenLink {
                    source_id: frag.id.clone(),
                    source_title: frag.title.clone(),
                    target_ref: link_id.clone(),
                });
            }
        }

        // Check body wiki-links
        let wiki_links = link::parse_wiki_links(&frag.body);
        for wl in &wiki_links {
            match resolver.resolve(&wl.target) {
                link::ResolveOutcome::Unique(_) => {}
                link::ResolveOutcome::Ambiguous(matches) => {
                    findings.push(DoctorFinding::AmbiguousLink {
                        source_id: frag.id.clone(),
                        source_title: frag.title.clone(),
                        target_ref: format!("[[{}]]", wl.target),
                        matches,
                    });
                }
                link::ResolveOutcome::None => findings.push(DoctorFinding::BrokenLink {
                    source_id: frag.id.clone(),
                    source_title: frag.title.clone(),
                    target_ref: format!("[[{}]]", wl.target),
                }),
            }
        }
    }

    findings
}

/// Check for orphan fragments: fragments with no inbound or outbound links.
pub fn check_orphans(fragments: &[Fragment], all_ids: &[String]) -> Vec<DoctorFinding> {
    use std::collections::HashSet;

    // Build set of all IDs that participate in any link relationship
    let mut linked_ids = HashSet::new();
    let resolver = resolver(fragments);
    let all_ids = sorted(all_ids);

    for frag in fragments {
        // Outbound frontmatter links
        for link_id in &frag.links {
            if let (1, Some(target)) = ids_with_prefix(&all_ids, link_id) {
                linked_ids.insert(frag.id.clone());
                linked_ids.insert(target.clone());
            }
        }

        // Outbound body wiki-links
        let wiki_links = link::parse_wiki_links(&frag.body);
        for wl in &wiki_links {
            if let link::ResolveOutcome::Unique(target_id) = resolver.resolve(&wl.target) {
                linked_ids.insert(frag.id.clone());
                linked_ids.insert(target_id);
            }
        }
    }

    fragments
        .iter()
        .filter(|f| !linked_ids.contains(&f.id))
        .map(|f| DoctorFinding::OrphanFragment {
            id: f.id.clone(),
            title: f.title.clone(),
        })
        .collect()
}

/// Check for schema violations.
pub fn check_schema_violations(
    fragments: &[Fragment],
    schemas: &SchemaRegistry,
) -> Vec<DoctorFinding> {
    let mut findings = Vec::new();

    for frag in fragments {
        if let Some(schema) = schemas.resolve(&frag.fragment_type) {
            if let Err(e) = fragment::validate_fragment(frag, schema) {
                findings.push(DoctorFinding::SchemaViolation {
                    id: frag.id.clone(),
                    title: frag.title.clone(),
                    message: e.to_string(),
                });
            }
        }
    }

    findings
}

/// Check for attachment mismatches.
pub fn check_attachments(vault: &Path, fragments: &[Fragment]) -> Vec<DoctorFinding> {
    let mut findings = Vec::new();
    let mut referenced_dirs = HashSet::new();

    // A symlinked attachments/ folder leads outside the vault; nothing in parc follows it.
    if let Err(err) = crate::secure_fs::real_dir(vault, &["attachments"]) {
        findings.push(DoctorFinding::AttachmentMismatch {
            fragment_id: String::new(),
            detail: format!("{err}; parc won't read or write attachments there"),
        });
        return findings;
    }

    for frag in fragments {
        let attach_dir = match attachment::attachment_dir(vault, &frag.id) {
            Ok(dir) => dir,
            Err(err) => {
                findings.push(DoctorFinding::AttachmentMismatch {
                    fragment_id: frag.id.clone(),
                    detail: format!("{err}; parc won't read or write attachments there"),
                });
                continue;
            }
        };

        // Check frontmatter attachments have corresponding files
        for filename in &frag.attachments {
            let file_path = attach_dir.join(filename);
            if !file_path.exists() {
                findings.push(DoctorFinding::AttachmentMismatch {
                    fragment_id: frag.id.clone(),
                    detail: format!(
                        "frontmatter lists '{}' but file not found on disk",
                        filename
                    ),
                });
            }
        }

        // Check body ![[attach:...]] refs have corresponding files
        let body_refs = attachment::parse_attachment_refs(&frag.body);
        for aref in &body_refs {
            let file_path = attach_dir.join(&aref.filename);
            if !file_path.exists() && !frag.attachments.contains(&aref.filename) {
                findings.push(DoctorFinding::AttachmentMismatch {
                    fragment_id: frag.id.clone(),
                    detail: format!(
                        "body references ![[attach:{}]] but file not found",
                        aref.filename
                    ),
                });
            }
        }

        // Check for files on disk not referenced in frontmatter
        if attach_dir.is_dir() {
            referenced_dirs.insert(frag.id.clone());
            if let Ok(entries) = std::fs::read_dir(&attach_dir) {
                for entry in entries.flatten() {
                    if let Some(name) = entry.path().file_name().and_then(|n| n.to_str()) {
                        if name == attachment::TEXT_SIDECAR_DIR {
                            continue;
                        }
                        if !frag.attachments.contains(&name.to_string()) {
                            findings.push(DoctorFinding::AttachmentMismatch {
                                fragment_id: frag.id.clone(),
                                detail: format!(
                                    "file '{}' on disk but not listed in frontmatter",
                                    name
                                ),
                            });
                        }
                    }
                }
            }
        }
    }

    // Check for attachment directories belonging to non-existent fragments
    // (trashed fragments keep their attachments until purged, so restore works).
    let fragment_ids: HashSet<&str> = fragments.iter().map(|f| f.id.as_str()).collect();
    let trash_dir = crate::secure_fs::real_dir(vault, &["trash"]).ok();
    let Ok(attachments_dir) = crate::secure_fs::real_dir(vault, &["attachments"]) else {
        return findings;
    };
    if attachments_dir.is_dir() {
        if let Ok(entries) = std::fs::read_dir(&attachments_dir) {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    if let Some(dir_name) = entry.file_name().to_str() {
                        let in_trash = trash_dir.as_ref().is_some_and(|d| {
                            std::fs::symlink_metadata(d.join(format!("{dir_name}.md")))
                                .is_ok_and(|m| m.is_file())
                        });
                        if !fragment_ids.contains(dir_name) && !in_trash {
                            findings.push(DoctorFinding::AttachmentMismatch {
                                fragment_id: dir_name.to_string(),
                                detail: "attachment directory exists but fragment not found"
                                    .to_string(),
                            });
                        }
                    }
                }
            }
        }
    }

    findings
}

/// Check vault total size.
pub fn check_vault_size(vault: &Path) -> Vec<DoctorFinding> {
    const WARN_THRESHOLD: u64 = 500 * 1024 * 1024; // 500 MB

    let total = dir_size(vault);
    if total > WARN_THRESHOLD {
        vec![DoctorFinding::VaultSizeWarning { total_bytes: total }]
    } else {
        Vec::new()
    }
}

fn dir_size(path: &Path) -> u64 {
    let mut total = 0;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                total += dir_size(&path);
            } else if let Ok(meta) = std::fs::symlink_metadata(&path) {
                total += meta.len();
            }
        }
    }
    total
}

/// Check plugin manifests for issues.
pub fn check_plugins(vault: &Path) -> Vec<DoctorFinding> {
    let mut findings = Vec::new();
    let Ok(plugins_dir) = crate::secure_fs::real_dir(vault, &["plugins"]) else {
        return findings;
    };

    let entries = match std::fs::read_dir(&plugins_dir) {
        Ok(entries) => entries,
        Err(_) => return findings,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        let fallback_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown")
            .to_string();

        match std::fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                findings.push(DoctorFinding::PluginIssue {
                    plugin_name: fallback_name,
                    detail: "manifest is a symlink".to_string(),
                });
                continue;
            }
            Ok(_) => {}
            Err(e) => {
                findings.push(DoctorFinding::PluginIssue {
                    plugin_name: fallback_name,
                    detail: format!("failed to inspect manifest: {}", e),
                });
                continue;
            }
        }

        let manifest = match crate::plugin::load_manifest(&path) {
            Ok(manifest) => manifest,
            Err(e) => {
                findings.push(DoctorFinding::PluginIssue {
                    plugin_name: fallback_name,
                    detail: e.to_string(),
                });
                continue;
            }
        };

        if let Err(e) = crate::plugin::validate_manifest(&manifest, vault) {
            findings.push(DoctorFinding::PluginIssue {
                plugin_name: manifest.plugin.name,
                detail: e.to_string(),
            });
        }
    }

    findings
}

/// Run all checks and return a combined report.
pub fn run_doctor(vault: &Path) -> Result<DoctorReport, ParcError> {
    // Every .md file, so a copy such as `<id>.sync-conflict-….md` is reported.
    let all_ids = fragment::list_fragment_file_stems(vault)?;
    let schemas = load_schemas(vault)?;

    // Load all fragments; report the ones that can't be loaded.
    let mut fragments = Vec::new();
    let mut findings = Vec::new();
    for id in &all_ids {
        let path = crate::secure_fs::real_dir(vault, &["fragments"])?.join(format!("{}.md", id));
        let reason = match crate::secure_fs::read_regular(&path) {
            Ok(bytes) => match fragment::parse_fragment_file(id, &bytes) {
                Ok(frag) => {
                    fragments.push(frag);
                    continue;
                }
                Err(e) => e.to_string(),
            },
            Err(e) => format!("could not read the file: {}", e),
        };
        findings.push(DoctorFinding::UnreadableFragment {
            file_name: format!("{}.md", id),
            reason,
        });
    }

    let fragments_checked = fragments.len();

    findings.extend(check_broken_links(&fragments, &all_ids));
    findings.extend(check_schema_violations(&fragments, &schemas));
    findings.extend(check_orphans(&fragments, &all_ids));
    findings.extend(check_attachments(vault, &fragments));
    findings.extend(check_vault_size(vault));
    findings.extend(check_plugins(vault));

    Ok(DoctorReport {
        findings,
        fragments_checked,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fragment::new_id;
    use chrono::Utc;
    use std::collections::BTreeMap;

    fn make_fragment(title: &str, body: &str) -> Fragment {
        Fragment {
            id: new_id(),
            fragment_type: "note".to_string(),
            title: title.to_string(),
            tags: Vec::new(),
            links: Vec::new(),
            attachments: Vec::new(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
            created_by: None,
            extra_fields: BTreeMap::new(),
            body: body.to_string(),
        }
    }

    #[test]
    fn test_broken_frontmatter_link() {
        let mut frag = make_fragment("Test", "Body");
        frag.links = vec!["NONEXISTENT".to_string()];
        let all_ids = vec![frag.id.clone()];

        let findings = check_broken_links(&[frag], &all_ids);
        assert_eq!(findings.len(), 1);
        assert!(
            matches!(&findings[0], DoctorFinding::BrokenLink { target_ref, .. } if target_ref == "NONEXISTENT")
        );
    }

    #[test]
    fn test_broken_body_link() {
        let frag = make_fragment("Test", "See [[DEADBEEF]] for details.");
        let all_ids = vec![frag.id.clone()];

        let findings = check_broken_links(&[frag], &all_ids);
        assert_eq!(findings.len(), 1);
        assert!(
            matches!(&findings[0], DoctorFinding::BrokenLink { target_ref, .. } if target_ref == "[[DEADBEEF]]")
        );
    }

    #[test]
    fn test_no_broken_links() {
        let frag_a = make_fragment("A", "Body");
        let mut frag_b = make_fragment("B", "Body");
        frag_b.links = vec![frag_a.id.clone()];
        let all_ids = vec![frag_a.id.clone(), frag_b.id.clone()];

        let findings = check_broken_links(&[frag_a, frag_b], &all_ids);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_title_wiki_link_is_not_broken() {
        let frag_a = make_fragment("Auth refactor", "Body");
        let frag_b = make_fragment("B", "See [[Auth refactor]].");
        let all_ids = vec![frag_a.id.clone(), frag_b.id.clone()];

        let findings = check_broken_links(&[frag_a, frag_b], &all_ids);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_ambiguous_title_wiki_link() {
        let frag_a = make_fragment("Auth refactor", "Body");
        let frag_b = make_fragment("Auth rewrite", "Body");
        let frag_c = make_fragment("C", "See [[Auth]].");
        let all_ids = vec![frag_a.id.clone(), frag_b.id.clone(), frag_c.id.clone()];

        let findings = check_broken_links(&[frag_a, frag_b, frag_c], &all_ids);
        assert_eq!(findings.len(), 1);
        assert!(matches!(
            &findings[0],
            DoctorFinding::AmbiguousLink { target_ref, matches, .. }
                if target_ref == "[[Auth]]" && matches.len() == 2
        ));
    }

    #[test]
    fn test_orphan_detection() {
        let frag_a = make_fragment("Orphan", "No links");
        let frag_b = make_fragment("B", "Body");
        let mut frag_c = make_fragment("C", "Body");
        frag_c.links = vec![frag_b.id.clone()];
        let all_ids = vec![frag_a.id.clone(), frag_b.id.clone(), frag_c.id.clone()];

        let findings = check_orphans(&[frag_a.clone(), frag_b, frag_c], &all_ids);
        assert_eq!(findings.len(), 1);
        assert!(
            matches!(&findings[0], DoctorFinding::OrphanFragment { id, .. } if id == &frag_a.id)
        );
    }

    #[test]
    fn test_title_wiki_link_counts_for_orphan_detection() {
        let frag_a = make_fragment("Auth refactor", "Body");
        let frag_b = make_fragment("B", "See [[Auth refactor]].");
        let all_ids = vec![frag_a.id.clone(), frag_b.id.clone()];

        let findings = check_orphans(&[frag_a, frag_b], &all_ids);
        assert!(findings.is_empty());
    }

    #[test]
    fn test_run_doctor_healthy() {
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = tmp.path().join(".parc");
        crate::vault::init_vault(&vault).unwrap();

        let mut frag_a = make_fragment("A", "See [[placeholder]].");
        let mut frag_b = make_fragment("B", "Body");
        // Make them link to each other via frontmatter
        frag_a.links = vec![frag_b.id.clone()];
        frag_b.links = vec![frag_a.id.clone()];
        // Fix body link to point to B
        frag_a.body = format!("See [[{}]].", frag_b.id);

        fragment::create_fragment(&vault, &frag_a).unwrap();
        fragment::create_fragment(&vault, &frag_b).unwrap();

        let report = run_doctor(&vault).unwrap();
        assert_eq!(report.fragments_checked, 2);
        // No broken links or schema violations; both linked so no orphans
        let non_orphan_findings: Vec<_> = report
            .findings
            .iter()
            .filter(|f| !matches!(f, DoctorFinding::OrphanFragment { .. }))
            .collect();
        assert!(non_orphan_findings.is_empty());
    }

    #[test]
    fn test_run_doctor_reports_unreadable_fragments() {
        let tmp = tempfile::TempDir::new().unwrap();
        let vault = tmp.path().join(".parc");
        crate::vault::init_vault(&vault).unwrap();

        let good = make_fragment("Good", "Body");
        fragment::create_fragment(&vault, &good).unwrap();
        let broken = new_id();
        std::fs::write(
            vault.join("fragments").join(format!("{}.md", broken)),
            "no frontmatter",
        )
        .unwrap();
        let not_utf8 = new_id();
        std::fs::write(
            vault.join("fragments").join(format!("{}.md", not_utf8)),
            [0xff, 0xfe],
        )
        .unwrap();

        let report = run_doctor(&vault).unwrap();
        assert_eq!(report.fragments_checked, 1);
        let mut unreadable: Vec<&str> = report
            .findings
            .iter()
            .filter_map(|f| match f {
                DoctorFinding::UnreadableFragment { file_name, .. } => Some(file_name.as_str()),
                _ => None,
            })
            .collect();
        unreadable.sort();
        let mut expected = vec![format!("{}.md", broken), format!("{}.md", not_utf8)];
        expected.sort();
        assert_eq!(unreadable, expected);
    }
}
