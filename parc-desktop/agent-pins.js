// Search the local row cache; only selection reads a saved version, and only Send shares it.
export function pinPicker({ host, input, api, rows, vaults, el, notify, changed, initial = [] }) {
  const list = el('div', 'agent-pin-list'), matches = el('div', 'agent-pin-matches');
  host.append(list, matches);
  let pins = initial.slice(), options = [], active = 0, token, pending = 0, epoch = 0;
  const same = (a, b) => a.vault === b.vault && a.id === b.id;
  const hide = () => { token = null; options = []; matches.replaceChildren(); };
  function paint() {
    list.replaceChildren();
    for (const p of pins) {
      const detail = el('details'), title = el('summary', '', p.title || 'Untitled');
      const remove = el('button', '', 'Remove'); remove.type = 'button';
      remove.onclick = () => { pins = pins.filter(x => x !== p); paint(); changed(); input.focus(); };
      detail.append(title, el('p', '', `${vaults().find(v => v.path === p.vault)?.name || 'Outside this scope'} · ${p.id} · ${p.revision}`), el('p', '', p.body || p.text || ''), remove);
      list.append(detail);
    }
  }
  function search() {
    hide();
    const m = input.value.slice(0, input.selectionStart).match(/(?:^|\s)@([^@\n]{0,80})$/);
    if (!m) return;
    token = { from: input.selectionStart - m[1].length - 1, to: input.selectionStart };
    const q = m[1].toLowerCase();
    options = vaults().filter(v => v.open).flatMap(v => rows(v.path).filter(r => (r.title || '').toLowerCase().includes(q) || r.id.toLowerCase().startsWith(q))
      .slice(0, 8).map(r => ({ ...r, vault: v.path, label: v.name }))).slice(0, 16);
    active = 0; draw();
  }
  function draw() {
    matches.replaceChildren();
    if (!options.length) matches.append(el('span', 'agent-note', 'No matching fragments.'));
    options.forEach((o, i) => {
      const b = el('button', 'agent-idea', `${o.title || 'Untitled'} · ${o.label}`); b.type = 'button';
      b.setAttribute('aria-current', String(i === active)); b.onclick = () => pick(o); matches.append(b);
    });
  }
  async function pick(o) {
    if (!token || pending) return;
    const mark = token, before = input.value, gen = epoch;
    if (!pins.some(p => same(p, o)) && pins.length >= 4) { notify('Remove a pin before adding another (four maximum).'); return; }
    pending++;
    try {
      const note = await api.note(o.vault, o.id);
      if (epoch !== gen || token !== mark || before !== input.value || !vaults().some(v => v.open && v.path === o.vault)) return;
      if (!pins.some(p => same(p, o))) pins.push({ vault: o.vault, id: note.id, title: note.title, revision: note.revision, body: (note.body || '').slice(0, 6000) });
      input.setRangeText('', mark.from, mark.to, 'end'); hide(); paint(); changed(); input.focus();
    } catch (err) { notify(err); } finally { pending--; }
  }
  input.addEventListener('input', search);
  input.addEventListener('keydown', e => {
    if (!token || e.isComposing || !['ArrowDown', 'ArrowUp', 'Enter', 'Escape'].includes(e.key)) return;
    e.preventDefault(); e.stopImmediatePropagation();
    if (e.key === 'Escape') hide();
    else if (options.length && e.key === 'Enter') pick(options[active]);
    else if (options.length) { active = (active + (e.key === 'ArrowDown' ? 1 : -1) + options.length) % options.length; draw(); }
  });
  paint();
  return { selected: () => pins, pending: () => pending > 0, refresh() { ++epoch; hide(); paint(); }, clear() { pins = []; this.refresh(); } };
}
