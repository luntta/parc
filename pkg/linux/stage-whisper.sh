#!/usr/bin/env bash
# Called from the fresh build-image scratch directory. No models or samples are installed.
set -euo pipefail
dest=${1:?missing image destination}
here=$(cd -- "$(dirname -- "$0")" && pwd)
source "$here/whisper-source.sh"

if [[ -n ${PARC_WHISPER_ARCHIVE:-} ]]; then
  cp -- "$PARC_WHISPER_ARCHIVE" "$whisper_archive"
else
  curl --fail --location --silent --show-error --retry 3 --proto '=https' --output "$whisper_archive" "$whisper_url"
fi
printf '%s  %s\n' "$whisper_sha256" "$whisper_archive" | sha256sum --check --strict -
tar -xzf "$whisper_archive"
src="whisper.cpp-$whisper_version"
patch --batch --fuzz=0 -d "$src" -p1 < "$here/whisper-static-cli.patch"

# Link whisper and ggml into the CLI. Generic x86-64, not the build machine's ISA.
# No accelerator SDK, OpenMP, FFmpeg, runtime plugin discovery or model downloader.
cmake -S "$src" -B whisper-build -DCMAKE_BUILD_TYPE=Release -DBUILD_SHARED_LIBS=OFF \
  -DWHISPER_BUILD_IS_DEV=OFF -DWHISPER_BUILD_EXAMPLES=ON -DWHISPER_BUILD_SERVER=OFF -DWHISPER_BUILD_TESTS=OFF \
  -DWHISPER_CURL=OFF -DWHISPER_COMMON_FFMPEG=OFF -DWHISPER_USE_SYSTEM_GGML=OFF \
  -DGGML_BACKEND_DL=OFF -DGGML_OPENMP=OFF -DGGML_NATIVE=OFF -DGGML_LLAMAFILE=OFF \
  -DGGML_SSE42=OFF -DGGML_AVX=OFF -DGGML_AVX2=OFF -DGGML_FMA=OFF -DGGML_F16C=OFF -DGGML_BMI2=OFF
build_cli() { cmake --build whisper-build --target whisper-cli --parallel "${CMAKE_BUILD_PARALLEL_LEVEL:-4}"; }
build_cli
cli="$dest/usr/lib/parc-capture/resources/bin/whisper-cli"
if [[ $(uname -m) == x86_64 ]]; then
  install -Dm755 whisper-build/bin/whisper-cli "$cli.x86-64"
  # Reuse the build tree; only the CPU backend needs rebuilding and relinking.
  cmake -S "$src" -B whisper-build -DGGML_SSE42=ON -DGGML_AVX=ON -DGGML_AVX2=ON \
    -DGGML_FMA=ON -DGGML_F16C=ON -DGGML_BMI2=ON
  build_cli
  install -m755 whisper-build/bin/whisper-cli "$cli.x86-64-v3"
  "${CC:-cc}" -march=x86-64 -O2 -Wall -Wextra "$here/whisper-dispatch.c" -o "$cli"
else
  install -Dm755 whisper-build/bin/whisper-cli "$cli"
fi
notices="$dest/usr/share/licenses/parc-capture/whisper.cpp"
install -Dm644 "$src/LICENSE" "$notices/LICENSE"
install -m644 "$here/whisper-notices.txt" "$notices/THIRD-PARTY"
