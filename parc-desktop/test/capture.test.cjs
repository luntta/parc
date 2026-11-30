const test = require('node:test');
const assert = require('node:assert/strict');

test('capture completions replace only the token around the caret', async () => {
  const { captureToken } = await import('../capture-assist.mjs');
  const complete = (text, insertion) => {
    const caret = text.indexOf('^'), value = text.replace('^', ''), t = captureToken(value, caret);
    return t && value.slice(0, t.from) + insertion + value.slice(t.to);
  };
  assert.equal(complete('One #fer^ry. Two', '#fresh'), 'One #fresh. Two');
  assert.equal(complete('[[Old^ name]], end', '[[ID]]'), '[[ID]], end');
  assert.equal(complete('Line\n[[Old^ and [[Other]]', '[[ID]]'), 'Line\n[[ID]] and [[Other]]');
  for (const value of ['path#fr^', '![[attach:doc^', '[[id|ali^', '[[split\nline^'])
    assert.equal(complete(value, 'ignored'), null);
});
