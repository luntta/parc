// Exercise actual CodeMirror widgets: one long unbreakable child can widen the
// editable flex item, sending even ordinary paragraphs underneath Related.
const assert = require('node:assert/strict');

module.exports = async function checkEditorWrapping({ store, js, until }) {
  const title = 'Review the proposed fragment and its supporting notes '.repeat(3).trim();
  const token = 'reference'.repeat(24);
  const target = await store.save({ title, body: 'Supporting note.' });
  const doc = await store.save({ title: 'Editor wrapping fixture', body: [
    'Keep this ordinary paragraph inside the writing column. '.repeat(4),
    `- See [[${target.id}]] for context.`,
    `Alias: [[${target.id}|${token}]] p. 12`,
    `File: ![[attach:${token}.txt]]`,
    `Editing [[${target.id}]]`
  ].join('\n\n') });
  const row = `[...document.querySelectorAll('#recent .row')].find(r => r.querySelector('.row-title').textContent === ${JSON.stringify(doc.title)})`;
  await until(`!!${row}`); await js(`${row}.click()`);
  await until(`document.querySelector('[data-current] .doc-title')?.value === ${JSON.stringify(doc.title)}`);
  await until("!!document.querySelector('[data-current] .draft .md-attach') && document.body.dataset.phase === 'idle'");
  await js(`(() => {
    const body = document.querySelector('[data-current] .draft .cm-content');
    body.focus();
    const line = [...body.querySelectorAll('.cm-line')].find(l => l.textContent.startsWith('Editing '));
    window.getSelection().collapse(line.firstChild, 0);
  })()`);
  await until(`document.querySelector('[data-current] .md-wikihint')?.textContent === ${JSON.stringify(title)} && !!document.querySelector('[data-current] .md-attach')`);

  const scroll = "document.querySelector('[data-current] .draft').closest('.scroll')";
  try {
    for (const [width, columns] of [[900, 2], [560, 1]]) {
      await js(`${scroll}.style.width = '${width}px'`);
      const result = await js(`new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => {
        const pane = ${scroll}, draft = pane.querySelector('.draft'), layout = pane.querySelector('.doc-layout');
        const box = draft.getBoundingClientRect(), range = document.createRange(), overflow = [];
        const text = document.createTreeWalker(draft.querySelector('.cm-content'), NodeFilter.SHOW_TEXT);
        while (text.nextNode()) {
          range.selectNodeContents(text.currentNode);
          if ([...range.getClientRects()].some(r => r.width && (r.right > box.right + 1 || r.left < box.left - 1)))
            overflow.push(text.currentNode.textContent.slice(0, 40));
        }
        resolve({ columns: getComputedStyle(layout).gridTemplateColumns.split(' ').length, overflow,
          labels: [...draft.querySelectorAll('.md-wiki')].map(n => n.textContent) });
      })))`);
      assert.equal(result.columns, columns);
      assert.ok(result.labels.includes(title) && result.labels.some(label => label.includes(token)));
      assert.deepEqual(result.overflow, [], `text outside the editor at ${width}px`);
    }
  } finally { await js(`${scroll}.style.removeProperty('width')`); }
};
