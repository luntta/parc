// Actions only exist for completed turns. Both the live and restored transcript use this path.
export function answerActions(foot, { el, button, api, chat, index, parts, vaults, openSource, notify }) {
  const markdown = parts.filter(p => p.kind === 'text').map(p => p.text).join('\n\n');
  if (!markdown.trim()) return;
  const copy = button('Copy Markdown', { glyph: 'copy', onClick: async () => {
    try { await api.copyText(markdown); notify('Copied the answer as Markdown.'); } catch (err) { notify(err); }
  } });
  const review = button('Review & save…', { variant: 'outline', onClick: show });
  foot.append(copy, review);
  function show() {
    if (review.hidden) return;
    review.hidden = true;
    const box = el('section', 'answer-review'), select = el('select'), label = el('label', '', 'Destination vault ');
    const result = el('div'), cancel = button('Cancel', { onClick: close }), accept = button('Save fragment', { variant: 'default', onClick: save });
    const open = vaults().filter(v => v.open);
    for (const v of open) select.append(new Option(v.name, v.path));
    let sequence = 0, writing = false;
    label.append(select); box.append(el('h3', '', 'Review answer'), label, result, cancel, accept); foot.append(box);
    select.onchange = check; select.focus(); check();
    function close() { if (writing) return; ++sequence; box.remove(); review.hidden = false; review.focus(); }
    async function check() {
      const seq = ++sequence;
      accept.setAttribute('disabled', ''); result.textContent = 'Checking sources…';
      if (!select.value) { result.textContent = 'Reopen a vault from this chat first.'; return; }
      try {
        const r = await api.agentReview(chat, index, select.value);
        if (seq !== sequence) return;
        if (r.saved) { close(); review.textContent = 'Saved as fragment'; review.setAttribute('disabled', ''); return; }
        result.replaceChildren(el('h4', '', r.title), el('pre', 'answer-markdown', r.body));
        if (r.sources.length) {
          const list = el('ul', 'answer-sources');
          for (const source of r.sources) {
            const li = el('li'), go = button(source.title, { onClick: e => openSource(select.value, source, e) });
            li.append(go, ' · ', source.filename ? `${source.filename}, ${source.unit} ${source.part}` : source.id);
            list.append(li);
          }
          result.append(list);
        }
        for (const problem of r.problems) result.append(el('p', 'agent-error', problem));
        if (!r.problems.length) {
          result.append(el('p', 'agent-note', r.sources.length ? 'Source revisions checked. Review the interpretation before saving.' : 'This answer has no cited sources.'));
          accept.removeAttribute('disabled');
        }
      } catch (err) { if (seq === sequence) result.textContent = String(err.message || err); }
    }
    async function save() {
      if (writing || accept.hasAttribute('disabled')) return;
      writing = true; select.disabled = true; cancel.setAttribute('disabled', ''); accept.setAttribute('disabled', '');
      try {
        await api.agentAccept(chat, index, select.value);
        writing = false; close(); review.textContent = 'Saved as fragment'; review.setAttribute('disabled', ''); notify('Saved the reviewed answer.');
      } catch (err) {
        writing = false; select.disabled = false; cancel.removeAttribute('disabled'); notify(err); await check();
      }
    }
  }
}
