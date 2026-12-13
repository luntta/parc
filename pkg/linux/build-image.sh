#!/usr/bin/env bash
# Stage the Linux desktop package under an empty DESTDIR; never install on the build host.
set -euo pipefail
[[ $(uname -s) == Linux && $# == 1 ]] || { echo "Usage: $0 EMPTY_DESTDIR (on Linux)" >&2; exit 2; }
dest=$(realpath -- "$1")
mkdir -p -- "$dest"
[[ -z $(ls -A -- "$dest") ]] || { echo "Refusing non-empty DESTDIR: $dest" >&2; exit 1; }
here=$(cd -- "$(dirname -- "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
desktop=$root/parc-desktop
runtime=$dest/usr/lib/parc-capture
resources=$runtime/resources
app=$resources/app
build=$(mktemp -d)
trap 'rm -rf -- "$build"' EXIT

cd "$root"
target=$(realpath -m -- "${CARGO_TARGET_DIR:-target}")
cargo build --release --locked --target-dir "$target" -p parc-cli -p parc-server

# Build in isolation: never prune the developer's node_modules or ship their checkout.
cd "$build"
"$here/stage-whisper.sh" "$dest"
cp -- "$desktop"/{package.json,package-lock.json,*.js,*.mjs,languages.cjs,inbox-report.cjs} .
npm ci --include=dev --no-audit --no-fund
npm run build
node_modules/.bin/install-electron
mkdir -p -- "$runtime"
cp -a -- node_modules/electron/dist/. "$runtime/"
mv -- "$runtime/electron" "$runtime/parc-capture"
npm prune --omit=dev --no-audit --no-fund

mkdir -p -- "$app" "$resources/bin"
install -m755 -- "$target/release/"{parc,parc-server} "$resources/bin/"
# Preserve the userData name (and thus vaults, drafts and settings). The installed
# app has a reverse-DNS portal identity; npm start keeps its old window class.
node -e 'const { name, productName, version, main } = require("./package.json"); console.log(JSON.stringify({ name, productName, version, main, desktopName: "fi.luntta.parc.Capture.desktop" }))' > "$app/package.json"
mv -- node_modules dist "$app/"
install -m644 -- "$desktop"/{main,preload,backend,agent,agent-budget,answer-review,attachment-file,copilot,drafts,files,fragment-output,inbox-report,languages,models,omarchy,positions,settings,vault-watch,warm-speech,workspace-window}.cjs "$app/"
install -m644 -- "$desktop"/{index.html,capture.html,fonts.css,style.css,speech-worklet.js} "$app/"
install -Dm644 -- "$root/LICENSE" "$dest/usr/share/licenses/parc-capture/LICENSE"
mkdir -p -- "$dest/usr/bin" "$dest/usr/share/applications"
ln -s ../lib/parc-capture/parc-capture "$dest/usr/bin/parc-capture"
install -m644 -- "$here/"{fi.luntta.parc.Capture,parc-capture}.desktop "$dest/usr/share/applications/"

# Optional acceptance run with an explicitly supplied local model. Nothing is downloaded or copied into the image.
if [[ -n ${PARC_TEST_WHISPER_MODEL:-} ]]; then
  node "$here/check-dictation.cjs" "$dest" "$PARC_TEST_WHISPER_MODEL" "$build"/whisper.cpp-*/samples/jfk.wav
fi
