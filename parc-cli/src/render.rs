use parc_core::attachment::AttachmentInfo;
use parc_core::fragment::Fragment;
use parc_core::fuzzy::FuzzyHit;
use parc_core::index::BacklinkInfo;
use parc_core::search::SearchResult;
use parc_core::tag;

const TITLE_WIDTH: usize = 40;

pub use parc_core::display::sanitize_terminal_text;

/// Whether output gets colour, as config.yml's `color` says: `auto` means
/// stdout is a terminal and `NO_COLOR` is unset or empty.
pub fn use_color(mode: &parc_core::config::ColorMode) -> bool {
    use parc_core::config::ColorMode;
    match mode {
        ColorMode::Always => true,
        ColorMode::Never => false,
        ColorMode::Auto => {
            std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
                && std::io::IsTerminal::is_terminal(&std::io::stdout())
        }
    }
}

/// Prints Markdown through termimad, styled or plain. Rendered to text first
/// and printed with parc's `print!`, which stops quietly at a closed pipe
/// (termimad's own printing would panic there).
pub fn print_markdown(text: &str, color: bool) {
    let skin = if color {
        termimad::MadSkin::default()
    } else {
        termimad::MadSkin::no_style()
    };
    print!("{}", skin.term_text(&sanitize_terminal_text(text)));
}
use parc_core::display::{sanitize_terminal_line, short_id};

pub fn print_table(results: &[SearchResult], id_len: usize) {
    print_table_header(id_len);
    for result in results {
        print_row(
            &result.id,
            &result.fragment_type,
            result.status.as_deref(),
            &result.title,
            &result.tags,
            &[],
            false,
            id_len,
        );
        for hit in &result.file_hits {
            println!(
                "  {} ({}): {}",
                sanitize_terminal_line(&hit.filename),
                sanitize_terminal_line(&hit.label),
                sanitize_terminal_line(&hit.snippet),
            );
        }
    }
}

pub fn print_fuzzy_table(hits: &[FuzzyHit], id_len: usize, highlight: bool) {
    print_table_header(id_len);
    for hit in hits {
        print_row(
            &hit.item.id,
            &hit.item.fragment_type,
            hit.item.status.as_deref(),
            &hit.item.title,
            &hit.item.tags,
            &hit.title_match_indices,
            highlight,
            id_len,
        );
    }
}

fn print_table_header(id_len: usize) {
    println!(
        "{:<width$}  {:<10}  {:<12}  {:<title$}  TAGS",
        "ID",
        "TYPE",
        "STATUS",
        "TITLE",
        width = id_len,
        title = TITLE_WIDTH,
    );
}

#[allow(clippy::too_many_arguments)]
fn print_row(
    id: &str,
    fragment_type: &str,
    status: Option<&str>,
    title: &str,
    tags: &[String],
    title_match_indices: &[u32],
    highlight: bool,
    id_len: usize,
) {
    let short_id = sanitize_terminal_line(short_id(id, id_len));
    let fragment_type = sanitize_terminal_line(fragment_type);
    let status = sanitize_terminal_line(status.unwrap_or("\u{2014}"));
    let (title_rendered, visible_chars) =
        render_title(title, title_match_indices, TITLE_WIDTH, highlight);
    let tags_joined = sanitize_terminal_line(&tags.join(", "));
    let pad = TITLE_WIDTH.saturating_sub(visible_chars);
    println!(
        "{:<width$}  {:<10}  {:<12}  {}{:pad$}  {}",
        short_id,
        fragment_type,
        status,
        title_rendered,
        "",
        tags_joined,
        width = id_len,
        pad = pad,
    );
}

/// Render a title trimmed to `width` chars with optional ANSI highlighting on
/// matched character positions. Returns (rendered_string, visible_char_count)
/// so the caller can pad the column without counting ANSI escapes.
fn render_title(title: &str, indices: &[u32], width: usize, highlight: bool) -> (String, usize) {
    let title = sanitize_terminal_line(title);
    let chars: Vec<char> = title.chars().collect();
    let truncated = chars.len() > width;
    let visible_len = if truncated { width } else { chars.len() };
    let body_end = if truncated {
        width.saturating_sub(3)
    } else {
        visible_len
    };

    if !highlight || indices.is_empty() {
        let mut s: String = chars.iter().take(body_end).collect();
        if truncated {
            s.push_str("...");
        }
        return (s, visible_len);
    }

    let mut out = String::new();
    let mut idx_iter = indices.iter().copied().peekable();
    for (i, c) in chars.iter().take(body_end).enumerate() {
        while idx_iter.peek().is_some_and(|&j| (j as usize) < i) {
            idx_iter.next();
        }
        let is_match = idx_iter.peek() == Some(&(i as u32));
        if is_match {
            out.push_str("\x1b[1;33m");
            out.push(*c);
            out.push_str("\x1b[0m");
            idx_iter.next();
        } else {
            out.push(*c);
        }
    }
    if truncated {
        out.push_str("...");
    }
    (out, visible_len)
}

