/*
 * Minimal C consumer of the GG-CORE typed inference FFI (#171).
 *
 * Embeds one text and classifies one text through the secure typed path
 * (core_embed / core_classify), then releases every Rust-owned buffer with
 * its matching core_free_* function. Build instructions: README.md.
 *
 * Usage:
 *   typed_consumer <base_path> <embed_model_path> <embed_model_id>
 *                  <classify_model_path> <classify_model_id>
 *
 * Model paths are relative to <base_path> and must lie under models/.
 * The auth token is read from CORE_AUTH_TOKEN (never hard-code it).
 */

#include <stdio.h>
#include <stdlib.h>

#include "gg_core.h"

static int fail(const char *step, CoreErrorCode code) {
    const char *detail = core_get_last_error();
    fprintf(stderr, "%s failed (code %d): %s\n", step, (int)code,
            detail != NULL ? detail : "(no detail)");
    return 1;
}

static int embed_one(CoreRuntime *rt, CoreSession *s, const char *model) {
    CoreEmbeddingResult out;
    CoreErrorCode code = core_embed(rt, s, model, "hello from C", 0, &out);
    if (code != CoreErrorCode_Ok) {
        core_free_embedding_result(&out); /* always initialized; safe */
        return fail("core_embed", code);
    }
    printf("embedding: %zu row(s) x %zu dims, first value %f\n",
           (size_t)out.count, (size_t)out.dimensions,
           out.dimensions > 0 ? (double)out.vectors[0] : 0.0);
    core_free_embedding_result(&out);
    return 0;
}

static int classify_one(CoreRuntime *rt, CoreSession *s, const char *model) {
    CoreClassificationResult out;
    CoreErrorCode code = core_classify(rt, s, model, "a wonderful film", 0, &out);
    if (code != CoreErrorCode_Ok) {
        core_free_classification_result(&out);
        return fail("core_classify", code);
    }
    printf("label: %s (%.3f), %zu label(s)\n", out.label,
           (double)out.confidence, (size_t)out.label_count);
    for (size_t i = 0; i < (size_t)out.label_count; i++) {
        printf("  %s %.3f\n", out.all_labels[i].label,
               (double)out.all_labels[i].confidence);
    }
    core_free_classification_result(&out);
    return 0;
}

static int load(CoreRuntime *rt, const char *path) {
    uint64_t handle = 0;
    CoreErrorCode code = core_model_load(rt, path, &handle);
    if (code != CoreErrorCode_Ok) {
        return fail("core_model_load", code);
    }
    printf("loaded %s (handle %llu)\n", path, (unsigned long long)handle);
    return 0;
}

int main(int argc, char **argv) {
    if (argc != 6) {
        fprintf(stderr, "usage: %s <base_path> <embed_path> <embed_id> "
                        "<classify_path> <classify_id>\n", argv[0]);
        return 2;
    }
    const char *token = getenv("CORE_AUTH_TOKEN");
    if (token == NULL || token[0] == '\0') {
        fprintf(stderr, "set CORE_AUTH_TOKEN\n");
        return 2;
    }

    CoreConfig config;
    core_config_default(&config);
    config.base_path = argv[1];
    config.auth_token = token;

    CoreRuntime *rt = NULL;
    CoreErrorCode code = core_runtime_create(&config, &rt);
    if (code != CoreErrorCode_Ok) {
        return fail("core_runtime_create", code);
    }
    CoreSession *session = NULL;
    code = core_authenticate(rt, token, &session);
    if (code != CoreErrorCode_Ok) {
        core_runtime_destroy(rt);
        return fail("core_authenticate", code);
    }

    int status = load(rt, argv[2]);
    if (status == 0) status = load(rt, argv[4]);
    if (status == 0) status = embed_one(rt, session, argv[3]);
    if (status == 0) status = classify_one(rt, session, argv[5]);

    core_session_release(session);
    core_runtime_destroy(rt);
    return status;
}
