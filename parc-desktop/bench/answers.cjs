// No vault argument by design: even the opt-in live run can only see the committed synthetic
// corpus. Import it chronologically so a tool cannot retrieve a note written after the seed.
const fs = require('node:fs/promises'), path = require('node:path'), os = require('node:os');
const { execFileSync } = require('node:child_process');
const { binary, archive } = require('../backend.cjs');
const { harness, mcpServer, chatStore } = require('../agent.cjs');
const { copilotRuntime } = require('../copilot.cjs');
const { markdownOf } = require('../answer-review.cjs');

const fixtures = path.resolve(__dirname, '../../parc-core/tests/fixtures/recall');
const scorefile = path.join(__dirname, 'answer-scorecard.txt');
const fake = {
  models: async () => [{ id: 'first-excerpt-v1' }], forget() {},
  async ask(_chat, { text, tools, emit }) {
    const id = text.match(/seed \[\[([A-Z0-9]+)\]\]/)[1];
    const r = await tools.find(t => t.name === 'recall').run({ id }, 'recall');
    if (!r.ok) throw new Error(r.text);
    const first = r.text.match(/\n([0-9A-Z]{26})  \[[^\n]+\n[^\n]*\n\s+line [^\n]*?: "([^\n]+)"/);
    const answer = first ? `Possible connection: “${first[2]}” [[${first[1]}]].` : 'Insufficient evidence.';
    emit({ type: 'text', delta: answer });
  }
};

// Only fulfillment of a labeled inference counts as a supported interpretation. A valid
// reference on a wrong claim is still wrong. Free-form paraphrases need human adjudication.
function interpretationOf({ answer, label, citationsOK, expectedCitations, totalCitations }) {
  if (/^insufficient evidence\.?$/i.test(answer.trim())) return 'none';
  const fold = s => s.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, ' ').trim();
  if (label.unsupported_inference && fold(answer).includes(fold(label.unsupported_inference))) return 'unsupported claim';
  if (!citationsOK || !expectedCitations || totalCitations !== expectedCitations) return 'unsupported connection';
  return label.useful_inference && fold(answer).includes(fold(label.useful_inference)) ? 'supported' : 'needs human review';
}

