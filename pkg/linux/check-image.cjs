// Contract for the staged package. No GUI, global parc install, or existing vault required.
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const { createRequire } = require('node:module');
const image = fs.realpathSync(process.argv[2]);
const runtime = path.join(image, 'usr/lib/parc-capture');
const resources = path.join(runtime, 'resources');
const app = path.join(resources, 'app');
const manifest = require(path.join(app, 'package.json'));
const load = createRequire(path.join(app, manifest.main));
const entries = path.join(image, 'usr/share/applications');
const whisper = path.join(resources, 'bin/whisper-cli');
fs.accessSync(whisper, fs.constants.X_OK);
execFileSync(whisper, ['--help'], { env: { PATH: '' }, stdio: 'pipe' });
// Running on a packager's machine must not hide a dependency missing on end-user machines.
for (const file of process.arch === 'x64' ? [whisper + '.x86-64', whisper + '.x86-64-v3'] : [whisper]) {
  fs.accessSync(file, fs.constants.X_OK);
  const dynamic = execFileSync('readelf', ['-d', file], { encoding: 'utf8', env: { ...process.env, LC_ALL: 'C' } });
  for (const [, lib] of dynamic.matchAll(/\(NEEDED\).*?\[([^\]]+)\]/g)) {
    assert.match(lib, /^lib(?:c|m|dl|pthread|rt|gcc_s|stdc\+\+)\.so\.[0-9.]+$/, `unexpected host dependency: ${lib}`);
  }
}
for (const file of ['LICENSE', 'THIRD-PARTY']) fs.accessSync(path.join(image, 'usr/share/licenses/parc-capture/whisper.cpp', file));
assert.equal(fs.realpathSync(path.join(image, 'usr/bin/parc-capture')), path.join(runtime, 'parc-capture'));
assert.equal(manifest.productName, require('../../parc-desktop/package.json').productName);
assert.match(fs.readFileSync(path.join(entries, manifest.desktopName), 'utf8'), /^Exec=parc-capture$/m);
assert.match(fs.readFileSync(path.join(entries, 'parc-capture.desktop'), 'utf8'), /^Exec=parc-capture --capture$/m);
for (const file of ['main.cjs', 'preload.cjs', 'dist/graph-worker.js', 'dist/pdf.worker.mjs', 'speech-worklet.js']) {
  fs.accessSync(path.join(app, file));
}
for (const page of ['index.html', 'capture.html', 'fonts.css']) {
  const text = fs.readFileSync(path.join(app, page), 'utf8');
  for (const [, asset] of text.matchAll(/(?:href="|src="|url\()([^"#)]+?)(?:"|\))/g)) {
    fs.accessSync(path.join(app, asset));
  }
}
assert.ok(load('@microsoft/copilot-sdk').CopilotClient);
assert.ok(load('./answer-review.cjs').reviewAnswer);
assert.ok(load('./workspace-window.cjs').workspaceWindow);
for (const excluded of ['node_modules/electron', 'node_modules/esbuild', '.parc', 'test']) {
  assert.ok(!fs.existsSync(path.join(app, excluded)), 'unexpected in runtime: ' + excluded);
}
const home = fs.mkdtempSync(path.join(require('node:os').tmpdir(), 'parc-package-check-'));
try {
  // Bound parc init’s .gitignore discovery even if TMPDIR is itself in a checkout.
  fs.mkdirSync(path.join(home, '.git'));
  const env = { HOME: home, PATH: '/usr/bin', XDG_CONFIG_HOME: home, XDG_DATA_HOME: home };
  const vault = path.join(home, '.parc');
  execFileSync(path.join(resources, 'bin/parc'), ['--vault', vault, 'init', '--yes'], { env });
  const out = execFileSync(path.join(resources, 'bin/parc-server'), ['--vault', vault, '--no-background'], {
    env, input: '{"jsonrpc":"2.0","id":1,"method":"fragment.list","params":{}}\n', encoding: 'utf8'
  });
  const reply = JSON.parse(out.trim());
  assert.equal(reply.id, 1);
  assert.ok('result' in reply, out);
} finally {
  fs.rmSync(home, { recursive: true, force: true });
}
console.log('Verified staged desktop files, runtime assets, private whisper-cli, parc and JSON-RPC server.');
