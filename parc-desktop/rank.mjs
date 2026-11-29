// Ranked in memory over the fragments the window already holds, so every keystroke answers at once.
export const fold = s => s.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase();
function wordStart(text, token) {
  for (let i = text.indexOf(token); i >= 0; i = text.indexOf(token, i + 1)) if (i === 0 || !/[\p{L}\p{N}]/u.test(text[i - 1])) return i;
  return -1;
}
function subsequence(text, token) { // ranges of a fuzzy, in-order match, or null
  const out = []; let at = 0;
  for (const ch of token) {
    const i = text.indexOf(ch, at); if (i < 0) return null;
    if (out.length && out[out.length - 1] === i) out[out.length - 1] = i + 1; else out.push(i, i + 1);
    at = i + 1;
  }
  // Only tight matches count ("brd" in "board", not "dep" across "dictate captures").
  return out.length <= 6 && out[out.length - 1] - out[0] <= token.length * 2 + 2 ? out : null;
}
export function rank(pool, query) {
  const tokens = fold(query).split(/\s+/).filter(Boolean);
  if (!tokens.length) return pool.slice(0, 30).map(r => ({ r, match: [] }));
  const hits = [];
  pool.forEach((r, order) => {
    const raw = r.title || '', title = fold(raw), mark = title.length === raw.length;
    let score = 0, match = [];
    for (const t of tokens) {
      const w = wordStart(title, t), i = title.indexOf(t);
      if (w === 0) { score += 120; match.push(0, t.length); }
      else if (w > 0) { score += 80; match.push(w, w + t.length); }
      else if (/^[0-9a-z]{2,}$/.test(t) && r.id.toLowerCase().startsWith(t)) score += 90;
      else if (i >= 0) { score += 40; match.push(i, i + t.length); }
      else if ((r.tags || []).some(g => fold(g).startsWith(t.replace(/^#/, '')))) score += 30;
      else if (fold(r.type || '').startsWith(t)) score += 20;
      else { const f = t.length > 2 && subsequence(title, t); if (!f) return; score += 10; match.push(...f); }
    }
    hits.push({ r, order, score, match: mark ? merge(match) : [] });
  });
  return hits.sort((a, b) => b.score - a.score || a.order - b.order).slice(0, 30);
}
function merge(ranges) {
  const pairs = []; for (let i = 0; i < ranges.length; i += 2) pairs.push([ranges[i], ranges[i + 1]]);
  pairs.sort((a, b) => a[0] - b[0]);
  const out = [];
  for (const [a, b] of pairs) { if (out.length && a <= out[out.length - 1]) out[out.length - 1] = Math.max(out[out.length - 1], b); else out.push(a, b); }
  return out;
}
