// Selection is local to the sidebar's scope. Review captures exact file
// revisions; retry always requires a fresh review (no automatic overwrites).
export function bulkActions({ $, el, key, name, api, statuses, isDirty, refresh, list, status, cleanError, busy }) {
  const selected = new Map(), dialog = $('bulkDialog'), op = $('bulkAction'), tag = $('bulkTag'), choice = $('bulkStatus');
  let active = false, working = false, review = [], phase = 'closed', generation = 0;
  const verb = { tag: 'Tag', status: 'Update', archive: 'Archive', trash: 'Move to trash' };
  const sync = () => {
    $('bulkToggle').setAttribute('aria-pressed', String(active)); $('bulkBar').hidden = !active;
    $('bulkCount').textContent = `${selected.size} selected`;
    $('bulkReview').toggleAttribute('disabled', !selected.size || working);
  };
  function reset() { generation++; active = false; selected.clear(); sync(); }
  $('bulkToggle').onclick = () => {
    if (busy() || working) return;
    if (active) reset();
    else { active = true; op.value = 'tag'; tag.value = ''; sync(); }
    list();
  };
  function toggle(r) {
    if (!active || working) return;
    if (selected.has(key(r))) selected.delete(key(r));
    else if (selected.size < 200) selected.set(key(r), r);
    else { status('Review up to 200 fragments at a time.'); return; }
    for (const b of $('recent').querySelectorAll('.side-row[aria-pressed]')) b.setAttribute('aria-pressed', String(selected.has(b.dataset.key)));
    sync();
  }
  function value() { return op.value === 'tag' ? tag.value.trim().replace(/^#/, '') : choice.value; }
  function reason(r) {
    if (r.error) return r.error;
    if (isDirty(r)) return 'Save or discard the open draft first.';
    if (op.value === 'status' && !statuses(r).includes(value())) return 'Status not available for this type.';
    if (op.value === 'tag' && !/^[^\s#][^\s]{0,99}$/u.test(value())) return 'Enter one tag without spaces.';
    return '';
  }
  function preview(r) {
    const skip = reason(r); if (skip) return skip;
    if (op.value === 'status') return `${r.status || 'No status'} → ${value()}`;
    if (op.value === 'tag') return r.tags.includes(value()) ? 'Already tagged' : `Add #${value()}`;
    if (op.value === 'archive') return r.archived ? 'Already archived' : 'Leave default searches';
    return 'Move to vault trash';
  }
  function rows(result = false) {
    $('bulkItems').replaceChildren(...review.map(r => {
      const li = el('li'); li.append(el('span', '', r.title || 'Untitled'), el('small', '', `${name(r.vault)} · ${r.type} · ${result ? r.outcome : preview(r)}`)); return li;
    }));
  }
  function showPlan() {
    if (phase !== 'review') return;
    const n = review.filter(r => !reason(r)).length;
    $('bulkTagLabel').hidden = op.value !== 'tag'; $('bulkStatusLabel').hidden = op.value !== 'status';
    $('bulkFeedback').textContent = `${n} of ${review.length} ready. Skipped fragments stay selected.`;
    $('bulkApply').textContent = `${verb[op.value]} (${n})`; $('bulkApply').toggleAttribute('disabled', !n);
    rows();
  }
  async function begin() {
    if (!selected.size || working || busy()) return;
    const run = ++generation; phase = 'loading'; review = []; $('bulkForm').hidden = true;
    $('bulkItems').replaceChildren(); $('bulkFeedback').textContent = 'Reading saved revisions…';
    $('bulkSummary').textContent = 'Only the saved revisions listed here will be changed.';
    $('bulkApply').hidden = false; $('bulkApply').toggleAttribute('disabled', true);
    dialog.open();
    // Read only what the user selected. Drop each full body after extracting
    // the small review record, and abandon reads if the dialog is dismissed.
    const snapshots = [];
    for (const r of selected.values()) {
      if (run !== generation) return;
      try {
        const f = await api.note(r.vault, r.id);
        if (!f.revision) throw new Error('Missing saved revision.');
        snapshots.push({ vault: r.vault, id: f.id, type: f.type, title: f.title, revision: f.revision, tags: f.tags || [], status: f.status, archived: !!f.archived });
      } catch (e) { snapshots.push({ ...r, error: cleanError(e) }); }
    }
    if (run !== generation) return;
    review = snapshots;
    const options = [...new Set(review.flatMap(r => statuses(r)))].sort();
    choice.replaceChildren(new Option('Choose status…', ''), ...options.map(s => new Option(s, s)));
    phase = 'review'; $('bulkForm').hidden = false; showPlan();
  }
  async function apply() {
    if (phase !== 'review' || working) return;
    const ready = review.filter(r => !reason(r)), operation = op.value, val = value();
    if (!ready.length) return;
    for (const r of review) r.outcome = reason(r);
    working = true; phase = 'writing'; dialog.setAttribute('aria-busy', 'true'); sync();
    $('bulkForm').hidden = true; $('bulkApply').toggleAttribute('disabled', true); $('bulkFeedback').textContent = 'Applying reviewed action…';
    const saved = [];
    try {
      let trash;
      if (operation === 'trash') {
        trash = await api.trashReviewed(ready.map(({ vault, id, revision }) => ({ vault, id, revision })));
        if (!trash) { phase = 'review'; $('bulkForm').hidden = false; showPlan(); return; }
      }
      for (const [i, r] of ready.entries()) {
        try {
          const unchanged = operation === 'tag' && r.tags.includes(val) || operation === 'archive' && r.archived || operation === 'status' && r.status === val;
          let result;
          if (unchanged) {
            // Even a no-op must not claim success against a stale review.
            result = { conflict: (await api.note(r.vault, r.id)).revision !== r.revision };
          } else if (operation === 'trash') result = trash[i];
          else if (operation === 'archive') result = await api.archive(r.vault, r.id, true, r.revision);
          else result = await api.update(r.vault, r.id, operation === 'tag' ? { tags: [...r.tags, val] } : { fields: { status: val } }, r.revision);
          if (result.conflict) throw new Error('Changed since review. Review again.');
          if (result.error) throw new Error(result.error);
          r.outcome = result.warnings?.join('; ') || (unchanged ? 'Already set' : 'Applied');
          selected.delete(key(r)); if (!unchanged) saved.push(r);
        } catch (e) { r.outcome = cleanError(e); }
      }
      rows(true); phase = 'result';
      $('bulkFeedback').textContent = `${review.length - selected.size} finished; ${selected.size} remain selected.`;
      $('bulkApply').hidden = true;
      if (!selected.size) active = false;
      await refresh(saved, operation);
    } catch (e) {
      $('bulkFeedback').textContent = cleanError(e); $('bulkApply').hidden = true;
    } finally { working = false; dialog.removeAttribute('aria-busy'); sync(); list(); }
  }
  dialog.addEventListener('aihio-before-close', e => {
    if (working) { e.preventDefault(); return; }
    generation++; phase = 'closed'; review = [];
    if (!active) requestAnimationFrame(() => $('bulkToggle').focus());
  });
  $('bulkReview').onclick = () => begin().catch(status); $('bulkApply').onclick = () => apply().catch(status);
  op.onchange = choice.onchange = tag.oninput = showPlan;
  return { reset, get active() { return active; }, attach(b, r) {
    b.setAttribute('aria-pressed', String(selected.has(key(r)))); b.onclick = () => toggle(r);
  } };
}
