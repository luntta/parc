const test = require('node:test'), assert = require('node:assert/strict'), fs = require('node:fs/promises');
const { benchmark, scorefile } = require('../bench/answers.cjs');
test('read-only synthetic Agent answer scorecard', async () => assert.equal(await benchmark(), await fs.readFile(scorefile, 'utf8')));

test('the same accurate citation cannot rescue the labeled unsupported inference', () => {
  const { interpretationOf } = require('../bench/answers.cjs');
  const [label] = require('../../parc-core/tests/fixtures/recall/ferry.json').cases;
  const evidence = { label, citationsOK: true, expectedCitations: 1, totalCitations: 1 };
  assert.equal(interpretationOf({ ...evidence, answer: label.useful_inference }), 'supported');
  assert.equal(interpretationOf({ ...evidence, answer: label.unsupported_inference }), 'unsupported claim');
  assert.equal(interpretationOf({ ...evidence, answer: label.useful_inference, citationsOK: false }), 'unsupported connection');
});
