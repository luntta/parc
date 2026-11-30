// UTF-16 code units. Tool records and encrypted reasoning are retained locally; only the
// provider's view is trimmed. Keep call/output pairs even when no output budget remains.
const PER_RESULT = 30000, TOTAL = 60000;
function budget() {
  let left = TOTAL;
  return text => {
    const shown = text.slice(0, Math.min(left, PER_RESULT));
    left -= shown.length;
    return shown;
  };
}
function boundedInput(items, current = items.length, calls = {}) {
  const take = budget(), seen = new Set(), out = [...items];
  for (let i = out.length - 1; i >= 0; --i) {
    const item = out[i];
    if (item.type !== 'function_call_output') continue;
    const original = item.output.slice(0, calls[item.call_id]?.length ?? item.output.length);
    const text = i < current && seen.has(original) ? '' : take(original);
    seen.add(original);
    if (text !== item.output) out[i] = { ...item, output: text };
  }
  // Older pin bundles are neither part of the question nor selected evidence this turn.
  return out.flatMap((item, i) => {
    if (item.role !== 'developer' || !item.content?.[0]?.text?.startsWith('Saved fragments selected by the user')) return [item];
    return i < current ? [] : [{ ...item, role: 'user' }];
  });
}
module.exports = { budget, boundedInput, PER_RESULT, TOTAL };
