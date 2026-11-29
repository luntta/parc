use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

static WIKI_LINK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[\[([^\]\|]+?)(?:\|([^\]]+?))?\]\]").unwrap());

static ULID_PREFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[0-9A-Za-z]{4,}$").unwrap());

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WikiLink {
    pub target: String,
    pub display_text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FragmentRef {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveOutcome {
    Unique(String),
    Ambiguous(Vec<String>),
    None,
}

/// Parse wiki-links from Markdown body, ignoring code blocks and inline code.
/// Supports `[[id-prefix]]` and `[[id-prefix|display text]]`. An attachment
/// embed (`![[attach:file]]`) is not a link.
pub fn parse_wiki_links(body: &str) -> Vec<WikiLink> {
    wiki_link_offsets(body)
        .into_iter()
        .map(|(link, _)| link)
        .collect()
}

/// First real occurrence of each wiki target, with a byte offset into this body.
pub(crate) fn wiki_link_offsets(body: &str) -> Vec<(WikiLink, usize)> {
    let code_ranges = crate::markdown::code_ranges(body);

    let mut seen = HashSet::new();
    let mut links = Vec::new();

    for cap in WIKI_LINK_RE.captures_iter(body) {
        let m = cap.get(0).unwrap();
        if code_ranges.iter().any(|r| r.contains(&m.start())) {
            continue;
        }

        let target = cap[1].trim().to_string();
        if target.is_empty() || is_attachment_ref(&target) {
            continue;
        }
        if seen.insert(target.to_uppercase()) {
            let display_text = cap.get(2).map(|m| m.as_str().trim().to_string());
            links.push((
                WikiLink {
                    target,
                    display_text,
                },
                m.start(),
            ));
        }
    }

    links
}

fn is_attachment_ref(target: &str) -> bool {
    target
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("attach:"))
}

/// Resolve a wiki-link target against known fragment IDs and titles.
///
/// Resolution order is ULID prefix, exact title, then unique title prefix.
pub fn resolve_link_target(target: &str, candidates: &[FragmentRef]) -> ResolveOutcome {
    let target = target.trim();
    if target.is_empty() {
        return ResolveOutcome::None;
    }

    if ULID_PREFIX_RE.is_match(target) {
        let upper = target.to_uppercase();
        let matches: Vec<String> = candidates
            .iter()
            .filter(|candidate| candidate.id.starts_with(&upper))
            .map(|candidate| candidate.id.clone())
            .collect();
        match matches.len() {
            0 => {}
            1 => return ResolveOutcome::Unique(matches[0].clone()),
            _ => return ResolveOutcome::Ambiguous(matches),
        }
    }

    let folded = target.to_lowercase();
    let exact: Vec<String> = candidates
        .iter()
        .filter(|candidate| candidate.title.to_lowercase() == folded)
        .map(|candidate| candidate.id.clone())
        .collect();
    match exact.len() {
        1 => return ResolveOutcome::Unique(exact[0].clone()),
        n if n > 1 => return ResolveOutcome::Ambiguous(exact),
        _ => {}
    }

    let prefix: Vec<String> = candidates
        .iter()
        .filter(|candidate| candidate.title.to_lowercase().starts_with(&folded))
        .map(|candidate| candidate.id.clone())
        .collect();
    match prefix.len() {
        0 => ResolveOutcome::None,
        1 => ResolveOutcome::Unique(prefix[0].clone()),
        _ => ResolveOutcome::Ambiguous(prefix),
    }
}

/// Resolves many link targets against one set of fragments. Each answer matches
/// [`resolve_link_target`] (ambiguous matches may come in a different order),
/// but a lookup is a binary search instead of a scan of every candidate, so
/// re-resolving every link in a large vault stays cheap. Build one per batch.
pub struct LinkResolver {
    /// Candidate IDs, sorted.
    ids: Vec<String>,
    /// `(lowercased title, id)`, sorted.
    titles: Vec<(String, String)>,
}

impl LinkResolver {
    pub fn new(candidates: impl IntoIterator<Item = FragmentRef>) -> Self {
        let mut ids = Vec::new();
        let mut titles = Vec::new();
        for candidate in candidates {
            titles.push((candidate.title.to_lowercase(), candidate.id.clone()));
            ids.push(candidate.id);
        }
        ids.sort();
        titles.sort();
        Self { ids, titles }
    }

    pub fn resolve(&self, target: &str) -> ResolveOutcome {
        let target = target.trim();
        if target.is_empty() {
            return ResolveOutcome::None;
        }

        if ULID_PREFIX_RE.is_match(target) {
            let upper = target.to_uppercase();
            let start = self.ids.partition_point(|id| id.as_str() < upper.as_str());
            let matches: Vec<String> = self.ids[start..]
                .iter()
                .take_while(|id| id.starts_with(&upper))
                .cloned()
                .collect();
            match matches.len() {
                0 => {}
                1 => return ResolveOutcome::Unique(matches[0].clone()),
                _ => return ResolveOutcome::Ambiguous(matches),
            }
        }

        let folded = target.to_lowercase();
        let start = self
            .titles
            .partition_point(|(title, _)| title.as_str() < folded.as_str());
        let exact: Vec<String> = self.titles[start..]
            .iter()
            .take_while(|(title, _)| *title == folded)
            .map(|(_, id)| id.clone())
            .collect();
        match exact.len() {
            0 => {}
            1 => return ResolveOutcome::Unique(exact[0].clone()),
            _ => return ResolveOutcome::Ambiguous(exact),
        }

        // Titles that start with `folded` sort contiguously from `start`.
        let prefix: Vec<String> = self.titles[start..]
            .iter()
            .take_while(|(title, _)| title.starts_with(&folded))
            .map(|(_, id)| id.clone())
            .collect();
        match prefix.len() {
            0 => ResolveOutcome::None,
            1 => ResolveOutcome::Unique(prefix[0].clone()),
            _ => ResolveOutcome::Ambiguous(prefix),
        }
    }

    /// The single fragment `target` names, if it names exactly one.
    pub fn unique(&self, target: &str) -> Option<String> {
        match self.resolve(target) {
            ResolveOutcome::Unique(id) => Some(id),
            ResolveOutcome::Ambiguous(_) | ResolveOutcome::None => None,
        }
    }
}

/// Merge frontmatter links with wiki-links extracted from the body.
/// Frontmatter links come first. Deduplicates by uppercase comparison.
/// `resolve_fn` maps a target string to an optional full ID.
pub fn merge_links<F>(
    frontmatter_links: &[String],
    body_links: &[WikiLink],
    resolve_fn: F,
) -> Vec<String>
where
    F: Fn(&str) -> Option<String>,
{
    let mut seen = HashSet::new();
    let mut result = Vec::new();

    for link in frontmatter_links {
        let upper = link.to_uppercase();
        if seen.insert(upper) {
            result.push(link.clone());
        }
    }

    for wl in body_links {
        if let Some(full_id) = resolve_fn(&wl.target) {
            let upper = full_id.to_uppercase();
            if seen.insert(upper) {
                result.push(full_id);
            }
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple_link() {
        let links = parse_wiki_links("See [[01JQ7V4Y]] for details.");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "01JQ7V4Y");
        assert_eq!(links[0].display_text, None);
    }

    #[test]
    fn test_link_with_display_text() {
        let links = parse_wiki_links("See [[01JQ7V4Y|Decision about SQLite]] for details.");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "01JQ7V4Y");
        assert_eq!(
            links[0].display_text,
            Some("Decision about SQLite".to_string())
        );
    }

    #[test]
    fn test_multiple_links() {
        let links = parse_wiki_links("Link [[AAA]] and [[BBB|text]] here.");
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].target, "AAA");
        assert_eq!(links[1].target, "BBB");
    }

    #[test]
    fn test_ignore_code_block() {
        let md = "Normal [[VISIBLE]] text\n\n```\n[[IGNORED]] in code\n```\n";
        let links = parse_wiki_links(md);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "VISIBLE");
    }

    #[test]
    fn test_ignore_inline_code() {
        let links = parse_wiki_links("Normal [[VISIBLE]] and `[[IGNORED]]` code.");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "VISIBLE");
    }

    #[test]
    fn attachment_embeds_are_not_links() {
        let links = parse_wiki_links("See ![[attach:report.pdf]], [[ATTACH:a.png|a]] and [[AAA]].");
        let targets: Vec<&str> = links.iter().map(|l| l.target.as_str()).collect();
        assert_eq!(targets, vec!["AAA"]);
    }

    #[test]
    fn tilde_fences_and_stray_backticks() {
        let md = "A 5` stray tick, then [[AAA]].\n\n~~~\n[[IGNORED]]\n~~~\n[[BBB]]";
        let targets: Vec<String> = parse_wiki_links(md).into_iter().map(|l| l.target).collect();
        assert_eq!(targets, vec!["AAA", "BBB"]);
    }

    #[test]
    fn test_empty_link_ignored() {
        let links = parse_wiki_links("Empty [[]] link.");
        assert_eq!(links.len(), 0);
    }

    #[test]
    fn test_dedup_same_target() {
        let links = parse_wiki_links("Link [[AAA]] and again [[AAA|other text]].");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "AAA");
    }

    #[test]
    fn test_dedup_case_insensitive() {
        let links = parse_wiki_links("Link [[aaa]] and [[AAA]].");
        assert_eq!(links.len(), 1);
    }

    #[test]
    fn test_merge_links() {
        let fm = vec!["FULL_ID_A".to_string(), "FULL_ID_B".to_string()];
        let body = vec![
            WikiLink {
                target: "PREFIX_C".to_string(),
                display_text: None,
            },
            WikiLink {
                target: "PREFIX_A".to_string(),
                display_text: None,
            },
        ];
        let merged = merge_links(&fm, &body, |prefix| match prefix {
            "PREFIX_C" => Some("FULL_ID_C".to_string()),
            "PREFIX_A" => Some("FULL_ID_A".to_string()),
            _ => None,
        });
        assert_eq!(merged, vec!["FULL_ID_A", "FULL_ID_B", "FULL_ID_C"]);
    }

    #[test]
    fn test_merge_links_unresolvable_skipped() {
        let fm = vec!["FULL_ID_A".to_string()];
        let body = vec![WikiLink {
            target: "UNKNOWN".to_string(),
            display_text: None,
        }];
        let merged = merge_links(&fm, &body, |_| None);
        assert_eq!(merged, vec!["FULL_ID_A"]);
    }

    #[test]
    fn test_resolve_link_target_id_prefix() {
        let candidates = vec![
            FragmentRef {
                id: "01JQ7V3XKP5GQZ2N8R6T1WBMVH".to_string(),
                title: "Auth refactor".to_string(),
            },
            FragmentRef {
                id: "01JQ7V4YAB1234567890ABCDEF".to_string(),
                title: "Database notes".to_string(),
            },
        ];

        assert_eq!(
            resolve_link_target("01jq7v3x", &candidates),
            ResolveOutcome::Unique("01JQ7V3XKP5GQZ2N8R6T1WBMVH".to_string())
        );
        assert!(matches!(
            resolve_link_target("01JQ7V", &candidates),
            ResolveOutcome::Ambiguous(matches) if matches.len() == 2
        ));
    }

    #[test]
    fn test_resolve_link_target_title_exact_and_prefix() {
        let candidates = vec![
            FragmentRef {
                id: "01JQ7V3XKP5GQZ2N8R6T1WBMVH".to_string(),
                title: "Auth refactor".to_string(),
            },
            FragmentRef {
                id: "01JQ7V4YAB1234567890ABCDEF".to_string(),
                title: "Database notes".to_string(),
            },
        ];

        assert_eq!(
            resolve_link_target("auth REFACTOR", &candidates),
            ResolveOutcome::Unique("01JQ7V3XKP5GQZ2N8R6T1WBMVH".to_string())
        );
        assert_eq!(
            resolve_link_target("Database", &candidates),
            ResolveOutcome::Unique("01JQ7V4YAB1234567890ABCDEF".to_string())
        );
        assert_eq!(
            resolve_link_target("notes", &candidates),
            ResolveOutcome::None
        );
    }

    #[test]
    fn test_link_resolver_matches_resolve_link_target() {
        let candidates: Vec<FragmentRef> = [
            ("01JQ7V3XKP5GQZ2N8R6T1WBMVH", "Auth refactor"),
            ("01JQ7V4YAB1234567890ABCDEF", "Database notes"),
            ("01JQ7V4YZZ1234567890ABCDEF", "Database"),
            ("01JQ8A0000000000000000000A", "Dup"),
            ("01JQ8A0000000000000000000B", "dup"),
            ("01JQ8B0000000000000000000C", "Auth"),
            ("01JQ8C0000000000000000000D", "ffff note"),
            ("01JQ8D0000000000000000000E", "Ünïcode Title"),
        ]
        .iter()
        .map(|(id, title)| FragmentRef {
            id: id.to_string(),
            title: title.to_string(),
        })
        .collect();
        let resolver = LinkResolver::new(candidates.clone());

        let normalize = |outcome: ResolveOutcome| match outcome {
            ResolveOutcome::Ambiguous(mut ids) => {
                ids.sort();
                ResolveOutcome::Ambiguous(ids)
            }
            other => other,
        };
        for target in [
            "",
            "  ",
            "01jq7v3x",
            "01JQ7V",
            "01JQ7V4Y",
            "01JQ7V4YZ",
            "01JQ8A",
            "01JQ9",
            "auth",
            "Auth ",
            "auth r",
            "Database",
            "database n",
            "data",
            "dup",
            "DUP",
            "ffff",
            "ffff n",
            "ünïcode",
            "ÜNÏCODE TITLE",
            "nothing",
            "zzzz",
        ] {
            assert_eq!(
                normalize(resolver.resolve(target)),
                normalize(resolve_link_target(target, &candidates)),
                "target {target:?}"
            );
        }
    }
}
