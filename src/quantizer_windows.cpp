#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>

#include <cstdio>
#include "ggml.h"

// The GGUF reader already uses UTF-8. Route the quantizer's remaining
// narrow file opens through the same UTF-8-aware ggml function.
#define fopen ggml_fopen
#define main crispasr_quantize_main
#include "crispasr-quantize/main.cpp"
#undef main
#undef fopen

int wmain(int argc, wchar_t **argv) {
    std::vector<std::string> storage;
    storage.reserve(argc);
    std::vector<char *> utf8_argv;
    utf8_argv.reserve(argc + 1);
    for (int i = 0; i < argc; ++i) {
        const int size = WideCharToMultiByte(CP_UTF8, 0, argv[i], -1, nullptr, 0, nullptr, nullptr);
        auto &arg = storage.emplace_back(size, '\0');
        if (!WideCharToMultiByte(CP_UTF8, 0, argv[i], -1, arg.data(), size, nullptr, nullptr)) {
            fprintf(stderr, "could not convert command-line argument %d to UTF-8\n", i);
            return 1;
        }
        utf8_argv.push_back(arg.data());
    }
    utf8_argv.push_back(nullptr);
    return crispasr_quantize_main(argc, utf8_argv.data());
}
