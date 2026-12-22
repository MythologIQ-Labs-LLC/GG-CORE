// #336 standalone diagnostic for llama.cpp 1579b025. No GG-CORE linkage.
#include "llama.h"
#include "ggml-backend.h"
#include "capture.h"
#include "selftest.h"
#include <algorithm>
#include <cmath>
#include <iomanip>
#include <iostream>
#include <stdexcept>
#include <string>
#include <vector>

static void check(bool ok, const char *msg) {
    if (!ok) throw std::runtime_error(msg);
}

// Counts per phase: [0] prompt prefill, [1] generation. With op_offload a
// MUL_MAT_ID whose batch reaches the CUDA offload threshold (32 by default)
// runs on a device copy of the host expert weights, so prefill and
// generation placement are reported separately.
struct Placement { int phase = 0, device_mm[2] = {}, host_experts[2] = {}, other_experts[2] = {}; Capture cap; };

static bool host(ggml_tensor *t) {
    return t && t->buffer && ggml_backend_buft_is_host(ggml_backend_buffer_get_type(t->buffer));
}

static bool observe(ggml_tensor *t, bool ask, void *user) {
    auto &p = *static_cast<Placement *>(user);
    if (!ask) {
        capture_save(p.cap, t); // reached only for nodes capture_ask requested
        return true;
    }
    if (t->op == GGML_OP_MUL_MAT && t->buffer && !host(t)) ++p.device_mm[p.phase];
    if (t->op == GGML_OP_MUL_MAT_ID) {
        if (host(t->src[0])) ++p.host_experts[p.phase];
        else ++p.other_experts[p.phase];
    }
    return capture_ask(p.cap, t); // false unless an opt-in capture matches
}

static void scores(llama_context *ctx, llama_sampler *penalty, int n, int step,
                   llama_token &chosen) {
    auto raw = llama_get_logits_ith(ctx, -1);
    check(raw, "missing logits");
    std::vector<llama_token_data> v;
    v.reserve(n);
    for (int i=0; i<n; ++i) {
        check(std::isfinite(raw[i]), "nonfinite logit");
        v.push_back({i,raw[i],0});
    }
    llama_token_data_array a{v.data(),v.size(),-1,false};
    llama_sampler_apply(penalty,&a);
    for (auto &x : v) check(std::isfinite(x.logit), "nonfinite adjusted score");
    std::partial_sort(v.begin(),v.begin()+5,v.end(),[](const auto &x,const auto &y){
        return x.logit == y.logit ? x.id < y.id : x.logit > y.logit;
    });
    chosen = v[0].id;
    auto best = std::max_element(raw,raw+n)-raw;
    std::cout << "step " << step << " " << best << " " << raw[best];
    for (int i=0;i<5;++i) std::cout << " " << v[i].id << " " << raw[v[i].id] << " " << v[i].logit;
    std::cout << "\n";
}

static void decode(llama_context *ctx, const llama_token *ids, int len, int start) {
    auto batch = llama_batch_ext_init(ctx);
    check(batch,"batch init");
    for(int i=0;i<len;++i) {
        llama_pos pos=start+i;
        check(llama_batch_ext_add_token(batch,0,ids[i])==i,"add token");
        check(llama_batch_ext_set_pos(batch,i,&pos),"position");
        check(llama_batch_ext_set_output_logits(batch,i,i+1==len),"output");
    }
    check(llama_process(ctx,LLAMA_PROCESS_TYPE_DECODE,batch)==0,"decode failed");
    llama_batch_ext_free(batch);
}

// Prefill schedules: one 37; split 13+12+12; aligned 12+12+13 (same chunk-size
// multiset as split, but the only row-remainder of 4-row repack groups stays at
// absolute position 36, as in one).
static std::vector<int> schedule_of(const std::string &s) {
    if (s=="one") return {37};
    if (s=="split") return {13,12,12};
    check(s=="aligned","bad schedule");
    return {12,12,13};
}

