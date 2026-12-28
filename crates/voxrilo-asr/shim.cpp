// Narrow interface to whisper.cpp. Keeps its parameter structs, which change
// between releases, on this side. The graphics backend reports a lost card or
// full memory by throwing, which must not reach Rust.
#include "whisper.h"
#include "ggml-backend.h"
#include <stddef.h>
#ifdef VOXRILO_VULKAN
#include <stdlib.h>
#include <windows.h>
#endif

extern "C" {

static void quiet(enum ggml_log_level level, const char *text, void *data) {
    (void)level; (void)text; (void)data;
}

// Returns a dedicated graphics card, or NULL. Integrated ones share the memory
// and power of the processor and are not worth it. On first use this decides
// for the whole process whether the graphics driver gets loaded.
static ggml_backend_dev_t find_card(void) {
#if defined(VOXRILO_METAL)
    // Every Apple chip has one, and it shares the memory without copying.
    return ggml_backend_dev_by_type(GGML_BACKEND_DEVICE_TYPE_GPU);
#elif defined(VOXRILO_VULKAN)
    // The library is linked lazily, so without it nothing may call into it.
    if (!LoadLibraryExA("vulkan-1.dll", NULL, LOAD_LIBRARY_SEARCH_SYSTEM32)) {
        _putenv_s("GGML_DISABLE_VULKAN", "1");
        return NULL;
    }
    return ggml_backend_dev_by_type(GGML_BACKEND_DEVICE_TYPE_GPU);
#else
    return NULL;
#endif
}

// Name of the card that would be used, or NULL.
const char *vx_card(void) {
    whisper_log_set(quiet, NULL);
    try {
        ggml_backend_dev_t card = find_card();
        return card ? ggml_backend_dev_description(card) : NULL;
    } catch (...) {
        return NULL;
    }
}

struct whisper_context *vx_load(const char *path, bool gpu) {
    whisper_log_set(quiet, NULL);
    struct whisper_context_params params = whisper_context_default_params();
    params.use_gpu = gpu;
    try {
        return whisper_init_from_file_with_params(path, params);
    } catch (...) {
        return NULL;
    }
}

void vx_free(struct whisper_context *ctx) {
    try {
        whisper_free(ctx);
    } catch (...) {
    }
}
int vx_encoder_layers(struct whisper_context *ctx) { return whisper_model_n_audio_layer(ctx); }

// audio_ctx: encoder window in 20 ms steps, 0 for the full 30 s.
int vx_transcribe(struct whisper_context *ctx, const float *samples, int n_samples,
                  const char *language, int threads, int audio_ctx,
                  bool (*abort)(void *), void *abort_data) {
    struct whisper_full_params params = whisper_full_default_params(WHISPER_SAMPLING_GREEDY);
    params.n_threads = threads;
    params.language = language;
    params.audio_ctx = audio_ctx;
    params.translate = false;
    params.no_context = true;
    // Timestamps are needed to move between windows in recordings over 30 s.
    params.no_timestamps = n_samples <= 28 * WHISPER_SAMPLE_RATE;
    params.suppress_blank = true;
    params.suppress_nst = true;
    params.print_progress = false;
    params.print_realtime = false;
    params.print_timestamps = false;
    params.print_special = false;
    params.abort_callback = abort;
    params.abort_callback_user_data = abort_data;
    try {
        return whisper_full(ctx, params, samples, n_samples);
    } catch (...) {
        return -100;
    }
}

int vx_segments(struct whisper_context *ctx) { return whisper_full_n_segments(ctx); }
const char *vx_segment(struct whisper_context *ctx, int i) { return whisper_full_get_segment_text(ctx, i); }
float vx_no_speech(struct whisper_context *ctx, int i) { return whisper_full_get_segment_no_speech_prob(ctx, i); }
const char *vx_language(struct whisper_context *ctx) { return whisper_lang_str(whisper_full_lang_id(ctx)); }

}
