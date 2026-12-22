/* A stand-in for libneutts 2.x with the declarations of its neutts.h. Speech
 * is one block of 240 samples per byte of text. It aborts on a misuse that the
 * real library leaves undefined. */
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct {
    int n_threads;
    const char *data_dir;
    int neural_engine;
    int telemetry;
    int reserved[4];
} neutts_options;

typedef struct { int voices, busy; } neutts_model;
typedef struct { neutts_model *model; float level; } neutts_voice;
typedef struct { int cut_short; } neutts_audio;
typedef int (*neutts_audio_callback)(const float *, size_t, void *);

static _Thread_local char error[256];

static int fail(int status, const char *what, const char *detail) {
    snprintf(error, sizeof error, "%s%s", what, detail);
    return status;
}

static int readable(const char *path) {
    FILE *file = fopen(path, "rb");
    if (file) fclose(file);
    return file != NULL;
}

#ifndef FAKE_VERSION
#define FAKE_VERSION "2.0.0"
#endif

const char *neutts_version(void) { return FAKE_VERSION; }
const char *neutts_last_error(void) { return error; }

neutts_options neutts_options_default(void) {
    neutts_options options = {0};
    options.telemetry = 1;
    return options;
}

int neutts_model_open(const char *backbone, const char *decoder, const neutts_options *options, neutts_model **out) {
    if (options->telemetry) return fail(1, "telemetry is on", "");
    for (int i = 0; i < 4; i++)
        if (options->reserved[i]) return fail(1, "a reserved option is set", "");
    if (options->n_threads != 3 || options->neural_engine != 2) return fail(1, "the options were not passed on", "");
    if (!strstr(options->data_dir, "neutts-data")) return fail(2, "no data in ", options->data_dir);
    if (!readable(backbone) || !readable(decoder)) return fail(2, "no model", "");
    *out = calloc(1, sizeof **out);
    return 0;
}

void neutts_model_close(neutts_model *model) {
    if (model->voices || model->busy) abort();
    free(model);
}

int neutts_voice_open(neutts_model *model, const char *path, const char *transcript, const char *language,
                      neutts_voice **out) {
    if (!readable(path)) return fail(4, "no voice at ", path);
    if (strcmp(language, "fr") || !*transcript) return fail(4, "wrong voice details: ", language);
    neutts_voice *voice = calloc(1, sizeof *voice);
    voice->model = model;
    voice->level = strstr(path, "louis") ? -0.5f : 0.5f;
    model->voices++;
    *out = voice;
    return 0;
}

void neutts_voice_close(neutts_voice *voice) {
    voice->model->voices--;
    free(voice);
}

int neutts_synthesize_stream(neutts_model *model, const neutts_voice *voice, const char *text, const char *language,
                             uint64_t seed, neutts_audio_callback on_audio, void *user, neutts_audio **out) {
    if (model->busy || voice->model != model) abort();
    if (seed != UINT64_C(0xfedcba9876543210)) return fail(1, "wrong seed", "");
    if (strcmp(language, "fr-CA")) return fail(5, "unsupported language: ", language);
    if (strstr(text, "refuse")) return fail(1, "refused: ", text);
    model->busy = 1;
    float block[240];
    for (int i = 0; i < 240; i++) block[i] = voice->level;
    int endless = strstr(text, "endless") != NULL;
    for (size_t i = 0; endless || i < strlen(text); i++)
        if (!on_audio(block, 240, user)) break;
    model->busy = 0;
    *out = calloc(1, sizeof **out);
    (*out)->cut_short = strstr(text, "too long") != NULL;
    return 0;
}

int neutts_audio_cut_short(const neutts_audio *audio) { return audio->cut_short; }
void neutts_audio_free(neutts_audio *audio) { free(audio); }
