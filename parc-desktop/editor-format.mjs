// Each command transforms Markdown source with one undoable transaction. Returning
// false leaves the key to CodeMirror/the browser (in particular, Tab in prose).
import { syntaxTree, ensureSyntaxTree } from '@codemirror/language';
import { isolateHistory } from '@codemirror/commands';

const inline = { bold: ['StrongEmphasis', '**'], italic: ['Emphasis', '*'], code: ['InlineCode', '`'] };
function ancestor(node, name) {
  for (let n = node; n; n = n.parent) if (n.name === name) return n;
  return null;
}
const treeAt = (state, pos) => ensureSyntaxTree(state, pos, 20) || syntaxTree(state);
function edit(view, spec) {
  if (!spec.selection) {
    const set = view.state.changes(spec.changes), r = view.state.selection.main;
    spec = { changes: set, selection: { anchor: set.mapPos(r.anchor, 1), head: set.mapPos(r.head, 1) } };
  }
  view.dispatch(view.state.update({ ...spec, annotations: isolateHistory.of('full'), userEvent: 'input.format', scrollIntoView: true }));
  return true;
}

export const formatInline = kind => view => {
  const { state } = view;
  if (state.readOnly || state.selection.ranges.length !== 1) return false;
  const r = state.selection.main, { from, to } = r, text = state.sliceDoc(from, to);
  const [name, mark] = inline[kind], tree = treeAt(state, to);
  const existing = [1, -1].map(bias => ancestor(tree.resolveInner(from, bias), name)).find(n => n && n.to >= to);
  if (existing) {
    let start = existing.firstChild.to, end = existing.lastChild.from;
    if (kind === 'code' && /^ [\s\S]*\S[\s\S]* $/.test(state.sliceDoc(start, end))) { start++; end--; }
    const kept = state.sliceDoc(start, end);
    const map = pos => existing.from + Math.max(0, Math.min(kept.length, pos - start));
    return edit(view, { changes: { from: existing.from, to: existing.to, insert: kept }, selection: { anchor: map(r.anchor), head: map(r.head) } });
  }
  // Empty inline pairs aren't syntax nodes yet. Pressing the same shortcut again removes the pair.
  if (r.empty && state.sliceDoc(Math.max(0, from - mark.length), from) === mark && state.sliceDoc(from, from + mark.length) === mark)
    return edit(view, { changes: { from: from - mark.length, to: from + mark.length }, selection: { anchor: from - mark.length } });
  let open = mark, close = mark;
  if (kind !== 'code' && text.trim() && text.trim() !== text) {
    const start = from + text.length - text.trimStart().length, end = to - (text.length - text.trimEnd().length);
    const left = start + mark.length, right = end + mark.length;
    return edit(view, { changes: { from: start, to: end, insert: mark + text.trim() + mark },
      selection: r.anchor > r.head ? { anchor: right, head: left } : { anchor: left, head: right } });
  }
  if (kind === 'code' && text) {
    const longest = [...text.matchAll(/`+/g)].reduce((n, m) => Math.max(n, m[0].length), 0);
    const fence = '`'.repeat(longest + 1);
    const pad = /^`|`$/.test(text) || (/^ [\s\S]* $/.test(text) && /\S/.test(text)) ? ' ' : '';
    open = fence + pad; close = pad + fence;
  }
  return edit(view, { changes: { from, to, insert: open + text + close }, selection: { anchor: r.anchor + open.length, head: r.head + open.length } });
};

function selectedLines(state) {
  const { from, to } = state.selection.main, doc = state.doc;
  // A selection ending at the start of a line does not include that line.
  return [doc.lineAt(from).number, doc.lineAt(to > from && doc.lineAt(to).from === to ? to - 1 : to).number];
}
const quotePrefix = text => /^(?: {0,3}>[ \t]?)+/.exec(text)?.[0].length || 0;

export function toggleCheckbox(view) {
  const { state } = view;
  if (state.readOnly || state.selection.ranges.length !== 1) return false;
  const { doc } = state, [a, b] = selectedLines(state), changes = [], tree = treeAt(state, doc.line(b).to);
  for (let i = a; i <= b; i++) {
    const line = doc.line(i), start = quotePrefix(line.text), rest = line.text.slice(start);
    const m = /^(\s*)((?:[-+*]|\d{1,9}[.)])(?:[ \t]+|$))?(?:\[([ xX])\](?=[ \t]|$))?/.exec(rest);
    const at = line.from + start + m[1].length, node = tree.resolveInner(Math.min(at + 1, line.to), -1);
    if (ancestor(node, 'FencedCode') || ancestor(node, 'CodeBlock')) continue;
    const marker = m[2] || '', hasSpace = /[ \t]$/.test(marker);
    if (m[3] != null && marker) changes.push({ from: at + marker.length + 1, to: at + marker.length + 2, insert: m[3] === ' ' ? 'x' : ' ' });
    else changes.push({ from: at + marker.length, insert: (marker ? hasSpace ? '' : ' ' : '- ') + '[ ] ' });
  }
  return changes.length > 0 && edit(view, { changes });
}

// Move the selected items with their continuation lines and descendants. Ordered
// markers can be wider than '- ', so nesting follows the sibling's content column.
export const indentList = direction => view => {
  const { state } = view;
  if (state.readOnly || state.selection.ranges.length !== 1) return false;
  const { doc } = state, [a, b] = selectedLines(state), tree = treeAt(state, doc.length), changes = [], items = [];
  for (let i = a; i <= b;) {
    const line = doc.line(i), content = quotePrefix(line.text);
    const first = content + /^\s*/.exec(line.text.slice(content))[0].length;
    const at = line.from + first, n = tree.resolveInner(at, 1);
    const item = ancestor(n, 'ListItem');
    if (!item || ancestor(n, 'FencedCode') || ancestor(n, 'CodeBlock')) return false;
    if (tree.length < doc.length && item.to >= tree.length) return false;
    // A selection can go from a child to its parent's continuation paragraph.
    // Move that branch once, not both the child and the enclosing parent.
    while (items.length && items.at(-1).from >= item.from) items.pop();
    items.push(item);
    i = doc.lineAt(item.to).number + 1;
  }
  for (const item of items) {
    const parentItem = ancestor(item.parent, 'ListItem'), mark = item.getChild('ListMark');
    if (!mark) return false;
    const firstLine = doc.lineAt(item.from), last = doc.lineAt(item.to).number;
    const markerIndent = node => { const l = doc.lineAt(node.from); return node.from - l.from - quotePrefix(l.text); };
    const siblingMark = item.prevSibling?.getChild('ListMark');
    const width = siblingMark ? siblingMark.to - siblingMark.from + (/^[ \t]+/.exec(doc.sliceString(siblingMark.to, doc.lineAt(siblingMark.to).to))?.[0].length || 1) : 2;
    const steps = direction > 0 ? width : parentItem ? Math.max(1, markerIndent(mark) - markerIndent(parentItem)) : Math.min(2, markerIndent(mark));
    if (steps) for (let j = firstLine.number; j <= last; j++) {
      const l = doc.line(j), prefix = quotePrefix(l.text), pos = l.from + prefix;
      if (!l.text.slice(prefix).trim()) continue;
      if (direction > 0) changes.push({ from: pos, insert: ' '.repeat(steps) });
      else changes.push({ from: pos, to: pos + Math.min(steps, /^[ \t]*/.exec(l.text.slice(prefix))[0].length) });
    }
  }
  return changes.length > 0 && edit(view, { changes });
};

export const formattingKeys = [
  { key: 'Mod-b', run: formatInline('bold') }, { key: 'Mod-i', run: formatInline('italic') },
  { key: 'Mod-`', run: formatInline('code') }, { key: 'Mod-l', run: toggleCheckbox },
  { key: 'Tab', run: indentList(1), shift: indentList(-1) }
];