static void run(const char *path, bool hybrid, const std::vector<int> &plan, const std::vector<std::string> &cap) {
    llama_backend_init();
    auto mp = llama_model_default_params();
    ggml_backend_dev_t devices[] = {hybrid ? ggml_backend_dev_by_name("CUDA0") : nullptr, nullptr};
    check(!hybrid || devices[0], "CUDA0 missing");
    mp.devices = devices;
    mp.n_gpu_layers = hybrid ? 99 : 0;
    llama_model_tensor_buft_override overrides[] = {
        {R"(\.ffn_(up|down|gate|gate_up)_(ch|)exps)", ggml_backend_cpu_buffer_type()},
        {nullptr,nullptr}};
    mp.tensor_buft_overrides = overrides;
    auto m = llama_model_load_from_file(path,mp);
    check(m,"load failed");
    const auto *vocab = llama_model_get_vocab(m);
    std::string prompt = "<|im_start|>system\nReasoning effort is set to off.<|im_end|>\n"
        "<|im_start|>user\nList the first five prime numbers and say what makes a number prime."
        "<|im_end|>\n<|im_start|>assistant\n<think></think>";
    llama_token ids[512];
    int count = llama_tokenize(vocab,prompt.data(),int(prompt.size()),ids,512,true,true);
    std::cerr << "prompt count " << count << "\n";
    check(count==37,"expected historical 37 IDs; check prompt and BOS before proceeding");
    Placement p;
    if (!cap.empty()) capture_open(p.cap, cap[0], cap[1], cap.size() > 2 ? cap[2] : "");
    auto cp = llama_context_default_params();
    cp.n_ctx=8192; cp.n_batch=512; cp.n_ubatch=512;
    cp.n_threads=8; cp.n_threads_batch=8;
    cp.offload_kqv=hybrid; cp.op_offload=hybrid;
    cp.cb_eval=observe; cp.cb_eval_user_data=&p;
    auto ctx = llama_init_from_model(m,cp);
    check(ctx,"context failed");
    auto penalty = llama_sampler_init_penalties(llama_vocab_n_tokens(vocab),64,1.1f,0,0);
    check(penalty,"sampler failed");
    std::cout << std::setprecision(9) << "prompt";
    for(int i=0;i<count;++i) {
        std::cout << " " << ids[i];
        llama_sampler_accept(penalty,ids[i]);
    }
    std::cout << "\nschedule";
    int pos=0;
    int chunk=0;
    for(int len : plan) {
        capture_chunk(p.cap,chunk++,pos,len);
        decode(ctx,ids+pos,len,pos);
        p.cap.active=false;
        check(!p.cap.failed,"capture write failed");
        std::cout << " " << len;
        pos+=len;
    }
    std::cout << "\n";
    p.phase=1;
    bool eog=false;
    for(int i=0;i<96;++i) {
        llama_token id;
        scores(ctx,penalty,llama_vocab_n_tokens(vocab),i,id);
        eog=llama_vocab_is_eog(vocab,id);
        if(eog || i==95) break;
        llama_sampler_accept(penalty,id);
        decode(ctx,&id,1,pos+i);
    }
    std::cout << "buffers";
    for(int k=0;k<2;++k)
        std::cout << " " << p.device_mm[k] << " " << p.host_experts[k] << " " << p.other_experts[k];
    std::cout
              << "\nend " << (eog?"eog":"length") << "\n";
    capture_close(p.cap);
    llama_sampler_free(penalty);
    llama_free(ctx);
    llama_model_free(m);
    llama_backend_free();
}

int main(int argc,char **argv) {
    try {
        if(argc==3 && std::string(argv[1])=="selftest") return selftest(argv[2]);
        check(argc==4||argc==6||argc==7,
              "probe model cpu|hybrid one|split|aligned [list DIR | capture DIR REGEX] | probe selftest DIR");
        std::string d=argv[2],s=argv[3];
        check(d=="cpu"||d=="hybrid","bad cell");
        auto plan=schedule_of(s);
        std::vector<std::string> cap(argv+4,argv+argc);
        check(cap.empty()||(cap[0]=="list"&&cap.size()==2)||(cap[0]=="capture"&&cap.size()==3),"bad capture");
        run(argv[1],d=="hybrid",plan,cap);
        return 0;
    } catch(const std::exception &e) { std::cerr << e.what() << "\n"; return 1; }
}
