// Minimal Sherpa 2.0.4 ABI fixture. The sample count encodes the selected voice.
#include <string.h>
typedef struct { float silence, speed; int sid; const float *reference; int n, rate; } Config;
typedef struct { const float *data; int n, rate; } Audio;
typedef int (*Progress)(const float *, int, float, void *);
static const float silence[2] = {0};
static const Audio clips[] = {{silence, 1, 24000}, {silence, 2, 24000}};
const char *SherpaOnnxGetVersionStr(void) { return "2.0.4"; }
const void *SherpaOnnxCreateOfflineTts(const void *config) { return config ? clips : NULL; }
void SherpaOnnxDestroyOfflineTts(const void *p) {}
int SherpaOnnxOfflineTtsSampleRate(const void *p) { return 24000; }
int SherpaOnnxOfflineTtsNumSpeakers(const void *p) { return 2; }
void SherpaOnnxDestroyOfflineTtsGeneratedAudio(const Audio *clip) {}
const Audio *SherpaOnnxOfflineTtsGenerateWithConfig(const void *p, const char *text,
        const Config *cfg, Progress progress, void *arg) {
    if (cfg->speed != 1.0f || cfg->silence != 0.2f) return NULL;
    int id = cfg->reference ? cfg->n - 1 : cfg->sid;
    if (id < 0 || id > 1 || !strcmp(text, "Fail")) return NULL;
    if (cfg->reference && cfg->rate != 24000) return NULL;
    if (!strcmp(text, "Long")) {
        for (int i = 0; i < 1000; ++i) if (!progress(silence, 1, 0, arg)) break;
    } else if (!id) {
        progress(silence, 1, 1, arg);
    }
    return &clips[id];
}
