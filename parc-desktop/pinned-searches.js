// Local workspace preferences, not fragments. A pin always names a vault or
// explicitly names the aggregate; missing vaults never fall back to "all".
import { icon } from './icons.js';
const KEY = 'parc.pinnedSearches', ALL = '@all';
export function pinnedSearches({ $, el, vaults, run, notify }) {
  const valid = p => p && ['id', 'name', 'query', 'scope'].every(k => typeof p[k] === 'string' && p[k].trim());
  let pins = [], editing = null;
  try { const stored = JSON.parse(localStorage.getItem(KEY)); if (Array.isArray(stored)) pins = stored.filter(valid); } catch { /* no valid preferences */ }
  const box = $('pinnedSearches'), list = $('pinList'), dialog = $('pinDialog'), field = $('pinName');
  const scopeName = p => p.scope === ALL ? 'All opened vaults' : vaults().find(v => v.path === p.scope)?.name || 'Vault not open';
  const available = p => p.scope === ALL || vaults().some(v => v.path === p.scope);
  function render() {
    box.hidden = !pins.length;
    list.replaceChildren(...pins.map(p => {
      const row = el('li', 'pin-row'), open = el('button', 'pin-open'), edit = el('button', 'pin-edit');
      open.type = edit.type = 'button';
      open.title = [p.query, p.scope === ALL ? scopeName(p) : p.scope].join('\n');
      open.disabled = !available(p);
      open.append(el('span', '', p.name), el('small', '', scopeName(p)));
      open.onclick = e => { if (available(p)) run(p.scope, p.query, e); };
      edit.append(icon('more')); edit.title = `Edit pinned search: ${p.name}`; edit.setAttribute('aria-label', edit.title);
      edit.onclick = () => show(p);
      row.append(open, edit); return row;
    }));
  }
  function show(p) {
    const existing = pins.find(x => x.scope === p.scope && x.query === p.query);
    editing = existing || p;
    $('pinHeading').textContent = existing ? 'Edit pinned search' : 'Pin search';
    $('pinScope').textContent = scopeName(editing); $('pinScope').title = editing.scope;
    $('pinQuery').textContent = editing.query; field.value = editing.name;
    $('pinRemove').hidden = !existing; $('pinSave').removeAttribute('disabled'); $('pinError').textContent = '';
    dialog.open(); field.focus(); field.select();
  }
  function save(remove) {
    const name = field.value.trim();
    if (!editing || (!remove && !name)) return;
    const next = [...pins], i = next.findIndex(p => p.id === editing.id);
    if (remove) { if (i < 0) return; next.splice(i, 1); }
    else { const p = { ...editing, name }; if (i < 0) next.push(p); else next[i] = p; }
    try { localStorage.setItem(KEY, JSON.stringify(next)); }
    catch { $('pinError').textContent = 'Could not save pinned searches on this computer.'; return; }
    const id = editing.id;
    pins = next; dialog.close(); editing = null; render();
    const row = list.children[pins.findIndex(p => p.id === id)];
    (row?.querySelector('button:not(:disabled)') || document.querySelector('[data-current] .pin-search') || $('goTo')).focus();
    notify(remove ? 'Removed pinned search.' : 'Saved pinned search.');
  }
  $('pinSave').onclick = () => save(false);
  $('pinRemove').onclick = () => save(true);
  field.oninput = () => { $('pinSave').toggleAttribute('disabled', !field.value.trim()); };
  field.onkeydown = e => { if (e.key === 'Enter' && !e.isComposing) { e.preventDefault(); save(false); } };
  return {
    render,
    edit(query, scope) { show({ id: crypto.randomUUID(), name: query.slice(0, 80), query, scope: scope || ALL }); }
  };
}
