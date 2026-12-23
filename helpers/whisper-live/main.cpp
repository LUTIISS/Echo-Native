// Speech to text while people are still talking. Keeps its model in memory, so an answer takes half a second.
//
//   whisper-live speech          tells speech from other sounds, with a Silero model
//   whisper-live text [cpu]      writes down what was said, with a Whisper model
//
// The first line on the standard input is the path of the model, and "ready" is the answer. After that come commands:
// a line of text, and for sound the raw samples behind it (32-bit floats, 16 kHz, one channel).
//
//   speech:  <track> <samples>                         the probability of speech for every 512 samples, on one line
//   text:    <language or auto> <window> <samples>     the language, a tab and the text, on one line
//            prompt <bytes>                            words to expect, such as names. No answer
//
// `window` is how much sound the model looks at, in steps of 20 ms. 0 is all of its 30 seconds: slower, more exact.
//
// The program ends when its input closes. So it can never outlive Echo, whatever happens to that.

#include "whisper.h"

#include <cstdio>
#include <cstring>
#include <map>
#include <string>
#include <thread>
#include <vector>

#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#endif

static bool read_line(std::string & line) {
    line.clear();
    for (int c = getchar(); c != EOF; c = getchar()) {
        if (c == '\n') {
            return true;
        }
        line.push_back((char) c);
    }
    return false;
}

static bool read_samples(std::vector<float> & samples, size_t count) {
    samples.resize(count);
    return fread(samples.data(), sizeof(float), count, stdin) == count;
}

static int fail(const char * what) {
    fprintf(stderr, "%s\n", what);
    return 1;
}

static int speech(const std::string & model) {
    whisper_vad_context_params params = whisper_vad_default_context_params();
    params.n_threads = 1;
    // Every track has a memory of its own.
    std::map<int, whisper_vad_context *> tracks;
    const auto open = [&](int track) {
        auto & context = tracks[track];
        if (!context) {
            context = whisper_vad_init_from_file_with_params(model.c_str(), params);
        }
        return context;
    };
    if (!open(0)) {
        return fail("cannot load the speech model");
    }
    puts("ready");
    fflush(stdout);

    std::string line;
    std::vector<float> samples;
    while (read_line(line)) {
        int track = 0;
        size_t count = 0;
        if (sscanf(line.c_str(), "%d %zu", &track, &count) != 2 || !read_samples(samples, count)) {
            return fail("not a command");
        }
        whisper_vad_context * context = open(track);
        if (!context || !whisper_vad_detect_speech_no_reset(context, samples.data(), (int) samples.size())) {
            return fail("the speech model failed");
        }
        const float * probabilities = whisper_vad_probs(context);
        for (int i = 0; i < whisper_vad_n_probs(context); i++) {
            printf(i ? " %.3f" : "%.3f", probabilities[i]);
        }
        putchar('\n');
        fflush(stdout);
    }
    return 0;
}

static int text(const std::string & model, bool use_gpu) {
    whisper_context_params context_params = whisper_context_default_params();
    context_params.use_gpu = use_gpu;
    whisper_context * context = whisper_init_from_file_with_params(model.c_str(), context_params);
    if (!context) {
        return fail("cannot load the Whisper model");
    }
    puts("ready");
    fflush(stdout);

    const int cores = (int) std::thread::hardware_concurrency();
    std::string line, prompt;
    std::vector<float> samples;
    while (read_line(line)) {
        size_t count = 0;
        if (sscanf(line.c_str(), "prompt %zu", &count) == 1) {
            prompt.resize(count);
            if (fread(&prompt[0], 1, count, stdin) != count) {
                return fail("not a command");
            }
            continue;
        }
        char language[16];
        int window = 0;
        if (sscanf(line.c_str(), "%15s %d %zu", language, &window, &count) != 3 || !read_samples(samples, count)) {
            return fail("not a command");
        }

        whisper_full_params params = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
        // Leaves a couple of cores to the call itself.
        params.n_threads = use_gpu ? 4 : (cores > 4 ? cores - 2 : 2);
        params.language = language;
        params.audio_ctx = window;
        params.initial_prompt = prompt.c_str();
        params.no_context = true;
        params.no_timestamps = true;
        params.single_segment = true;
        params.suppress_nst = true;
        params.print_progress = false;
        if (window > 0) {
            // A draft. When it is not good at once, the next one is not far away.
            params.temperature_inc = 0.0f;
        }
        if (whisper_full(context, params, samples.data(), (int) samples.size()) != 0) {
            return fail("the Whisper model failed");
        }
        std::string answer;
        for (int i = 0; i < whisper_full_n_segments(context); i++) {
            answer += whisper_full_get_segment_text(context, i);
        }
        for (char & c : answer) {
            if (c == '\n' || c == '\r' || c == '\t') {
                c = ' ';
            }
        }
        printf("%s\t%s\n", whisper_lang_str(whisper_full_lang_id(context)), answer.c_str());
        fflush(stdout);
    }
    whisper_free(context);
    return 0;
}

int main(int argc, char ** argv) {
#ifdef _WIN32
    _setmode(_fileno(stdin), _O_BINARY);
    _setmode(_fileno(stdout), _O_BINARY);
#endif
    whisper_log_set([](ggml_log_level level, const char * message, void *) {
        if (level == GGML_LOG_LEVEL_ERROR) {
            fputs(message, stderr);
        }
    }, nullptr);
    std::string model;
    if (argc < 2 || !read_line(model)) {
        return fail("usage: whisper-live speech|text [cpu]");
    }
    if (strcmp(argv[1], "speech") == 0) {
        return speech(model);
    }
    return text(model, argc < 3 || strcmp(argv[2], "cpu") != 0);
}
