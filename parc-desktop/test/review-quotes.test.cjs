const test = require('node:test'), assert = require('node:assert/strict');
const { reviewAnswer, toolEvidence } = require('../answer-review.cjs');
const id = '01JQ7V3XKP5GQZ2N8R6T1WBMVH', other = '01JQ7V3XKP5GQZ2N8R6T1WBMVJ', rev = '0000000000000001';
const body = `Real words. A reference to [[${other}]] is not a read of that fragment.`;
const evidence = [{ id, revision: rev, vault: 'local', text: body }];
const check = text => reviewAnswer({ turn: { parts: [{ kind: 'text', text }] }, destination: 'local', evidence,
  read: async () => ({ id, revision: rev, body }) });
test('source IDs inside evidence are not evidence; code examples are not citations', async () => {
  assert.ok((await check(`Claim [[${other}]].`)).problems.length);
  assert.deepEqual((await check('Example:\n\n```js\nconst sample = "[[example]]";\n```')).problems, []);
  assert.ok((await check(`“Made up” [[${id}]].`)).problems.length);
  assert.ok((await check(`> Real words.\n> Invented continuation.\n\n[[${id}]]`)).problems.length);
  assert.deepEqual((await check(`> Real words.\n\n[[${id}]]`)).problems, []);
  assert.ok((await check(`[[${id}]] pp. 1–3`)).problems.length);
  assert.ok((await check(`[[${id}]] slide 4`)).problems.length);
  const text = 'note: ' + id + '\n' + other, start = Buffer.byteLength('note: ' + id + '\n');
  assert.deepEqual(toolEvidence({ path: 'local', evidence: [{ id: other, revision: rev, start, end: start + 26 }] }, text.slice(0, -4)), []);
});
