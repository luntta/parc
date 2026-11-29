const test = require('node:test');
const assert = require('node:assert/strict');

async function editor(doc, anchor = 0, head = anchor, readonly = false) {
  const { EditorState } = await import('@codemirror/state');
  const { markdownLanguage } = await import('@codemirror/lang-markdown');
  const view = { state: EditorState.create({ doc, selection: { anchor, head }, extensions: [markdownLanguage, EditorState.readOnly.of(readonly)] }),
    dispatch(tr) { this.state = tr.state; }, text() { return this.state.doc.toString(); } };
  return view;
}

test('inline formatting preserves the selected text, its direction and backticks', async () => {
  const { formatInline } = await import('../editor-format.mjs');
  for (const [kind, plain, wrapped] of [['bold','fern','**fern**'], ['italic','fern','*fern*']]) {
    const v = await editor('say ' + plain + '.', 4 + plain.length, 4);
    formatInline(kind)(v); assert.equal(v.text(), 'say ' + wrapped + '.');
    assert.ok(v.state.selection.main.anchor > v.state.selection.main.head);
    formatInline(kind)(v); assert.equal(v.text(), 'say ' + plain + '.');
  }
  const v = await editor('x`y', 0, 3);
  formatInline('code')(v); assert.equal(v.text(), '``x`y``');
  formatInline('code')(v); assert.equal(v.text(), 'x`y');
  const padded = await editor(' some text ', 0, 11);
  formatInline('italic')(padded); assert.equal(padded.text(), ' *some text* ');
  const blank = await editor('word ', 5);
  formatInline('bold')(blank); assert.equal(blank.state.selection.main.head, 7);
  formatInline('bold')(blank); assert.equal(blank.text(), 'word ');
  const locked = await editor('kept', 0, 4, true);
  assert.equal(formatInline('italic')(locked), false); assert.equal(locked.text(), 'kept');
});

test('checkbox toggling keeps quote/list markers and skips fenced examples', async () => {
  const { toggleCheckbox } = await import('../editor-format.mjs');
  const text = '> 1. task\n- [x] done\nplain\n```md\n- [ ] code\n```';
  const v = await editor(text, 0, text.length);
  toggleCheckbox(v); assert.equal(v.text(), '> 1. [ ] task\n- [ ] done\n- [ ] plain\n```md\n- [ ] code\n```');
});

test('list indentation moves an item with descendants and respects ordered marker width', async () => {
  const { indentList } = await import('../editor-format.mjs');
  const text = '10. parent\n11. child\n    - nested\n12. another';
  const v = await editor(text, text.indexOf('child') + 1);
  assert.equal(indentList(1)(v), true);
  assert.equal(v.text(), '10. parent\n    11. child\n        - nested\n12. another');
  assert.equal(indentList(-1)(v), true); assert.equal(v.text(), text);
  assert.equal(indentList(1)(await editor('ordinary text', 3)), false);
});

test('outline includes underlined headings and nested sections, not heading examples in code', async () => {
  const { headings } = await import('../editor-outline.mjs');
  const { syntaxTree } = await import('@codemirror/language');
  const v = await editor('Title\n=====\n\n## Two ##\n\n```md\n# Example\n```\n\n> ### Quoted');
  const rows = headings(syntaxTree(v.state), v.state.doc);
  assert.deepEqual(rows.map(({title, level}) => [title, level]), [['Title',1], ['Two',2], ['Quoted',3]]);
  assert.equal(v.state.doc.lineAt(rows[2].at).number, 10);
});
