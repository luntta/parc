// Local evidence belongs to one completed answer. Never derive source identity from a tool's
// prose: titles, snippets, bodies and even strings that look like tool headers are untrusted.
const { parser } = require('@lezer/markdown');
const FULL = /^[0-7][0-9A-HJKMNP-TV-Z]{25}$/;
const REV = /^[0-9a-f]{16}$/;
const markdownOf = turn => turn.parts.filter(p => p.kind === 'text').map(p => p.text).join('\n\n');

function toolEvidence(result, shown) {
  const bytes = Buffer.from(shown, 'utf8');
  return (result.evidence || []).flatMap(({ id, revision, start, end, filename, part, unit, part_revision }) => {
    if (!FULL.test(id) || !REV.test(revision) || !Number.isSafeInteger(start) || !Number.isSafeInteger(end)
      || start < 0 || end <= start || start >= bytes.length) return [];
    const text = bytes.subarray(start, end).toString('utf8');
    if (!filename && !text.includes(id)) return [];
    return [{ id, revision, vault: result.path, text, ...(filename && { filename, part, unit, partRevision: part_revision }) }];
  });
}

// Associate quotes only with a locally identifiable citation. Ambiguity needs human review,
// not a best guess at which of two fragments the model meant.
function parseAnswer(markdown) {
  // A citation example in code is not a citation. The writer also checks the actual
  // Markdown links using parc-core's own parser before creating the fragment.
  let at = 0, prose = '';
  parser.parse(markdown).iterate({ enter(n) {
    if (!['FencedCode', 'CodeBlock', 'InlineCode'].includes(n.name)) return;
    prose += markdown.slice(at, n.from) + ' '; at = n.to; return false;
  } });
  markdown = prose + markdown.slice(at);
  const refs = [], problems = [];
  const wiki = /\[\[([^\]|]+?)(?:\|[^\]]+?)?\]\]/g;
  for (const paragraph of markdown.replace(/(^>[^\n]*(?:\n>[^\n]*)*)\n\s*\n(?=\[\[)/gm, '$1\n').split(/\n\s*\n|\n(?=\s*(?:[-*+] |\d+\. ))/)) {
    const found = [...paragraph.matchAll(wiki)];
    for (const match of found) {
      if (match[0].includes('|')) problems.push('Use full citations without a display alias so the source is unambiguous.');
      const after = paragraph.slice(match.index + match[0].length);
      const loc = after.match(/^\s*(p\.|page|slide|section)\s*(\d+)\b/i);
      if ((!loc && /^\s*(?:pp?\.|pages?\b|slides?\b|sections?\b|§)/i.test(after)) ||
          (loc && /^\s*[-–—,]\s*\d/.test(after.slice(loc[0].length)))) {
        problems.push('Cite a single verified page, slide or section for each passage.');
      }
      refs.push({ id: match[1], quotes: [], ...(loc && { unit: /^(p\.|page)$/i.test(loc[1]) ? 'page' : loc[1].toLowerCase(), part: Number(loc[2]) }) });
    }
    const quoted = [...paragraph.matchAll(/“([^”]+)”|"([^"]+)"|‘([^’]+)’|(?:^|\s)'([^'\n]+)'(?=[\s.,:;!?]|$)/g)].map(m => m[1] || m[2] || m[3] || m[4]);
    for (const block of paragraph.matchAll(/^(?:[ \t]{0,3}>[^\n]*(?:\n|$))+/gm)) {
      const q = block[0].replace(/^[ \t]{0,3}>[ \t]?/gm, '').replace(wiki, '').trim();
      if (q) quoted.push(q.replace(/^“([^”]+)”$|^"([^"]+)"$/, (_, a, b) => a || b));
    }
    if (quoted.length && found.length === 1) refs.at(-1).quotes.push(...quoted);
    else if (quoted.length) problems.push('A quoted passage needs one unambiguous citation in its paragraph.');
  }
  if ([...markdown.matchAll(wiki)].length !== refs.length) problems.push('A source reference crosses a paragraph boundary.');
  return { refs, problems };
}

async function reviewAnswer({ turn, evidence, destination, read, attachment }) {
  const markdown = markdownOf(turn);
  if (markdown.length > 1000000) throw new Error('The answer exceeds the fragment size limit.');
  if (!markdown.trim()) throw new Error('There is no completed answer to save.');
  const { refs, problems } = parseAnswer(markdown), sources = new Map(), notes = new Map(), pages = new Map();
  const invalid = new Set(), ambiguous = problems.length > 0;
  for (const ref of refs) {
    const { id } = ref, hits = evidence.filter(e => e.id === id);
    let why;
    if (!FULL.test(id)) why = 'not a full fragment ID';
    else if (!hits.length) why = 'not shared in this turn';
    else if (hits.some(e => e.vault !== destination)) why = 'evidence belongs to another vault';
    else {
      if (!notes.has(id)) notes.set(id, await read(destination, id).catch(() => null));
      const note = notes.get(id);
      if (!note || note.id !== id) why = 'deleted or unavailable';
      else if (hits.some(e => !REV.test(e.revision) || e.revision !== note.revision)) why = 'source changed';
      else {
        let verified = false;
        for (const hit of hits) {
          if (ref.unit && (hit.unit !== ref.unit || hit.part !== ref.part)) continue;
          let current = [note.title, note.body];
          if (hit.filename) {
            const key = JSON.stringify([id, hit.filename, hit.part]);
            if (!pages.has(key)) pages.set(key, attachment ? await attachment(destination, id, hit.filename, hit.part).catch(() => null) : null);
            const page = pages.get(key);
            if (page?.unit !== hit.unit || !page.parts?.some(p => p.part === hit.part && REV.test(hit.partRevision) && p.revision === hit.partRevision && p.text.startsWith(hit.text))) continue;
            current = [hit.text];
          }
          if (!ref.quotes.every(q => hit.text.includes(q) && current.some(s => s?.includes(q)))) continue;
          const source = { id, title: note.title || 'Untitled', revision: note.revision, ...(hit.filename && { filename: hit.filename, part: hit.part, unit: hit.unit, partRevision: hit.partRevision }) };
          sources.set(JSON.stringify(source), source); verified = true; break;
        }
        if (!verified) why = 'quoted passage or document location not verified';
      }
    }
    if (why) { invalid.add(id); problems.push(`${id}: ${why}.`); }
  }
  const verified = [...sources.values()];
  // IDs and revisions only in the Markdown footer; do not interpolate a source title as Markdown.
  const provenance = verified.map(s => `- [[${s.id}]] · revision \`${s.revision}\`${s.filename ? ` · ${encodeURIComponent(s.filename)} · ${s.unit} ${s.part} @ ${s.partRevision}` : ''}`);
  return { body: markdown + (verified.length ? '\n\n## Sources\n\n' + provenance.join('\n') : ''), sources: verified, navigable: ambiguous ? [] : verified.filter(s => !invalid.has(s.id)).map(s => s.id), problems: [...new Set(problems)] };
}
module.exports = { FULL, REV, markdownOf, reviewAnswer, toolEvidence };
