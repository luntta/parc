# Optional. Build against this machine's whisper.cpp; no compiler is invoked by the app.
parc-speech-worker: speech-worker.cpp
	$(CXX) -std=c++17 -O2 -Wall -Wextra $< -o $@ $(shell pkg-config --cflags --libs whisper)
