// Search state, highlights and replacements belong to this tab's editor. No vault queries or writes.
import { SearchQuery, getSearchQuery, setSearchQuery, findNext, findPrevious, replaceNext, replaceAll, closeSearchPanel } from '@codemirror/search';

export function documentFindPanel(view) {
  const dom = document.createElement('section');
  dom.className = 'doc-find'; dom.setAttribute('aria-label', 'Find and replace in this document');
  const row = () => dom.appendChild(document.createElement('div'));
  const findRow = row(), replaceRow = row();
  function input(parent, label) {
    const el = document.createElement('input'); el.type = 'text'; el.placeholder = label;
    el.setAttribute('aria-label', label); el.spellcheck = false; el.autocomplete = 'off';
    parent.append(el); return el;
  }
  function button(parent, label, run) {
    const el = document.createElement('button'); el.type = 'button'; el.textContent = label;
    el.onclick = () => run(view); parent.append(el); return el;
  }
  const find = input(findRow, 'Find in document');
  find.setAttribute('main-field', 'true'); // openSearchPanel refocuses this on subsequent invocations
  const prev = button(findRow, 'Previous', findPrevious), next = button(findRow, 'Next', findNext);
  const close = button(findRow, '×', closeSearchPanel);
  close.setAttribute('aria-label', 'Close find and replace');
  const replacement = input(replaceRow, 'Replace with');
  const one = button(replaceRow, 'Replace', replaceNext), all = button(replaceRow, 'Replace all', replaceAll);
  const count = document.createElement('span'); count.className = 'find-count'; count.setAttribute('role', 'status'); replaceRow.append(count);
  let lastDoc, lastTerm, hits = 0;
  function sync() {
    const state = view.state, query = getSearchQuery(state);
    if (find.value !== query.search) find.value = query.search;
    if (replacement.value !== query.replace) replacement.value = query.replace;
    if (lastDoc !== state.doc || lastTerm !== query.search) {
      hits = 0;
      if (query.valid) for (const _ of query.getCursor(state)) { if (++hits > 999) break; }
      count.textContent = !query.search ? '' : hits > 999 ? '999+ matches' : hits === 0 ? 'No matches' : hits === 1 ? '1 match' : hits + ' matches';
      lastDoc = state.doc; lastTerm = query.search;
    }
    prev.disabled = next.disabled = !hits;
    one.disabled = all.disabled = !hits || state.readOnly;
    replacement.disabled = state.readOnly;
  }
  function commit() {
    view.dispatch({ effects: setSearchQuery.of(new SearchQuery({ search: find.value, replace: replacement.value, literal: true })) });
  }
  find.oninput = replacement.oninput = commit;
  dom.onkeydown = e => {
    if (e.isComposing || e.ctrlKey || e.altKey || e.metaKey) return;
    if (e.key === 'Escape') closeSearchPanel(view);
    else if (e.key === 'Enter' && e.target === find) (e.shiftKey ? findPrevious : findNext)(view);
    else if (e.key === 'Enter' && e.target === replacement) replaceNext(view);
    else return;
    e.preventDefault(); e.stopPropagation();
  };
  sync();
  return { dom, top: true, mount() { find.focus(); find.select(); }, update: sync };
}
