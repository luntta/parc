// Plain textarea completion for the small capture window. Load candidates only when
// a token is typed and never let a late result change a different vault or selection.
import { rank } from './rank.mjs';

export function captureToken(text, at) {
  const left = text.slice(text.lastIndexOf('\n', at - 1) + 1, at), right = text.slice(at);
  const wiki = /(?<!!)\[\[([^\[\]\n|]*)$/.exec(left);
  if (wiki) {
    const closing = /^[^\[\]\n|]*\]\]/.exec(right);
    return { kind: 'link', query: wiki[1], from: at - wiki[0].length, to: at + (closing?.[0].length || 0) };
  }
  const tag = /(?:^|\s)#([a-z][\w-]*|)$/i.exec(left);
  return tag && { kind: 'tag', query: tag[1], from: at - tag[1].length - 1, to: at + /^[\w-]*/.exec(right)[0].length };
}

export function captureAssist(input, list, { vault, listRows }) {
  let pending, seq = 0, items = [], current, active = 0;
  function hide() {
    seq++; items = []; current = null; list.hidden = true;
    input.removeAttribute('aria-activedescendant');
    list.replaceChildren();
  }
  function choose(i) {
    if (!current || !items[i] || input.readOnly || input.selectionStart !== current.at || input.selectionEnd !== current.at || input.value !== current.text || vault() !== current.vault) return hide();
    const { from, to } = current;
    input.setRangeText(items[i].insert, from, to, 'end');
    hide(); input.dispatchEvent(new Event('input', { bubbles: true }));
    // A completed hashtag still matches the grammar; don't immediately reopen its menu.
    hide();
  }
  function select(i) {
    active = i;
    [...list.children].forEach((li, n) => li.setAttribute('aria-selected', String(i === n)));
    input.setAttribute('aria-activedescendant', list.children[i].id);
    list.children[i].scrollIntoView({ block: 'nearest' });
  }
  async function update() {
    hide();
    const at = input.selectionStart, text = input.value, v = vault();
    if (document.activeElement !== input || input.readOnly || at !== input.selectionEnd || !v) return;
    const token = captureToken(text, at);
    if (!token) return;
    const mine = seq;
    if (!pending || pending.vault !== v) pending = { vault: v, data: listRows(v).then(rows => ({
      rows, tags: [...new Set(rows.flatMap(r => r.tags || []))].filter(t => /^[a-z][\w-]*$/i.test(t)).sort()
    })) };
    const request = pending;
    let data;
    try { data = await request.data; } catch { if (pending === request) pending = null; return; }
    if (seq !== mine || v !== vault() || input.selectionStart !== at || input.selectionEnd !== at || text !== input.value) return;
    items = token.kind === 'link' ? rank(data.rows, token.query).slice(0, 8).map(({r}) => ({
      label: r.title || 'Untitled', hint: r.type, insert: '[[' + r.id + ']]'
    })) : data.tags.filter(t => t.toLowerCase().startsWith(token.query.toLowerCase()) && t !== token.query).slice(0, 8)
      .map(t => ({ label: '#' + t, insert: '#' + t }));
    if (!items.length) return;
    current = { ...token, text, at, vault: v };
    list.replaceChildren(...items.map(({ label, hint }, i) => {
      const li = document.createElement('li'); li.className = 'assist-item';
      li.id = list.id + '-' + i; li.setAttribute('role', 'option'); li.textContent = label;
      if (hint) { const span = document.createElement('span'); span.className = 'assist-hint'; span.textContent = hint; li.append(span); }
      li.onpointerdown = e => { e.preventDefault(); choose(i); };
      return li;
    }));
    list.hidden = false; select(0);
  }
  input.addEventListener('input', e => e.isComposing ? hide() : update());
  input.addEventListener('click', update);
  input.addEventListener('blur', hide);
  input.addEventListener('keydown', e => {
    if (list.hidden || e.isComposing || e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') select((active + (e.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length);
    else if (!e.shiftKey && (e.key === 'Tab' || e.key === 'Enter')) choose(active);
    else if (e.key === 'Escape') hide();
    else { if (['ArrowLeft','ArrowRight','Home','End','Tab'].includes(e.key)) hide(); return; }
    e.preventDefault(); e.stopPropagation();
  });
  return { reset() { pending = null; hide(); } };
}