pub struct SearchSection {
    pub title: String,
    pub results: Vec<SearchResult>,
    pub total: usize,
}

pub fn print_sections(sections: &[SearchSection], id_len: usize) {
    let mut printed_any = false;

    for section in sections {
        println!("{}", sanitize_terminal_line(&section.title));
        if section.results.is_empty() {
            println!("No fragments found.");
        } else {
            print_table(&section.results, id_len);
            let hidden = section.total.saturating_sub(section.results.len());
            if hidden > 0 {
                println!("+{} more", hidden);
            }
        }
        println!();
        printed_any = true;
    }

    if !printed_any {
        println!("No fragments found.");
    }
}

pub fn print_fragment(
    fragment: &Fragment,
    backlinks: &[BacklinkInfo],
    attachments: &[AttachmentInfo],
    id_len: usize,
    color: bool,
) {
    let inline_tags = tag::extract_inline_tags(&fragment.body);
    let merged_tags = tag::merge_tags(&fragment.tags, &inline_tags);

    // Metadata header
    println!(
        "--- {} ---",
        sanitize_terminal_line(&fragment.fragment_type)
    );
    println!("ID:      {}", sanitize_terminal_line(&fragment.id));
    println!("Title:   {}", sanitize_terminal_line(&fragment.title));
    if !merged_tags.is_empty() {
        println!(
            "Tags:    {}",
            sanitize_terminal_line(&merged_tags.join(", "))
        );
    }
    if !fragment.links.is_empty() {
        println!(
            "Links:   {}",
            sanitize_terminal_line(&fragment.links.join(", "))
        );
    }
    for (key, val) in &fragment.extra_fields {
        if let Some(s) = val.as_str() {
            println!(
                "{}: {}",
                sanitize_terminal_line(&capitalize(key)),
                sanitize_terminal_line(s)
            );
        }
    }
    println!("Created: {}", fragment.created_at.format("%Y-%m-%d %H:%M"));
    println!("Updated: {}", fragment.updated_at.format("%Y-%m-%d %H:%M"));
    if let Some(ref by) = fragment.created_by {
        println!("By:      {}", sanitize_terminal_line(by));
    }
    println!();

    // Body — render with termimad
    if !fragment.body.is_empty() {
        print_markdown(&fragment.body, color);
    }

    // Backlinks section
    if !backlinks.is_empty() {
        println!();
        println!("\u{2500}\u{2500}\u{2500} Backlinks \u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}");
        for bl in backlinks {
            let short = sanitize_terminal_line(short_id(&bl.source_id, id_len));
            println!(
                "  {}  {}  {}",
                short,
                sanitize_terminal_line(&bl.source_type),
                sanitize_terminal_line(&bl.source_title)
            );
        }
    }

    // Attachments section
    if !attachments.is_empty() {
        println!();
        println!("\u{2500}\u{2500}\u{2500} Attachments \u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}\u{2500}");
        for a in attachments {
            let size = format_size(a.size);
            println!("  {} ({})", sanitize_terminal_line(&a.filename), size);
        }
    }
}

fn format_size(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => {
            let upper: String = c.to_uppercase().collect();
            format!("{}{}", upper, chars.collect::<String>())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_terminal_text_strips_control_sequences() {
        assert_eq!(
            sanitize_terminal_text("ok\x1b]52;c;AAAA\x07\nnext\x08"),
            "ok]52;c;AAAA\nnext"
        );
    }

    #[test]
    fn render_title_sanitizes_before_highlighting() {
        let (rendered, _) = render_title("ab\x1b[31mcd", &[1], 40, true);
        assert!(!rendered.contains("\x1b[31m"));
        assert!(rendered.contains("\x1b[1;33m"));
    }
}
