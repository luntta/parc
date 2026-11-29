// The quick capture window: pick a vault and type, write, save, and it closes. Text in progress is kept
// locally, so closing the window by accident loses nothing; Esc asks before dropping it.
import '@luntta/aihio';
import { initSystemTheme } from './theme.js';
import { dictation } from './speech.js';
import { relatedPanel } from './related.js';
import { captureAssist } from './capture-assist.mjs';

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
let schemas = [], fields = {}, typesReady = false, schemaSeq = 0, wantedType;
const assist = captureAssist(body, $('qSuggestions'), { vault: () => $('qVault').value, listRows: api.list });
const tags = () => [...new Set($('qTags').value.split(/\s+/).map(t => t.replace(/^#+/, '').toLowerCase()).filter(Boolean))];
const when = new Intl.DateTimeFormat(undefined, { year: 'numeric', month: 'short' });
const related = relatedPanel($('qRelated'), {
  seed: () => initialized ? {
    vaults: [$('qVault').value], text: [$('qTitle').value, body.value].filter(Boolean).join('\n'), tags: tags()
  } : null,
  limit: 2, recall: api.recall, note: api.note, date: iso => when.format(new Date(iso)),
  link: source => {
    if (busy || phase !== 'idle' || source.vault !== $('qVault').value) return;
    insertAt(`[[${source.id}]]`, body.selectionStart, body.selectionEnd);
    body.focus();
  }
});

const empty = () => !$('qTitle').value.trim() && !$('qBody').value.trim();
const untouched = () => empty() && !tags().length && !Object.keys(fields).length;
function status(message, error = false) {
  $('qStatus').textContent = String(message?.message ?? message ?? '').replace(/^Error invoking remote method '[^']+': Error: /, '');
  $('qStatus').dataset.tone = error ? 'error' : '';
}
function keep() {
  if (finished || !initialized) return;
  remember.set(DRAFT, untouched() ? null : { vault: $('qVault').value, type: typesReady ? $('qType').value : wantedType, title: $('qTitle').value, body: body.value, tags: tags(), fields });
}
function controls() {
  const locked = busy || phase !== 'idle';
  $('qRelated').inert = locked;
  $('qTitle').readOnly = body.readOnly = locked;
  $('qVault').disabled = locked;
  $('qType').disabled = locked || !typesReady;
  $('qFields').inert = locked;
  $('qSave').toggleAttribute('disabled', locked || !typesReady);
  $('qSave').toggleAttribute('loading', busy);
  const recording = phase === 'recording', record = $('qRecord');
  record.toggleAttribute('disabled', !initialized || busy || (locked && !recording));
  $('qRecordLabel').textContent = recording ? 'Stop & transcribe' : phase === 'transcribing' ? 'Transcribing…' : 'Dictate';
  $('qCancel').hidden = phase === 'idle';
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
function renderFields() {
  const defs = schemas.find(s => s.name === $('qType').value)?.fields || [];
  const due = defs.find(f => f.name === 'due' && f.kind === 'date');
  const priority = defs.find(f => f.name === 'priority' && f.kind === 'enum');
  const date = $('qDue'), menu = $('qPriority');
  date.parentElement.hidden = !due;
  date.value = due ? fields.due || '' : '';
  menu.parentElement.hidden = !priority;
  menu.replaceChildren(new Option(priority?.default ? capital(priority.default) + ' (default)' : 'Not set', ''),
    ...(priority?.values || []).map(v => new Option(capital(v), v)));
  menu.value = priority?.values?.includes(fields.priority) ? fields.priority : '';
  fields = { ...(date.value && { due: date.value }), ...(menu.value && { priority: menu.value }) };
}
// Keep compatible choices; a slower reply for a previous vault must never unlock Save.
async function types(vault, chosen) {
  const mine = ++schemaSeq;
  wantedType = chosen;
  typesReady = false; controls(); $('qRetry').hidden = true;
  for (const id of ['qDue', 'qPriority']) $(id).parentElement.hidden = true;
  try {
    const list = (await api.schemas(vault)).filter(s => s.enabled !== false);
    if (mine !== schemaSeq) return;
    if (!list.length) throw new Error('No fragment types are enabled in this vault.');
    schemas = list;
    $('qType').replaceChildren(...list.map(s => new Option(capital(s.name), s.name)));
    $('qType').value = list.find(s => s.name === chosen)?.name || list.find(s => s.default)?.name || list[0].name;
    renderFields(); typesReady = true; controls(); keep();
  } catch (err) {
    if (mine !== schemaSeq) return;
    status(err, true); $('qRetry').hidden = false;
  }
}
async function save() {
  if (!initialized || !typesReady || finished || phase !== 'idle') return;
  if (busy || empty()) { if (empty()) status('Write something first.', true); return; }
  busy = true; controls();
  try {
    const note = await api.save($('qVault').value, { title: $('qTitle').value, body: body.value, type: $('qType').value, fields, tags: tags() });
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
  if (phase !== 'idle') return voice.stop(true);
  if (busy || !initialized || phase !== 'idle') return;
  if (untouched()) { remember.set(DRAFT, null); return window.close(); }
  const choice = await api.discard({ title: $('qTitle').value || body.value.split('\n')[0] || 'Quick capture', canSave: typesReady && !empty() });
  if (choice === 'save') return save();
  if (choice === 'discard') { finished = true; remember.set(DRAFT, null); window.close(); }
}

$('quick').addEventListener('submit', e => { e.preventDefault(); save(); });
$('qVault').addEventListener('change', () => {
  assist.reset(); related.reset(); related.now(); status('');
  types($('qVault').value, $('qType').value); keep();
});
$('qRetry').onclick = () => { status(''); types($('qVault').value, wantedType); };
$('qType').addEventListener('change', () => { renderFields(); keep(); });
for (const [id, key] of [['qDue', 'due'], ['qPriority', 'priority']]) $(id).addEventListener('input', () => {
  if ($(id).value) fields[key] = $(id).value; else delete fields[key];
  keep();
});
for (const input of [$('qTitle'), body, $('qTags')]) input.addEventListener('input', () => { keep(); related.changed(); });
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
    if (draft) {
      $('qTitle').value = draft.title || ''; body.value = draft.body || '';
      $('qTags').value = Array.isArray(draft.tags) ? draft.tags.join(' ') : ''; fields = draft.fields || {};
      status('Restored what you were writing.');
    }
    initialized = true; types($('qVault').value, draft?.type); related.now();
  } catch (err) { status(err, true); }
  $('qBody').focus();
})();