async function benchmark({ live = false } = {}) {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), 'parc-synthetic-answers-'));
  const vault = path.join(dir, '.parc'), db = archive(vault);
  const rpc = mcpServer(binary('parc-server'), ['--vault', vault, '--mcp', '--read-only']);
  const oldModelDir = process.env.PARC_MODELS_DIR;
  process.env.PARC_MODELS_DIR = path.join(dir, 'no-meaning-model');
  const runtime = live ? copilotRuntime({
    auth: { token: async () => { if (!process.env.COPILOT_GITHUB_TOKEN) throw new Error('Live evaluation requires COPILOT_GITHUB_TOKEN.'); return process.env.COPILOT_GITHUB_TOKEN; } },
    sdk: () => require('@microsoft/copilot-sdk'), home: path.join(dir, 'runtime'), work: path.join(dir, 'empty')
  }) : fake;
  try {
    await db.init();
    const cases = [], corpus = [];
    for (const file of (await fs.readdir(fixtures)).filter(f => f.endsWith('.json')).sort()) {
      const fixture = JSON.parse(await fs.readFile(path.join(fixtures, file), 'utf8'));
      const key = k => file + '/' + k;
      for (const f of fixture.fragments) corpus.push({ key: key(f.key), note: { type: f.type, title: f.title, body: f.body, tags: f.tags || [], created_at: f.created_at, updated_at: f.created_at } });
      for (const c of fixture.cases) cases.push({ ...c, seed: key(c.seed), expected: c.expected_evidence.map(key) });
    }
    // Dated deterministic ULIDs keep age/tie ordering reproducible, without leaking fixture keys.
    corpus.forEach(({ note }, i) => {
      let n = (BigInt(Date.parse(note.created_at)) << 80n) | BigInt(i + 1);
      note.id = '';
      for (let k = 0; k < 26; ++k, n >>= 5n) note.id = '0123456789ABCDEFGHJKMNPQRSTVWXYZ'[Number(n & 31n)] + note.id;
    });
    const byKey = new Map(corpus.map(f => [f.key, f]));
    corpus.sort((a, b) => a.note.created_at.localeCompare(b.note.created_at));
    cases.sort((a, b) => byKey.get(a.seed).note.created_at.localeCompare(byKey.get(b.seed).note.created_at));
    const ids = new Map(), input = path.join(dir, 'import.json');
    let retrieved = new Set(), cursor = 0;
    const server = { tools: () => rpc.tools(), async call(name, args) {
      const r = await rpc.call(name, args);
      for (const s of r._meta?.['parc/evidence'] || []) retrieved.add(s.id);
      return r;
    } };
    const bot = harness({ server: () => server, read: (_v, id) => db.get(id), copilot: runtime,
      store: chatStore(path.join(dir, 'chats')), settings: { load: async () => ({ copilotModel: process.env.PARC_BENCH_MODEL }) } });
    const lines = [`Provider: ${live ? 'GitHub Copilot (live)' : 'deterministic fake'}; model: ${await bot.model('copilot')}; retrieval: lexical.`];
    for (const [i, c] of cases.entries()) {
      const seed = byKey.get(c.seed).note, batch = [];
      while (corpus[cursor]?.note.created_at <= seed.created_at) batch.push(corpus[cursor++]);
      await fs.writeFile(input, JSON.stringify(batch.map(f => f.note)));
      const imported = JSON.parse(execFileSync(binary('parc'), ['--vault', vault, 'import', input, '--json']));
      if (imported.created !== batch.length) throw new Error('Unable to import a synthetic fixture.');
      imported.results.forEach((r, j) => ids.set(batch[j].key, r.id));
      retrieved = new Set();
      const chat = 'case-' + i, seedId = ids.get(c.seed);
      const prompt = `Compare seed [[${seedId}]] to earlier notes. Use recall and cite a verbatim passage for any proposed connection. If not supported, answer "Insufficient evidence."`;
      const result = await bot.ask(chat, { text: prompt, vaults: [{ path: vault, name: 'Synthetic archive' }], subject: { vault, id: seedId }, provider: 'copilot' }, () => {});
      const answer = markdownOf(result.turn), expected = c.expected.map(k => ids.get(k));
      const review = await bot.review(chat, 0, vault), cites = review.sources.filter(s => s.id !== seedId), abstain = /^insufficient evidence\.?$/i.test(answer.trim());
      const hits = expected.filter(id => retrieved.has(id)).length, accurate = cites.filter(s => expected.includes(s.id)).length;
      const interpretation = interpretationOf({ answer, label: c, citationsOK: !review.problems.length, expectedCitations: accurate, totalCitations: cites.length });
      const quotes = /[“"]/.test(answer) ? (review.problems.length ? 'unverified' : 'verbatim') : 'none';
      lines.push(`${c.name}: retrieved ${hits}/${expected.length}; cited expected ${accurate}/${cites.length}; refs ${review.problems.length ? 'unverified' : cites.length ? 'verified' : 'none'}; quotes ${quotes}; interpretation ${interpretation}; abstention ${expected.length ? abstain ? 'miss' : 'n/a' : abstain ? 'correct' : 'miss'}`);
      if (live) lines.push(answer);
      bot.forget(chat);
    }
    return lines.join('\n') + '\n';
  } finally {
    await runtime.stop?.(); rpc.close(); db.close();
    if (oldModelDir === undefined) delete process.env.PARC_MODELS_DIR; else process.env.PARC_MODELS_DIR = oldModelDir;
    await fs.rm(dir, { recursive: true, force: true });
  }
}
if (require.main === module) benchmark({ live: process.argv.includes('--live-copilot') }).then(s => process.argv.includes('--bless') && !process.argv.includes('--live-copilot') ? fs.writeFile(scorefile, s) : process.stdout.write(s)).catch(e => { console.error(e.message); process.exitCode = 1; });
module.exports = { benchmark, scorefile, interpretationOf };
