// #336 synthetic capture control: a tiny CPU graph with known values, captured
// through the same scheduler callback path as the model. No model is loaded.
// test_capture.py recomputes every value and checks the decoded captures.
#pragma once
#include "capture.h"
#include <cmath>

static bool selftest_cb(ggml_tensor *t, bool ask, void *user) {
    auto &c = *static_cast<Capture *>(user);
    if (ask) return capture_ask(c, t);
    capture_save(c, t);
    return true;
}

// x[t][f] for 4 features and 3 token rows; deliberately non-monotonic.
static float selftest_x(int t, int f) {
    return float((f * 7 + t * 3) % 5) + 0.5f * t + 0.01f * f;
}

static ggml_cgraph *selftest_graph(ggml_context *ctx, ggml_tensor **x) {
    *x = ggml_new_tensor_2d(ctx, GGML_TYPE_F32, 4, 3);
    ggml_set_name(*x, "x");
    ggml_set_input(*x);
    ggml_tensor *y = ggml_scale(ctx, *x, 2.0f);
    ggml_set_name(y, "y");
    ggml_tensor *yt = ggml_permute(ctx, y, 1, 0, 2, 3); // strided view, token axis 0
    ggml_set_name(yt, "yt");
    ggml_tensor *z = ggml_cast(ctx, y, GGML_TYPE_F16);
    ggml_set_name(z, "z");
    ggml_tensor *ids = ggml_argsort(ctx, *x, GGML_SORT_ORDER_DESC);
    ggml_set_name(ids, "ids");
    ggml_tensor *w = ggml_reshape_3d(ctx, y, 2, 2, 3); // token axis 2
    ggml_set_name(w, "w");
    ggml_cgraph *gf = ggml_new_graph(ctx);
    for (ggml_tensor *t : {yt, z, ids, w}) ggml_build_forward_expand(gf, t);
    return gf;
}

static int selftest(const std::string &dir) {
    Capture c;
    capture_open(c, "capture", dir, "y|yt|z|ids|w");
    ggml_backend_t be = ggml_backend_dev_init(ggml_backend_dev_by_type(GGML_BACKEND_DEVICE_TYPE_CPU), nullptr);
    ggml_init_params ip{ggml_tensor_overhead() * 32 + ggml_graph_overhead(), nullptr, true};
    ggml_context *ctx = ggml_init(ip);
    ggml_tensor *x = nullptr;
    ggml_cgraph *gf = selftest_graph(ctx, &x);
    ggml_backend_sched_t sched = ggml_backend_sched_new(&be, nullptr, 1, 64, false, false);
    ggml_backend_sched_set_eval_callback(sched, selftest_cb, &c);
    bool ok = ggml_backend_sched_alloc_graph(sched, gf);
    float v[12];
    for (int i = 0; i < 12; ++i) v[i] = selftest_x(i / 4, i % 4);
    if (ok) ggml_backend_tensor_set(x, v, 0, sizeof v);
    capture_chunk(c, 0, 0, 3);
    ok = ok && ggml_backend_sched_graph_compute(sched, gf) == GGML_STATUS_SUCCESS && !c.failed;
    capture_close(c);
    ggml_backend_sched_free(sched);
    ggml_free(ctx);
    ggml_backend_free(be);
    std::printf("selftest %s\n", ok ? "ok" : "failed");
    return ok ? 0 : 1;
}
