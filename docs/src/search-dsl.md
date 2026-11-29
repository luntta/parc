---
layout: layouts/doc.njk
title: Search DSL
eyebrow: Reference · §01
---

A single query string combines full-text search with structured filters. parc parses the query into a `SearchQuery` AST in `parc-core` and compiles it to an FTS5 `MATCH` plus a SQL `WHERE` clause. All terms are AND-ed; filters live next to free text without quoting.

## Free text

Bare words become full-text terms against the body and title:

```bash
parc search "connection pooling"           # both words must appear
parc search '"connection pool"'            # exact phrase
parc search 'pool*'                         # prefix match
```

Phrase quoting and prefix wildcards pass through to FTS5. The relevance score (BM25) is used to sort results when no other `--sort` is given.

## Filters

A filter is a `key:value` token. Whitespace separates filters from each other and from free text.

| Filter | Values | Example |
|--------|--------|---------|
| `type:` | type name (built-in or custom) | `type:todo` |
| `status:` | type-specific value | `status:open` |
| `priority:` | `low` / `medium` / `high` / `critical`, with `>=` etc. | `priority:>=high` |
| `tag:` | tag name | `tag:backend` |
| `#` | tag name (shorthand for `tag:`) | `#backend` |
| `due:` | date or shorthand | `due:this-week` |
| `created:` | date with optional comparator | `created:>2026-01-01` |
| `updated:` | date with optional comparator | `updated:>=yesterday` |
| `by:` | author name from `created_by` | `by:alice` |
| `has:` | `attachments` / `links` (to another fragment) / `due` / `status` | `has:attachments` |
| `linked:` | id prefix — fragments linking to or from | `linked:01JQ7V` |
| `is:` | `archived` (only archived) / `all` (archived included) | `is:archived` |
| `in:` | `files`: the words match attachment text instead | `in:files turbine` |

### Negation

Prefix a `type:`, `status:`, `priority:`, `tag:` or `by:` value with `!` to invert it. A fragment without the field counts as not matching it, so `status:!done` includes notes that have no status (add `has:status` to leave them out):

```bash
parc search 'status:!done'
parc search 'type:!note'
parc search '#!archived'
```

Negation can be combined with priority comparators (`priority:!>=high`). Dates take comparators instead: `created:<=2026-01-01` rather than `created:!>2026-01-01`.

### Comparators

Numeric and date filters accept comparators inline:

```bash
priority:>=medium
created:>2026-01-01
updated:<=2026-03-01
due:>=tomorrow
```

| Comparator | Meaning |
|------------|---------|
| `=` (default) | Exact match |
| `>` | Strictly greater |
| `>=` | Greater or equal |
| `<` | Strictly less |
| `<=` | Less or equal |

## Date shorthands

parc resolves these against the local clock at query time:

| Shorthand | Resolves to |
|-----------|-------------|
| `today` | The current calendar day |
| `yesterday` | One day ago |
| `tomorrow` | One day ahead |
| `this-week` | Mon–Sun of the current ISO week |
| `last-week` | Previous ISO week |
| `next-week` | Next ISO week |
| `this-month` | First → last of the current month |
| `overdue` | Strictly before today (typically with `due:`) |

A shorthand that spans several days is compared as a whole: `due:<this-week` is before Monday, `due:>this-week` after Sunday, and `due:<=this-week` up to Sunday.

Absolute dates are `YYYY-MM-DD` (`2026-03-01`).

## Combining everything

Filters and free text mix freely. All terms are AND-ed. Free-text relevance scores still determine the default sort.

```bash
parc search 'type:todo status:open #backend priority:>=medium due:this-week API'
parc search '#security has:attachments updated:>2026-02-01'
parc search 'type:decision linked:01JQ7V #infra'
```

## Limits and pitfalls

- FTS5 tokenisation is Unicode-aware but does not stem. `pool` and `pools` are different terms — use a wildcard (`pool*`) if you want both.
- Only the filters above are filters. Another `word:value` (`10:30`, `http://…`, `parc_core::ops`) is searched as text. A filter with a value it can't take (`due:2026-3-5`, `has:colour`) fails with exit code 5.
- A bare colon (`pool:`) is parsed as a filter with an empty value, not a free-text token. Wrap such terms in quotes if you really mean them as text.
- Tag and type names are folded to lowercase before matching; everything else is case-sensitive.
