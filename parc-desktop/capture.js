// The quick capture window: pick a vault and type, write, save, and it closes. Text in progress is kept
// locally, so closing the window by accident loses nothing; Esc asks before dropping it.
import '@luntta/aihio';
import { initSystemTheme } from './theme.js';
import { dictation } from './speech.js';
import { relatedPanel } from './related.js';

const $ = id => document.getElementById(id), api = window.parc;
initSystemTheme(api);
const DRAFT = 'parc.quickDraft', SCOPE = 'parc.scope';
const remember = {
  get(k) { try { return JSON.parse(localStorage.getItem(k)); } catch { return null; } },
  set(k, v) { try { if (v == null) localStorage.removeItem(k); else localStorage.setItem(k, JSON.stringify(v)); } catch { /* not persisted */ } }
};
const capital = s => s ? s[0].toUpperCase() + s.slice(1).replace(/[-_]/g, ' ') : '';
const isMac = /Mac/.test(navigator.platform);
$('qSaveKey').textContent = isMac ? '⌘S' : 'Ctrl S';
let busy = false, finished = false, initialized = false;
let phase = 'idle', selection;
const body = $('qBody');
const when = new Intl.DateTimeFormat(undefined, { year: 'numeric', month: 'short' });
const related = relatedPanel($('qRelated'), {
  seed: () => initialized ? {
    vaults: [$('qVault').value], text: [$('qTitle').value, body.value].filter(Boolean).join('\n'), tags: []
  } : null,
  limit: 2, recall: api.recall, note: api.note, date: iso => when.format(new Date(iso)),
  link: source => {
    if (busy || phase !== 'idle' || source.vault !== $('qVault').value) return;
    insertAt(`[[${source.id}]]`, body.selectionStart, body.selectionEnd);
    body.focus();
  }
});

const empty = () => !$('qTitle').value.trim() && !$('qBody').value.trim();
function status(message, error = false) {
  $('qStatus').textContent = String(message?.message ?? message ?? '').replace(/^Error invoking remote method '[^']+': Error: /, '');
  $('qStatus').dataset.tone = error ? 'error' : '';
}
function keep() {
  if (finished || !initialized) return;
  remember.set(DRAFT, empty() ? null : { vault: $('qVault').value, type: $('qType').value, title: $('qTitle').value, body: $('qBody').value });
}
function controls() {
  const locked = busy || phase !== 'idle';
  $('qRelated').inert = locked;
  $('qTitle').readOnly = body.readOnly = locked;
  $('qVault').disabled = $('qType').disabled = locked;
  $('qSave').toggleAttribute('disabled', locked);
  $('qSave').toggleAttribute('loading', busy);
  const recording = phase === 'recording', record = $('qRecord');
  record.toggleAttribute('disabled', !initialized || busy || (locked && !recording));
  $('qRecordLabel').textContent = recording ? 'Stop & transcribe' : phase === 'transcribing' ? 'Transcribing…' : 'Dictate';
  $('qCancel').hidden = !recording;
  document.querySelector('.quick-keys').hidden = locked;
}
function insertAt(text, from, to) {
  const before = from && !/\s/.test(body.value[from - 1]) ? ' ' : '';
  const after = to < body.value.length && !/[\s.,;:!?)]/.test(body.value[to]) ? ' ' : '';
  body.setRangeText(before + text + after, from, to, 'end');
  body.dispatchEvent(new Event('input', { bubbles: true }));
}
const voice = dictation(api, next => {
  phase = next; controls();
  if (next === 'idle') body.focus();
  if (next === 'recording') $('qRecord').querySelector('button')?.focus();
}, message => status(message, message instanceof Error), text => {
  insertAt(text, ...selection); related.now();
});
$('qRecord').addEventListener('click', () => {
  if (phase === 'recording') return voice.stop();
  if (!initialized || busy || phase !== 'idle') return;
  selection = [body.selectionStart, body.selectionEnd];
  voice.start();
});
$('qCancel').addEventListener('click', () => voice.stop(true));
// The vault's types that are on; a capture starts as the vault's default unless a draft chose another.
async function types(vault, chosen) {
  let list = [];
  try { list = (await api.schemas(vault)).filter(s => s.enabled !== false); } catch { /* an unreadable vault still takes notes */ }
  const names = list.map(s => s.name), start = list.find(s => s.default)?.name || names[0] || 'note';
  if (!names.length) names.push('note');
  $('qType').replaceChildren(...names.map(n => new Option(capital(n), n)));
  $('qType').value = names.includes(chosen) ? chosen : start;
}
async function save() {
  if (!initialized || finished || phase !== 'idle') return;
  if (busy || empty()) { if (empty()) status('Write something first.', true); return; }
  busy = true; controls();
  try {
    const note = await api.save($('qVault').value, { title: $('qTitle').value, body: $('qBody').value, type: $('qType').value, fields: {}, tags: [] });
    finished = true; remember.set(DRAFT, null);
    status(`Saved “${note.title}”.`);
    window.close();
  } catch (err) { status(err, true); }
  finally {
    if (!finished) {
      busy = false; controls();
    }
  }
}
async function close() {
  if (phase === 'recording') return voice.stop(true);
  if (busy || !initialized || phase !== 'idle') return;
  if (empty()) { remember.set(DRAFT, null); return window.close(); }
  const choice = await api.discard({ title: $('qTitle').value || $('qBody').value.split('\n')[0], canSave: true });
  if (choice === 'save') return save();
  if (choice === 'discard') { finished = true; remember.set(DRAFT, null); window.close(); }
}

$('quick').addEventListener('submit', e => { e.preventDefault(); save(); });
$('qVault').addEventListener('change', () => {
  related.reset(); related.now();
  types($('qVault').value, $('qType').value); keep();
});
for (const input of [$('qTitle'), body]) input.addEventListener('input', () => related.changed());
for (const id of ['qType', 'qTitle', 'qBody']) $(id).addEventListener('input', keep);
$('qTitle').addEventListener('keydown', e => { if (e.key === 'Enter' && !e.isComposing && !(e.ctrlKey || e.metaKey)) { e.preventDefault(); $('qBody').focus(); } });
document.addEventListener('keydown', e => {
  const ctrl = (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey;
  if (ctrl && (e.key === 'Enter' || e.key.toLowerCase() === 's')) { e.preventDefault(); save(); }
  else if (e.key === 'Escape' && !e.target.closest?.('select')) { e.preventDefault(); close(); }
});
window.addEventListener('beforeunload', keep);

(async () => {
  try {
    const vaults = await api.vaults(), draft = remember.get(DRAFT), last = remember.get(SCOPE);
    $('qVault').replaceChildren(...vaults.map(v => new Option(v.name, v.path)));
    const known = p => vaults.some(v => v.path === p);
    $('qVault').value = known(draft?.vault) ? draft.vault : known(last) ? last : vaults[0].path;
    await types($('qVault').value, draft?.type);
    if (draft) { $('qTitle').value = draft.title || ''; $('qBody').value = draft.body || ''; status('Restored what you were writing.'); }
    initialized = true; controls(); related.now();
  } catch (err) { status(err, true); }
  $('qBody').focus();
})();
