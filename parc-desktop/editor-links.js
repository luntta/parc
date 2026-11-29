// Completion is a draft edit. Only the explicit, confirmed Create action writes a target.
import { syntaxTree } from '@codemirror/language';
import { autocompletion, acceptCompletion, closeCompletion } from '@codemirror/autocomplete';
import { keymap } from '@codemirror/view';
import { icon, typeIcon } from './icons.js';
import { rank } from './rank.mjs';

export function linkCompletion(links, code) {
  let creating = false;
  function source(context) {
    const wiki = context.matchBefore(/\[\[[^[\]\n|]*$/);
    const token = wiki || context.matchBefore(/#[a-z\d_-]*$/i);
    if (!token) return null;
    const { state } = context, before = state.sliceDoc(Math.max(0, token.from - 1), token.from);
    if (wiki ? before === '!' : before && !/\s/.test(before)) return null;
    for (let n = syntaxTree(state).resolveInner(token.from, 1); n; n = n.parent)
      if (code.has(n.name) || (!wiki && ['Image', 'Link'].includes(n.name))) return null;
    const vault = links.vault?.();
    if (!wiki) {
      if (!vault) return null;
      const query = token.text.slice(1).toLowerCase();
      return { from: token.from, filter: false, options: links.tags().filter(t => /^[a-z][\w-]*$/i.test(t) && t.toLowerCase().startsWith(query))
        .slice(0, 30).map(t => ({ label: '#' + t, glyph: 'hash', apply(view, _item, from, to) {
          if (links.vault() !== vault || view.state.readOnly) return;
          const tail = /^[\w-]*/.exec(view.state.sliceDoc(to, view.state.doc.lineAt(to).to))[0];
          view.dispatch({ changes: { from, to: to + tail.length, insert: '#' + t }, selection: { anchor: from + 1 + t.length }, userEvent: 'input.complete' });
        } })) };
    }
    const query = wiki.text.slice(2), pool = links.pool(), hits = rank(pool, query);
    const endOf = (state, to) => state.sliceDoc(to, to + 2) === ']]' ? to + 2 : to;
    const options = hits.map(({r, match}) => ({
      label: r.title || 'Untitled', fragment: r, match, section: query.trim() ? undefined : 'Recent',
      apply(view, _item, pos, to) {
        if (links.vault?.() !== vault || view.state.readOnly) return;
        const from = pos - 2, insert = '[[' + links.shortId(r) + ']]';
        view.dispatch({ changes: { from, to: endOf(view.state, to), insert }, selection: { anchor: from + insert.length }, userEvent: 'input.complete' });
      }
    }));
    const title = query.trim();
    if (vault && title && title.length <= 200 && !pool.some(r => r.title?.toLowerCase() === title.toLowerCase() || r.id.toLowerCase().startsWith(title.toLowerCase()))) {
      options.push({ label: 'Create “' + title + '”…', match: [], glyph: 'plus', hint: links.vaultName(vault),
        async apply(view, _item, pos, to) {
          if (creating) return;
          const doc = view.state.doc, from = pos - 2, end = endOf(view.state, to);
          const safe = () => view.dom.isConnected && view.state.doc === doc && !view.state.readOnly && vault === links.vault();
          if (!safe() || doc.sliceString(pos, to).trim() !== title) return;
          closeCompletion(view);
          creating = true;
          try {
            const target = await links.create(vault, title, safe);
            if (!target) return;
            if (!safe()) { links.report('Created “' + title + '”. The draft changed; no link was inserted.'); return; }
            const insert = '[[' + target.id + ']]', sel = view.state.selection.main;
            // If the caret moved while the target was being saved, map it through the change; never steal focus.
            view.dispatch({ changes: { from, to: end, insert }, ...(sel.empty && sel.head === to ? { selection: { anchor: from + insert.length } } : {}), userEvent: 'input.complete' });
          } catch (err) { links.report(err); } finally { creating = false; }
        }
      });
    }
    return options.length ? { from: wiki.from + 2, filter: false, getMatch: c => c.match, options } : null;
  }
  return [
    autocompletion({
      override: [source], activateOnTypingDelay: 0, icons: false, maxRenderedOptions: 32,
      tooltipClass: () => 'cm-linkmenu', optionClass: () => 'cm-linkoption',
      addToOptions: [
        { position: 10, render: c => c.fragment ? typeIcon(c.fragment.type, 'icon cm-linkglyph') : icon(c.glyph, 'icon cm-linkglyph') },
        { position: 90, render: c => {
          const meta = document.createElement('span'); meta.className = 'cm-linkmeta';
          for (const part of c.fragment ? links.describe(c.fragment) : c.hint ? [c.hint] : []) {
            const s = document.createElement('span'); s.textContent = part; meta.append(s);
          }
          return meta;
        } }
      ]
    }), keymap.of([{ key: 'Tab', run: acceptCompletion }])
  ];
}
