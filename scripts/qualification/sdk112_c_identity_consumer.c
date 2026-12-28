/* Model-free external consumer. Native qualification must use the actual
   regenerated header, import library and unpacked producer DLL together. */
#include <stdio.h>
#include <string.h>
#ifdef _WIN32
#include <wchar.h>
#include <windows.h>
#endif
#include "gg_core.h"

#define CHECK(test) do { if (!(test)) { fprintf(stderr, "SDK112 C identity failed at line %d\n", __LINE__); return 1; } } while (0)

int main(int argc, char **argv) {
    /* Independent pinned CLI identity JSON is passed as a file, not a command
       string. The caller must first validate the producer metadata pins. */
    char expected[8192], *first = NULL, *second = NULL;
    CHECK(argc == 2);
#ifdef _WIN32
    wchar_t binary[MAX_PATH], dll[MAX_PATH];
    HMODULE loaded = GetModuleHandleW(L"gg_core.dll");
    CHECK(loaded != NULL);
    DWORD n = GetModuleFileNameW(NULL, binary, MAX_PATH);
    DWORD m = GetModuleFileNameW(loaded, dll, MAX_PATH);
    CHECK(n > 0 && n < MAX_PATH && m > 0 && m < MAX_PATH);
    wchar_t *slash = wcsrchr(binary, L'\\');
    CHECK(slash != NULL);
    CHECK(wcscpy_s(slash + 1, MAX_PATH - (size_t)(slash + 1 - binary), L"gg_core.dll") == 0);
    CHECK(_wcsicmp(binary, dll) == 0);
#endif
    FILE *input = NULL;
#ifdef _WIN32
    CHECK(fopen_s(&input, argv[1], "rb") == 0);
#else
    input = fopen(argv[1], "rb");
#endif
    CHECK(input != NULL);
    size_t length = fread(expected, 1, sizeof(expected), input);
    int read_failed = ferror(input);
    int close_failed = fclose(input);
    CHECK(!read_failed && !close_failed && length < sizeof(expected));
    CHECK(memchr(expected, '\0', length) == NULL);
    while (length && (expected[length - 1] == '\n' || expected[length - 1] == '\r')) --length;
    CHECK(length > 0);
    expected[length] = '\0';

    core_clear_last_error();
    CHECK(core_get_build_identity_json(NULL) == CoreErrorCode_NullPointer);
    CHECK(core_get_last_error() != NULL);
    CHECK(core_get_build_identity_json(&first) == CoreErrorCode_Ok && first != NULL);
    CHECK(core_get_build_identity_json(&second) == CoreErrorCode_Ok && second != NULL);
    CHECK(first != second);
    if (strcmp(first, expected) != 0 || strcmp(second, expected) != 0) {
        core_free_string(first);
        core_free_string(second);
        fputs("SDK112 producer identity mismatch\n", stderr);
        return 2;
    }
    CHECK(core_get_last_error() != NULL);
    core_free_string(first);
    CHECK(strcmp(second, expected) == 0);
    core_free_string(second);
    core_clear_last_error();
    CHECK(core_get_last_error() == NULL);
    puts("SDK112 producer identity PASS");
    return 0;
}
