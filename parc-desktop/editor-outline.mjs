// Parse Markdown headings, not lines starting with '#': fenced examples aren't
// destinations, and underlined (Setext) headings are. Work only while the panel is open.
import { StateField, StateEffect } from '@codemirror/state';
import { EditorView, showPanel } from '@codemirror/view';
import { ensureSyntaxTree } from '@codemirror/language';

export function headings(tree, doc) {
  const out = [];
  tree.iterate({ enter(n) {
    if (n.name === 'FencedCode' || n.name === 'CodeBlock') return false;
    const m = /^(ATX|Setext)Heading([1-6])$/.exec(n.name);
    if (!m) return;
    const marks = n.node.getChildren('HeaderMark');
    const from = m[1] === 'ATX' ? marks[0].to : n.from;
    const to = m[1] === 'ATX' ? marks[1]?.from ?? n.to : marks[0].from;
    const title = doc.sliceString(from, to).trim().replace(/\s+/g, ' ');
    out.push({ at: n.from, level: Number(m[2]), title: title || 'Untitled heading' });
    return false;
  } });
  return out;
}
const setOpen = StateEffect.define();
export const outline = StateField.define({
  create: () => false,
  update(value, tr) { for (const e of tr.effects) if (e.is(setOpen)) return e.value; return value; },
  provide: field => showPanel.from(field, open => open ? outlinePanel : null)
});
export function toggleOutline(view) {
  const open = !view.state.field(outline);
  view.dispatch({ effects: setOpen.of(open) });
  if (!open) view.focus();
  return true;
}
function outlinePanel(view) {
  const dom = document.createElement('nav'); dom.className = 'doc-outline'; dom.setAttribute('aria-label', 'Heading outline');
  const head = document.createElement('div'), title = document.createElement('strong'), close = document.createElement('button');
  head.className = 'doc-outline-head'; title.textContent = 'Outline';
  close.type = 'button'; close.textContent = '×'; close.setAttribute('aria-label', 'Close outline'); close.onclick = () => toggleOutline(view);
  head.append(title, close);
  const list = document.createElement('ol'), message = document.createElement('p');
  message.setAttribute('role', 'status'); dom.append(head, message, list);
  let timer, renderedDoc;
  function render() {
    // Long notes may exceed the editor's viewport parse. Give parsing small slices
    // rather than blocking input or silently dropping headings below the viewport.
    const state = view.state, tree = ensureSyntaxTree(state, state.doc.length, 20);
    if (!tree) { message.textContent = 'Reading headings…'; message.hidden = false; timer = setTimeout(render, 30); return; }
    renderedDoc = state.doc;
    const rows = headings(tree, renderedDoc);
    const focusIndex = [...list.children].findIndex(li => li.firstChild === document.activeElement);
    list.replaceChildren(...rows.map(h => {
      const li = document.createElement('li'), btn = document.createElement('button');
      li.dataset.level = h.level; btn.type = 'button'; btn.textContent = h.title;
      btn.setAttribute('aria-label', 'Heading ' + h.level + ': ' + h.title);
      btn.onclick = () => {
        if (view.state.doc !== state.doc) return; // edited while a refresh was queued
        view.dispatch({ effects: [setOpen.of(false), EditorView.scrollIntoView(h.at, { y: 'center' })], selection: { anchor: h.at } });
        view.focus();
      };
      li.append(btn); return li;
    }));
    message.hidden = !!rows.length; message.textContent = rows.length ? '' : 'No Markdown headings in this document.';
    if (focusIndex >= 0) (list.children[Math.min(focusIndex, rows.length - 1)]?.firstChild || close).focus();
  }
  dom.onkeydown = e => {
    if (e.key === 'Escape') toggleOutline(view);
    else if (e.key === 'Enter' && e.target.matches('button')) e.target.click();
    else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      const buttons = [...list.querySelectorAll('button')], i = buttons.indexOf(document.activeElement);
      if (!buttons.length) return;
      buttons[Math.max(0, Math.min(buttons.length - 1, i + (e.key === 'ArrowDown' ? 1 : -1)))].focus();
    } else return;
    e.preventDefault(); e.stopPropagation();
  };
  return { dom, top: true,
    mount() { render(); (list.querySelector('button') || close).focus(); },
    update(u) { if (u.docChanged && renderedDoc !== u.state.doc) { clearTimeout(timer); timer = setTimeout(render, 100); } },
    destroy() { clearTimeout(timer); }
  };
}
