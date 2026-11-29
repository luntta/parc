// Private stdio worker. No listening socket, file arguments from recordings, or retained prompts.
// Frames in both directions: little-endian u32 byte count followed by PCM16 / UTF-8 respectively.
#include <whisper.h>
#include <ggml-backend.h>
#include <array>
#include <cstdint>
#include <cstdio>
#include <string>
#include <vector>

int main(int argc, char **argv) {
    if (argc != 3) return 1;
    ggml_backend_load_all();
    auto ctx = whisper_init_from_file_with_params(argv[1], whisper_context_default_params());
    if (!ctx) return 2;
    auto params = whisper_full_default_params(WHISPER_SAMPLING_BEAM_SEARCH);
    params.language = argv[2];
    params.no_context = true;
    params.print_progress = params.print_realtime = params.print_timestamps = false;
    std::array<unsigned char, 4> header;
    while (fread(header.data(), 1, 4, stdin) == 4) {
        uint32_t len = 0;
        for (int i = 0; i < 4; ++i) len |= uint32_t(header[i]) << (i * 8);
        if (!len || len % 2 || len > 120 * 16000 * 2) return 3;
        std::vector<unsigned char> bytes(len);
        if (fread(bytes.data(), 1, len, stdin) != len) break;
        std::vector<float> pcm(len / 2);
        for (size_t i = 0; i < pcm.size(); ++i)
            pcm[i] = int16_t(bytes[2*i] | (bytes[2*i+1] << 8)) / 32768.f;
        if (whisper_full(ctx, params, pcm.data(), int(pcm.size())) != 0) return 4;
        std::string words;
        for (int i = 0; i < whisper_full_n_segments(ctx); ++i)
            words += whisper_full_get_segment_text(ctx, i);
        if (words.size() > 1024*1024) return 5;
        for (int i = 0; i < 4; ++i) header[i] = (words.size() >> (8*i)) & 255;
        if (fwrite(header.data(), 1, 4, stdout) != 4 ||
            fwrite(words.data(), 1, words.size(), stdout) != words.size() || fflush(stdout)) break;
    }
    whisper_free(ctx);
}
