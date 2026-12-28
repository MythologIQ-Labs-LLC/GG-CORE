/* Model-free Windows external consumer. Use only the unpacked SDK header/lib. */
#include <stdio.h>
#include <wchar.h>
#include <windows.h>
#include "gg_core.h"

/* Generated from the exact extracted header by the qualification helper.
   Volatile references force the linker to resolve every public symbol. */
typedef void (*Sdk112Link)(void);
static Sdk112Link volatile links[] = {
#include "sdk112_symbols.inc"
};

#define CHECK(test) do { if (!(test)) { fprintf(stderr, "SDK contract failed at line %d\n", __LINE__); return 1; } } while (0)

int main(int argc, char **argv) {
    wchar_t binary[MAX_PATH], dll[MAX_PATH];
    struct CoreRuntime *runtime = NULL;
    struct CoreSession *session = NULL, *refused = NULL;
    CoreConfig config;
    uint32_t count = 99;
    char *metrics = NULL;
    HMODULE loaded = GetModuleHandleW(L"gg_core.dll");
    CHECK(argc == 2 && loaded != NULL);
    DWORD n = GetModuleFileNameW(NULL, binary, MAX_PATH);
    DWORD m = GetModuleFileNameW(loaded, dll, MAX_PATH);
    CHECK(n > 0 && n < MAX_PATH && m > 0 && m < MAX_PATH);
    wchar_t *slash = wcsrchr(binary, L'\\');
    CHECK(slash != NULL);
    CHECK(wcscpy_s(slash + 1, MAX_PATH - (size_t)(slash + 1 - binary), L"gg_core.dll") == 0);
    CHECK(_wcsicmp(binary, dll) == 0);
    for (size_t i = 0; i < sizeof(links) / sizeof(links[0]); ++i) CHECK(links[i] != NULL);
    core_config_default(&config);
    config.base_path = argv[1];
    config.auth_token = "sdk112-model-free-fixture";
    config.shutdown_timeout_secs = 2;
    CHECK(core_runtime_create(&config, &runtime) == CoreErrorCode_Ok && runtime != NULL);
    CHECK(core_is_alive(runtime));
    CHECK(core_authenticate(runtime, "wrong-token", &refused) == CoreErrorCode_AuthFailed);
    CHECK(refused == NULL);
    CHECK(core_get_last_error() != NULL);
    core_clear_last_error();
    CHECK(core_get_last_error() == NULL);
    CHECK(core_authenticate(runtime, config.auth_token, &session) == CoreErrorCode_Ok && session != NULL);
    CHECK(core_session_id(session) != NULL && core_session_id(session)[0] != '\0');
    CHECK(core_session_validate(runtime, session) == CoreErrorCode_Ok);
    CHECK(core_model_count(runtime, &count) == CoreErrorCode_Ok && count == 0);
    CHECK(core_get_metrics_json(runtime, &metrics) == CoreErrorCode_Ok && metrics != NULL);
    CHECK(metrics[0] == '{');
    core_free_string(metrics);
    core_session_release(session);
    core_runtime_destroy(runtime);
    printf("SDK112 C consumer PASS: %zu symbol references, authenticated model-free lifecycle\n",
           sizeof(links) / sizeof(links[0]));
    return 0;
}
