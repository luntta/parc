//! A standalone reading copy, not a vault backup. Only the saved snapshot's
//! title and body are included; another fragment contributes at most its title.
use super::html_escape;
use crate::{
    error::ParcError,
    fragment, index,
    link::{FragmentRef, LinkResolver},
};
use comrak::{nodes::NodeValue, Arena, Options};
use std::{collections::HashMap, path::Path};

pub fn saved_html(
    vault: &Path,
    id: &str,
    expected_revision: &str,
) -> Result<(String, String), ParcError> {
    let (f, revision) = fragment::read_with_revision(vault, id)?;
    if revision != expected_revision {
        return Err(ParcError::RevisionConflict {
            updated_at: f.updated_at.to_rfc3339(),
            revision,
        });
    }
    let refs = if f.body.contains("[[") {
        index::fragment_refs(&index::open_index(vault)?)?
    } else {
        vec![]
    };
    let title = if f.title.trim().is_empty() {
        f.id
    } else {
        f.title
    };
    let html = render(&title, &f.body, refs)?;
    Ok((title, html))
}

fn keep_label<'a>(node: comrak::nodes::Node<'a>) {
    while let Some(child) = node.first_child() {
        node.insert_before(child);
    }
    node.detach();
}

fn render(title: &str, body: &str, refs: Vec<FragmentRef>) -> Result<String, ParcError> {
    let resolver = LinkResolver::new(refs.iter().cloned());
    let titles: HashMap<_, _> = refs.into_iter().map(|r| (r.id, r.title)).collect();
    let mut options = Options::default();
    options.extension.wikilinks_title_after_pipe = true;
    options.extension.table = true;
    options.extension.tasklist = true;
    options.extension.strikethrough = true;
    let arena = Arena::new();
    let root = comrak::parse_document(&arena, body, &options);
    // Transform parsed inline nodes, not the Markdown or rendered HTML: code
    // stays literal, and a title containing markup can only become plain text.
    // A small body can repeat a reference to a very large title. Bound that
    // amplification before copying titles into the tree or creating the RPC reply.
    let mut title_budget = 4 * 1024 * 1024usize;
    for node in root.descendants().collect::<Vec<_>>() {
        let data = node.data.borrow();
        match &data.value {
            NodeValue::WikiLink(link) => {
                let target = &link.url;
                let label: String = node
                    .children()
                    .filter_map(|n| match &n.data.borrow().value {
                        NodeValue::Text(s) => Some(s.to_string()),
                        _ => None,
                    })
                    .collect();
                let alias = label != *target && !label.is_empty();
                let resolved = if target
                    .get(..7)
                    .is_some_and(|p| p.eq_ignore_ascii_case("attach:"))
                {
                    None
                } else {
                    resolver.unique(target).and_then(|id| titles.get(&id))
                };
                let text = match resolved {
                    Some(_) if alias => label,
                    Some(t) if !t.is_empty() => {
                        title_budget = title_budget.checked_sub(t.len()).ok_or_else(||
                            ParcError::ValidationError("Expanded wiki-link titles exceed 4 MiB. Use shorter link labels to export this fragment.".into()))?;
                        t.clone()
                    }
                    _ if alias => format!("[[{target}|{label}]]"),
                    _ => format!("[[{target}]]"),
                };
                drop(data);
                while let Some(child) = node.first_child() {
                    child.detach();
                }
                node.data.borrow_mut().value = NodeValue::Text(text.into());
            }
            // Do not fetch outside images, expose file URLs or make a portable
            // copy depend on an attachment. Keep the existing readable label.
            NodeValue::Image(_) => keep_label(node),
            NodeValue::Link(link)
                if !["https://", "http://", "mailto:"]
                    .iter()
                    .any(|prefix| link.url.to_ascii_lowercase().starts_with(prefix)) =>
            {
                keep_label(node)
            }
            _ => {}
        }
    }
    let title = html_escape(title);
    let mut html = format!("<!doctype html>\n<meta charset=\"utf-8\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>{title}</title>\n<style>{}</style>\n<main><h1>{title}</h1>\n", include_str!("document.css"));
    comrak::format_html(root, &options, &mut html)
        .map_err(|e| ParcError::ParseError(e.to_string()))?;
    html.push_str("</main>\n");
    Ok(html)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reading_copy_resolves_only_unambiguous_prose_links_and_escapes_titles() {
        let a = "01JQ7V3XKP5GQZ2N8R6T1WBMVH";
        let refs = vec![
            FragmentRef {
                id: a.into(),
                title: "Äiti & <family>".into(),
            },
            FragmentRef {
                id: "01JQ7V3XKPZZZZZZZZZZZZZZZZ".into(),
                title: "Other".into(),
            },
        ];
        let body = format!("# Saved heading\n\n[[{a}]] [[{a}]] [[{a}|Family alias]] [[Äit]] [[01JQ]] [[missing|label]]\n\n`[[{a}]]`\n\n~~~\n[[{a}]]\n~~~\n\n![[attach:photo.png]]");
        let html = render("A < B", &body, refs).unwrap();
        assert!(html.contains("<h1>A &lt; B</h1>"));
        assert!(html.contains("Äiti &amp; &lt;family&gt; Äiti &amp; &lt;family&gt; Family alias Äiti &amp; &lt;family&gt; [[01JQ]] [[missing|label]]"));
        assert_eq!(html.matches(&format!("[[{a}]]")).count(), 2);
        assert!(html.contains("![[attach:photo.png]]"));
    }

    #[test]
    fn repeated_references_cannot_expand_without_limit() {
        let id = "01JQ7V3XKP5GQZ2N8R6T1WBMVH";
        let result = render(
            "Test",
            &format!("[[{id}]] ").repeat(65),
            vec![FragmentRef {
                id: id.into(),
                title: "x".repeat(65536),
            }],
        );
        assert!(matches!(result, Err(ParcError::ValidationError(_))));
    }

    #[test]
    fn no_active_content_or_resource_fetches() {
        let html = render("Safe", "<script>discard()</script>\n\n![description](https://img.example/p) [private](file:///private) [site](https://example.test/) **bold**", vec![]).unwrap();
        assert!(!html.contains("<script"));
        assert!(!html.contains("file:///"));
        assert!(!html.contains("<img"));
        assert!(!html.contains("img.example"));
        assert!(html.contains("description private"));
        assert!(html.contains("href=\"https://example.test/\""));
        assert!(html.contains("<strong>bold</strong>"));
    }
}
