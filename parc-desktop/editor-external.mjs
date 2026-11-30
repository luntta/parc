// Derive link targets from parsed Markdown, never from the label or rendered HTML.
// No href is assigned in the renderer; the main process independently validates the URL.
export function externalRange(node, doc) {
  const read = n => doc.sliceString(n.from, n.to);
  let raw, from = node.from, to = node.to;
  if (node.name === 'Link') {
    const url = node.getChild('URL'), marks = node.getChildren('LinkMark');
    if (!url || marks.length < 2) return null;
    raw = read(url); from = marks[0].to; to = marks[1].from;
  } else if (node.name === 'URL') {
    for (let n = node.parent; n; n = n.parent) if (['Link','Image','LinkReference'].includes(n.name)) return null;
    raw = read(node);
    if (/^[^\s@:]+@[^\s@]+\.[^\s@]+$/.test(raw)) raw = 'mailto:' + raw;
    if (/^www\./i.test(raw)) raw = 'https://' + raw;
  } else return null;
  if (raw.startsWith('<') && raw.endsWith('>')) raw = raw.slice(1, -1);
  if (from >= to || !/^(?:https?:\/\/|mailto:)/i.test(raw)) return null;
  try { return { from, to, url: new URL(raw).href }; } catch { return null; }
}

// A plain click can edit the current line. On another line, click the link to follow it.
export function externalEvents(links) {
  function target(e, keyboard = false) {
    const a = e.target.closest?.('[data-parc-url]');
    return a && (keyboard || !a.hasAttribute('data-editing') || e.ctrlKey || e.metaKey) ? a : null;
  }
  return {
    mousedown(e) { if (e.button === 0 && target(e)) { e.preventDefault(); return true; } },
    click(e) {
      const a = e.button === 0 && target(e);
      if (a) { e.preventDefault(); links.external(a.dataset.parcUrl); return true; }
    },
    keydown(e) {
      const a = e.key === 'Enter' && target(e, true);
      if (a) { e.preventDefault(); links.external(a.dataset.parcUrl); return true; }
    }
  };
}
