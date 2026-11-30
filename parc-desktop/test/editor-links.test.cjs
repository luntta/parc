const test = require('node:test');
const assert = require('node:assert/strict');

test('external link targets come from Markdown destinations; code, images and non-web schemes stay inert', async () => {
  const { externalRange } = await import('../editor-external.mjs');
  const { EditorState } = await import('@codemirror/state');
  const { markdownLanguage } = await import('@codemirror/lang-markdown');
  const ranges = s => {
    const doc = EditorState.create({ doc: s }).doc, items = [];
    markdownLanguage.parser.parse(s).iterate({ enter(n) {
      const r = externalRange(n.node, doc);
      if (r) items.push([doc.sliceString(r.from, r.to), r.url]);
    } });
    return items;
  };
  assert.deepEqual(ranges('[Guide](https://example.test/docs "Docs")'), [['Guide', 'https://example.test/docs']]);
  assert.deepEqual(ranges('<person@example.test>'), [['person@example.test', 'mailto:person@example.test']]);
  assert.deepEqual(ranges('http://example.test/help'), [['http://example.test/help', 'http://example.test/help']]);
  for (const source of ['[Local](file:///path)', '[Relative](./doc)', '![Picture](https://example.test/p)', '`https://example.test`'])
    assert.deepEqual(ranges(source), []);
});
