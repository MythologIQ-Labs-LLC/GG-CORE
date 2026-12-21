//! #335 development-only vocabulary probe (vocab-only load, no weights).
//! Synthetic fixtures from Meta muse-inference 2324b706 tests; no model output.
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::token::LlamaToken;
use llama_cpp_2::vocab::LlamaVocab;

const IDS: [i32; 6] = [200000, 200001, 200005, 200006, 200007, 200008];
const SELF_FIXTURE: &str =
    " to=self<|message|>plan<|eom|><|start|>assistant to=user<|message|>answer<|eot|>";
const COMMENTARY_FIXTURE: &str =
    " to=commentary<|message|>update<|eom|><|start|>assistant to=user<|message|>answer<|eot|>";

fn special(vocab: &LlamaVocab<'_>, ids: &[LlamaToken]) -> String {
    let mut bytes = Vec::new();
    for &t in ids {
        bytes.extend_from_slice(&vocab.token_to_piece(t, true, None));
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

fn classify(vocab: &LlamaVocab<'_>) {
    for id in IDS {
        let t = LlamaToken(id);
        eprintln!(
            "GG335V class id={id} piece={:?} control={} eog={}",
            String::from_utf8_lossy(&vocab.token_to_piece(t, true, None)),
            vocab.is_control(t),
            vocab.is_eog(t)
        );
    }
}

/// GG-CORE's `LlamaBackendInner::tokenize` is `tokenize(text, true, true)`.
fn bos_count(vocab: &LlamaVocab<'_>, rendered: &str) {
    for (label, text) in [
        ("template_bos_kept", rendered),
        (
            "template_bos_stripped",
            rendered.strip_prefix("<|begin_of_text|>").unwrap(),
        ),
    ] {
        let ids = vocab.tokenize(text.as_bytes(), true, true);
        let bos = ids.iter().filter(|t| t.0 == 200000).count();
        eprintln!(
            "GG335V bos case={label} bos_count={bos} first={:?} n={}",
            ids[..3].iter().map(|t| t.0).collect::<Vec<_>>(),
            ids.len()
        );
    }
}

/// What decode_loop would keep (stops at first EOG) and what clients see.
fn response(vocab: &LlamaVocab<'_>, label: &str, fixture: &str) {
    let ids = vocab.tokenize(fixture.as_bytes(), false, true);
    let stop = ids.iter().position(|&t| vocab.is_eog(t));
    let kept = &ids[..stop.unwrap_or(ids.len())];
    eprintln!(
        "GG335V response case={label} ids={:?} stop_index={stop:?} kept={}",
        ids.iter().map(|t| t.0).collect::<Vec<_>>(),
        kept.len()
    );
    eprintln!(
        "GG335V response case={label} special={:?}",
        special(vocab, kept)
    );
    use super::super::detokenize::{text, Reveal};
    for reveal in [Reveal::Default, Reveal::Glimmer] {
        let visible = text(vocab, kept, reveal);
        eprintln!("GG335V response case={label} reveal={reveal:?} visible={visible:?}");
    }
}

#[test]
#[ignore = "development probe: requires the pinned Glimmer GGUF (vocabulary only)"]
fn glimmer_swa_vocab() {
    let path = std::env::var_os("GG_CORE_GLIMMER_MODEL").expect("set GG_CORE_GLIMMER_MODEL");
    let file = std::env::var_os("GG335_PROMPT_FILE").expect("set GG335_PROMPT_FILE");
    let rendered = std::fs::read_to_string(file).unwrap();
    let params = LlamaModelParams::default().with_vocab_only(true);
    let backend = super::process_backend().unwrap();
    let model = LlamaModel::load_from_file(backend, std::path::Path::new(&path), &params).unwrap();
    let vocab = model.vocab();
    classify(&vocab);
    bos_count(&vocab, &rendered);
    response(&vocab, "self", SELF_FIXTURE);
    response(&vocab, "commentary", COMMENTARY_FIXTURE);
}
