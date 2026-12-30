// The C interface of Vosk over a scripted sound: the first sample of each block
// says what is heard. The tests in Rust and in Python build it.
#include <stdlib.h>
#include <string.h>
#include <stdio.h>
#include <sys/stat.h>
typedef struct { int limited; char kept[8]; int count; char text[512]; } Recognizer;
static int models;
void vosk_set_log_level(int level) {}
void *vosk_model_new(const char *path) {
    struct stat s;
    char file[4096];
    snprintf(file, sizeof file, "%s/am", path);
    return stat(file, &s) ? NULL : &models;
}
void vosk_model_free(void *m) {}
int vosk_model_find_word(void *m, const char *word) {
    static const char *known[] = {"oui", "non", "je", "confirme"};
    for (int i = 0; i < 4; ++i) if (!strcmp(word, known[i])) return i + 1;
    return -1;
}
void *vosk_recognizer_new(void *m, float rate) { return rate == 16000 ? calloc(1, sizeof(Recognizer)) : NULL; }
void *vosk_recognizer_new_grm(void *m, float rate, const char *list) {
    // Vosk itself takes any list, and crashes on an empty one.
    if (strcmp(list, "[\"oui\",\"je confirme\",\"[unk]\"]")) return NULL;
    Recognizer *r = vosk_recognizer_new(m, rate);
    r->limited = 1;
    return r;
}
void vosk_recognizer_free(void *r) { free(r); }
void vosk_recognizer_set_words(void *r, int words) {}
static const char *word(char said) {
    return said == 1 ? "oui" : said == 2 ? "je" : said == 3 ? "confirme" : "[unk]";
}
static const char *write_text(Recognizer *r, const char *key, int words) {
    char *end = r->text;
    end += sprintf(end, "{");
    if (words && r->count) {
        end += sprintf(end, "\"result\":[");
        for (int i = 0; i < r->count; ++i)
            end += sprintf(end, "%s{\"conf\":%s,\"start\":%d.0,\"end\":%d.5,\"word\":\"%s\"}", i ? "," : "",
                r->kept[i] == 3 ? "0.6" : "0.95", i, i, word(r->kept[i]));
        end += sprintf(end, "],");
    }
    end += sprintf(end, "\"%s\":\"", key);
    for (int i = 0; i < r->count; ++i) end += sprintf(end, "%s%s", i ? " " : "", word(r->kept[i]));
    sprintf(end, "\"}");
    return r->text;
}
int vosk_recognizer_accept_waveform(void *p, const char *pcm, int length) {
    Recognizer *r = p;
    if (length > 3200 || length % 2) return -1;
    if (pcm[0] == 9) return -1;
    if (pcm[0] && r->count < 8) r->kept[r->count++] = pcm[0];
    return !pcm[0] && r->count;
}
const char *vosk_recognizer_partial_result(void *r) { return write_text(r, "partial", 0); }
const char *vosk_recognizer_result(void *p) {
    const char *text = write_text(p, "text", 1);
    ((Recognizer *)p)->count = 0;
    return text;
}
const char *vosk_recognizer_final_result(void *r) { return vosk_recognizer_result(r); }
