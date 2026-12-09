#define NOMINMAX
#include <windows.h>

#include <cstdio>
#include <filesystem>
#include "ggml.h"

// Match the metadata reader's UTF-8 paths for mapped and streamed weights.
#define CreateFileA(path, ...) CreateFileW(std::filesystem::u8path(path).c_str(), __VA_ARGS__)
#define fopen ggml_fopen
#include "core/gguf_loader.cpp"
#undef fopen
#undef CreateFileA
