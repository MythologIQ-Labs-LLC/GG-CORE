// #336 opt-in tensor capture for probe.cpp. Off unless a capture mode is given.
// list:    record every graph node of each prompt chunk (name, op, type, shape).
// capture: copy the raw bytes of nodes whose name fully matches a regex.
// Only prompt chunks are observed; generation is never captured.
#pragma once
#include "ggml.h"
#include "ggml-backend.h"
#include <cstdio>
#include <filesystem>
#include <regex>
#include <stdexcept>
#include <string>
#include <vector>

struct Capture {
    int mode = 0; // 0 off, 1 list, 2 capture
    std::regex pattern;
    std::string dir;
    bool active = false;
    bool failed = false; // set inside the callback, checked after each decode
    int chunk = -1, pos0 = 0, n_tokens = 0, seq = 0;
    FILE *manifest = nullptr;
};

static bool capture_host(const ggml_tensor *t) {
    return t && t->buffer && ggml_backend_buft_is_host(ggml_backend_buffer_get_type(t->buffer));
}

static std::string capture_safe(const char *name) {
    std::string s(name);
    for (auto &ch : s)
        if (!isalnum(static_cast<unsigned char>(ch)) && ch != '-' && ch != '_') ch = '_';
    return s;
}

static void capture_open(Capture &c, const std::string &mode, const std::string &dir,
                         const std::string &pattern) {
    if (mode != "list" && mode != "capture") throw std::runtime_error("bad capture mode");
    if (!std::filesystem::create_directory(dir)) throw std::runtime_error("capture dir exists");
    c.mode = mode == "list" ? 1 : 2;
    c.dir = dir;
    c.pattern = std::regex(pattern.empty() ? std::string(".*") : pattern);
    c.manifest = std::fopen((dir + "/manifest.tsv").c_str(), "wb");
    if (!c.manifest) throw std::runtime_error("manifest open failed");
    std::fprintf(c.manifest, "chunk\tpos0\tntok\tseq\tname\top\ttype\tne0\tne1\tne2\tne3"
                             "\tnb0\tnb1\tnb2\tnb3\tnbytes\thost\tfile\n");
}

// One manifest row per observed node; `file` is "-" when no bytes were saved.
static void capture_row(Capture &c, const ggml_tensor *t, const std::string &file) {
    std::fprintf(c.manifest, "%d\t%d\t%d\t%d\t%s\t%s\t%s", c.chunk, c.pos0, c.n_tokens, c.seq,
                 t->name, ggml_op_desc(t), ggml_type_name(t->type));
    for (int i = 0; i < 4; ++i) std::fprintf(c.manifest, "\t%lld", (long long) t->ne[i]);
    for (int i = 0; i < 4; ++i) std::fprintf(c.manifest, "\t%zu", t->nb[i]);
    std::fprintf(c.manifest, "\t%zu\t%d\t%s\n", ggml_nbytes(t), capture_host(t) ? 1 : 0,
                 file.c_str());
}

// ask=true: decide whether the scheduler must stop after this node.
static bool capture_ask(Capture &c, const ggml_tensor *t) {
    if (!c.active || c.mode == 0) return false;
    ++c.seq;
    if (c.mode == 1) {
        capture_row(c, t, "-");
        return false;
    }
    return std::regex_match(t->name, c.pattern);
}

// ask=false: the node has been computed; save its raw bytes (host buffers only).
static void capture_save(Capture &c, const ggml_tensor *t) {
    if (!capture_host(t) || !t->data) {
        capture_row(c, t, "-");
        return;
    }
    std::vector<char> buf(ggml_nbytes(t));
    ggml_backend_tensor_get(t, buf.data(), 0, buf.size());
    std::string file = "c" + std::to_string(c.chunk) + "_" + std::to_string(c.seq) + "_" +
                       capture_safe(t->name) + ".bin";
    FILE *f = std::fopen((c.dir + "/" + file).c_str(), "wb");
    bool ok = f && std::fwrite(buf.data(), 1, buf.size(), f) == buf.size();
    if (f) std::fclose(f);
    if (!ok) c.failed = true; // no exception may cross the scheduler

    capture_row(c, t, file);
}

static void capture_chunk(Capture &c, int chunk, int pos0, int n_tokens) {
    c.active = c.mode != 0;
    c.chunk = chunk;
    c.pos0 = pos0;
    c.n_tokens = n_tokens;
}

static void capture_close(Capture &c) {
    c.active = false;
    if (c.manifest) std::fclose(c.manifest);
    c.manifest = nullptr;
}
