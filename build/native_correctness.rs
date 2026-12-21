//! Correct pinned native sources in OUT_DIR copies, without editing vendor.

use std::fs;
use std::path::{Path, PathBuf};

type SourcePatch = fn(&str) -> Result<String, String>;

/// Produce the bundled source copies compiled by the CMake project hook.
///
/// # Arguments
///
/// * `source_dir` - CrispASR checkout containing the pinned native sources.
/// * `out_dir` - Cargo build output directory receiving the corrected copy.
///
/// # Returns
///
/// Directory containing the corrected sources in their original relative paths.
///
/// # Errors
///
/// Reports unreadable source, unsupported source anchors, or output write errors.
pub fn prepare(source_dir: &Path, out_dir: &Path) -> Result<PathBuf, String> {
    let source_dir = source_dir.join("src");
    let output_dir = out_dir.join("native-correctness");
    let patches: &[(&str, SourcePatch)] = &[
        ("crispasr_c_api.cpp", patch_source),
        ("parakeet_orchestrate.cpp", patch_parakeet_source),
        ("cohere_v2.cpp", patch_cohere_source),
        ("core/mel.cpp", patch_mel_source),
        ("core/step_graph_cache.h", patch_step_cache_source),
    ];
    for &(filename, patch) in patches {
        prepare_source(
            &source_dir.join(filename),
            &output_dir.join(filename),
            patch,
        )?;
    }
    Ok(output_dir)
}

/// Watch an upstream input and update its generated copy only when it changes.
///
/// # Arguments
///
/// * `input` - Pinned source file.
/// * `output` - Generated file under Cargo's output directory.
/// * `patch` - Correction to apply to the upstream text.
///
/// # Returns
///
/// `Ok(())` when the generated copy is current.
///
/// # Errors
///
/// Reports file access failures or mismatches with the expected upstream code.
///
/// # Panics
///
/// Panics if the output path has no parent directory.
pub(super) fn prepare_source(
    input: &Path,
    output: &Path,
    patch: SourcePatch,
) -> Result<(), String> {
    println!("cargo:rerun-if-changed={}", input.display());
    let source =
        fs::read_to_string(input).map_err(|err| format!("read {}: {err}", input.display()))?;
    let patched = patch(&source)?;
    let parent = output.parent().expect("generated source parent");
    fs::create_dir_all(parent).map_err(|err| format!("create {}: {err}", parent.display()))?;
    if fs::read_to_string(output).ok().as_deref() != Some(patched.as_str()) {
        fs::write(output, patched).map_err(|err| format!("write {}: {err}", output.display()))?;
    }
    Ok(())
}

/// Remove the successful gap-recovery notice while preserving native warnings.
///
/// # Arguments
///
/// * `source` - Original pinned Parakeet orchestration translation unit.
///
/// # Returns
///
/// A source copy that performs the same recovery without informational stderr.
///
/// # Errors
///
/// Reports a missing or duplicate notice anchor in an unreviewed source version.
pub fn patch_parakeet_source(source: &str) -> Result<String, String> {
    replace_once(
        &source.replace("\r\n", "\n"),
        "        if (!no_prints)\n            fprintf(stderr, \"crispasr[parakeet]: gap-fill recovered %d word(s) the first pass dropped\\n\", recovered);",
        "        (void)no_prints; // Successful recovery does not need an informational stderr notice.",
        "Parakeet recovery notice",
    )
}

/// Route successful decoder-cache notices through the native INFO log callback.
///
/// # Returns
/// A header copy that respects the daemon's log level without hiding warnings.
///
/// # Errors
/// Reports a missing or duplicate notice anchor in the pinned source.
pub fn patch_step_cache_source(source: &str) -> Result<String, String> {
    let source = replace_once(
        &source.replace("\r\n", "\n"),
        "namespace core_step_cache {",
        "namespace parakit_step_cache {",
        "decoder-cache namespace",
    )?;
    // Other native backends include the original header. Give the corrected
    // inline methods their own symbols rather than conflicting definitions.
    replace_once(
        &source,
        r#"                std::fprintf(stderr, "%s: step-graph cache ACTIVE — built bucket Lk=%d (width=%d, %d built)\n", tag, lk,
                             width > 0 ? width : kDefaultWidth, n_builds);"#,
        r#"                ggml_log_callback log_callback;
                void* log_user_data;
                ggml_log_get(&log_callback, &log_user_data);
                char notice[256];
                std::snprintf(notice, sizeof(notice), "%s: step-graph cache ACTIVE — built bucket Lk=%d (width=%d, %d built)\n", tag, lk,
                              width > 0 ? width : kDefaultWidth, n_builds);
                log_callback(GGML_LOG_LEVEL_INFO, notice, log_user_data);"#,
        "decoder-cache success notice",
    )
}

/// Configure the Cohere CPU backends and reject incomplete transcriptions.
///
/// # Arguments
///
/// * `source` - Original pinned Cohere translation unit.
///
/// # Returns
///
/// A source copy with a session thread budget for the front end and CPU
/// inference, and an end-of-sequence requirement on each transcribed chunk.
///
/// # Errors
///
/// Reports missing or duplicate native source anchors.
pub fn patch_cohere_source(source: &str) -> Result<String, String> {
    let source = replace_once(
        &source.replace("\r\n", "\n"),
        "#include \"core/step_graph_cache.h\"",
        "#include \"core/step_graph_cache.h\"\nnamespace core_step_cache = parakit_step_cache;",
        "Cohere decoder-cache namespace",
    )?;
    let source = patch_cohere_threads(&source)?;
    patch_cohere_completion(&source)
}

fn patch_cohere_threads(source: &str) -> Result<String, String> {
    let source = replace_once(
        source,
        r#"    c->params = params;
    c->backend_cpu = core_cpu_backend::init();
    core_cpu_backend::set_n_threads(c->backend_cpu, params.n_threads > 0 ? params.n_threads : 4);
    c->backend = params.use_gpu ? crispasr_init_gpu_backend() : nullptr;
    if (!c->backend)
        c->backend = c->backend_cpu;"#,
        r#"    params.n_threads = params.n_threads > 0 ? params.n_threads : 4;
    c->params = params;
    c->backend_cpu = core_cpu_backend::init();
    c->backend = params.use_gpu ? crispasr_init_gpu_backend() : nullptr;
    if (!c->backend)
        c->backend = c->backend_cpu;
    core_cpu_backend::set_n_threads(c->backend_cpu, params.n_threads);
    // GPU selection may return a separate CPU backend.
    if (c->backend != c->backend_cpu && core_cpu_backend::is_cpu(c->backend))
        core_cpu_backend::set_n_threads(c->backend, params.n_threads);"#,
        "Cohere CPU thread count",
    )?;
    let source = replace_once(
        &source,
        r#"    if (cpu && env_or("CRISPASR_COHERE_V2_CPU_BLAS", cpu_blas_default))
        c->backend_blas = ggml_backend_init_by_name("BLAS", nullptr);"#,
        r#"    if (cpu && env_or("CRISPASR_COHERE_V2_CPU_BLAS", cpu_blas_default)) {
        auto dev = ggml_backend_dev_by_name("BLAS");
        if (dev) {
            // Other pinned ggml BLAS providers ignore the limit inside SGEMM.
            const std::string provider = ggml_backend_dev_description(dev);
            const bool bounded = provider == "OpenBLAS" || provider == "BLIS" || provider == "AOCL-BLAS" ||
                                 provider == "NVPL" || provider == "MKL";
            auto reg = ggml_backend_dev_backend_reg(dev);
            auto set_threads = reinterpret_cast<ggml_backend_set_n_threads_t>(
                ggml_backend_reg_get_proc_address(reg, "ggml_backend_set_n_threads"));
            if (bounded && set_threads) {
                c->backend_blas = ggml_backend_dev_init(dev, nullptr);
                if (c->backend_blas)
                    set_threads(c->backend_blas, params.n_threads);
            }
        }
    }"#,
        "Cohere BLAS thread count",
    )?;
    let source = replace_once(
        &source,
        "std::vector<float> compute_mel(const model& m, const float* samples, int n, int& T) {\n    const auto& hp = m.hp;",
        "std::vector<float> compute_mel(const cohere_v2_context* c, const float* samples, int n, int& T) {\n    const auto& m = c->m;\n    const auto& hp = m.hp;",
        "Cohere mel context",
    )?;
    let source = replace_once(
        &source,
        "    core_mel::Params p;\n    p.n_fft = hp.n_fft;",
        "    core_mel::Params p;\n    p.n_threads = c->params.n_threads;\n    p.n_fft = hp.n_fft;",
        "Cohere mel thread count",
    )?;
    let source = replace_once(
        &source,
        "compute_mel(c->m, samples, n, T)",
        "compute_mel(c, samples, n, T)",
        "Cohere mel API call",
    )?;
    replace_once(
        &source,
        "compute_mel(c->m, samples + st.a, st.b - st.a, st.T)",
        "compute_mel(c, samples + st.a, st.b - st.a, st.T)",
        "Cohere mel transcription call",
    )
}

/// Honor a session's thread budget without changing the mel projection precision.
///
/// # Returns
///
/// A source copy that uses bounded native rows for a thread-limited FP32 projection.
///
/// # Errors
///
/// Reports a missing or duplicate projection anchor in the pinned source.
pub fn patch_mel_source(source: &str) -> Result<String, String> {
    let source = replace_once(
        &source.replace("\r\n", "\n"),
        r#"    const bool projection_parallel = crispasr_env::truthy("CRISPASR_MEL_PROJECTION_PARALLEL");"#,
        r#"    bool projection_parallel = crispasr_env::truthy("CRISPASR_MEL_PROJECTION_PARALLEL");
#if defined(HAVE_BLAS)
    // Bounded FP32 uses the native rows in place of CBLAS.
    if (p.matmul == MatmulPrecision::Float && p.n_threads > 0) {
        const bool bounded_default = p.n_threads > 1 && !crispasr_env::present("CRISPASR_MEL_PROJECTION_PARALLEL");
        projection_parallel = mel_parallel && (projection_parallel || bounded_default);
    }
#endif"#,
        "mel bounded OpenMP projection",
    )?;
    let source = replace_once(
        &source,
        "        do_matmul(double{0});\n    } else {\n#if defined(HAVE_BLAS)",
        "        do_matmul(double{0});\n#if defined(HAVE_BLAS)\n    // CBLAS has no portable per-call thread limit.\n    } else if (p.n_threads <= 0) {",
        "mel CBLAS thread budget",
    )?;
    replace_once(
        &source,
        "#else\n        do_matmul(float{0.0f});\n#endif\n    }",
        "#endif\n    } else {\n        do_matmul(float{0.0f});\n    }",
        "mel bounded FP32 projection",
    )
}

fn patch_cohere_completion(source: &str) -> Result<String, String> {
    let source = replace_once(
        source,
        r#"bool greedy(cohere_v2_context* c, const float* enc, int T_enc, const std::vector<int32_t>& prompt, int max_new,
            std::vector<int32_t>& out, std::vector<float>* logprobs, std::vector<float>* all_logits) {"#,
        r#"bool finish_transcript_chunk(bool reached_eos) {
    if (!reached_eos)
        fprintf(stderr, "%s: incomplete decode (chunk ended without EOS); transcription discarded\n", kTag);
    return reached_eos;
}

bool greedy(cohere_v2_context* c, const float* enc, int T_enc, const std::vector<int32_t>& prompt, int max_new,
            std::vector<int32_t>& out, std::vector<float>* logprobs, std::vector<float>* all_logits,
            bool require_eos = true) {"#,
        "Cohere single-chunk decoder",
    )?;
    // The beam paths stay unpatched: Parakit never sets a session beam size, so
    // Cohere keeps its greedy default (`beam_size = 1`).
    let source = replace_once(
        &source,
        r#"    for (int step = 0; step < limit; step++) {
        if (all_logits)
            all_logits->insert(all_logits->end(), logits.begin(), logits.end());
        const int t = pick_token(c, hw, logits.data(), (int)logits.size(), scratch);
        if (t == hp.eos)
            break;"#,
        r#"    bool reached_eos = false;
    for (int step = 0; step < limit; step++) {
        if (all_logits)
            all_logits->insert(all_logits->end(), logits.begin(), logits.end());
        const int t = pick_token(c, hw, logits.data(), (int)logits.size(), scratch);
        if (t == hp.eos) {
            reached_eos = true;
            break;
        }"#,
        "Cohere greedy EOS tracking",
    )?;
    let source = replace_once(
        &source,
        "        ggml_backend_event_synchronize(c->kpipe_ev[spec_slot]);\n    // Measurement only",
        "        ggml_backend_event_synchronize(c->kpipe_ev[spec_slot]);\n    if (require_eos && !finish_transcript_chunk(reached_eos))\n        return false;\n    // Measurement only",
        "Cohere greedy completion",
    )?;
    let source = replace_once(
        &source,
        "    return true;\n}\n\nbool build_prompt(",
        "    return finish_transcript_chunk(std::all_of(done.begin(), done.end(), [](char eos) { return eos != 0; }));\n}\n\nbool build_prompt(",
        "Cohere grouped greedy completion",
    )?;
    let source = replace_once(
        &source,
        "    std::vector<int32_t> all_ids;\n    std::vector<float> all_lp;",
        r#"    if (std::min(hp.max_length, hp.max_ctx) <= (int)prompt.size()) {
        fprintf(stderr, "%s: decoder context has no room after the prompt; transcription discarded\n", kTag);
        return nullptr;
    }
    std::vector<int32_t> all_ids;
    std::vector<float> all_lp;"#,
        "Cohere transcription token capacity",
    )?;
    // The raw decoder API deliberately returns a caller-limited token/logit prefix.
    replace_once(
        &source,
        "                out_logits ? &all : nullptr))",
        "                out_logits ? &all : nullptr, /*require_eos=*/false))",
        "Cohere raw decoder",
    )
}

/// Apply the small corrections to exactly the source version we reviewed.
///
/// An override/upgraded source with different anchors must be reviewed before
/// it can silently replace these correctness fixes.
///
/// # Arguments
///
/// * `source` - Complete original CrispASR C API translation unit.
///
/// # Returns
///
/// A corrected source copy using Parakit's tested native helpers.
///
/// # Errors
///
/// Reports missing or duplicate patch anchors when the input differs from the
/// reviewed native source.
///
/// # Panics
///
/// Does not panic.
pub fn patch_source(source: &str) -> Result<String, String> {
    // Git checkouts on Windows may use CRLF; native patch anchors use LF.
    let source = source.replace("\r\n", "\n");
    let mut source = replace_once(
        &source,
        "#include \"crispasr_session.h\"",
        "#include \"crispasr_session.h\"\n#include \"qwen_correctness.hpp\"",
        "correctness helper include",
    )?;
    source = replace_once(
        &source,
        "        ranges = audio_chunking::drop_speechless_ranges(pcm, (size_t)n_samples, ranges, (size_t)(SR / 10));",
        "        ranges = s->backend == \"qwen3\"\n            ? parakit_asr::qwen_speech_ranges(pcm, (size_t)n_samples, ranges, (size_t)(SR / 10))\n            : audio_chunking::drop_speechless_ranges(pcm, (size_t)n_samples, ranges, (size_t)(SR / 10));",
        "Qwen gain-independent range filter",
    )?;

    let begin = source
        .find("static crispasr_session_result* transcribe_autochunk(")
        .ok_or("native correction anchor missing: transcribe_autochunk")?;
    let end = source[begin..]
        .find("// Applies the session's resident")
        .map(|end| begin + end)
        .ok_or("native correction anchor missing: autochunk end")?;
    let chunk = replace_once(
        &source[begin..end],
        CHUNK_START,
        CHUNK_REPLACEMENT,
        "chunk merger",
    )?;
    let chunk = replace_once(
        &chunk,
        "        delete part;\n    }\n    return merged;",
        "    });",
        "chunk merger end",
    )?;
    source.replace_range(begin..end, &chunk);

    let begin = source
        .find("    // mega-asr is handled here too")
        .ok_or("native correction anchor missing: Qwen session")?;
    let end = source[begin..]
        .find("#endif")
        .map(|end| begin + end)
        .ok_or("native correction anchor missing: Qwen session end")?;
    let qwen = replace_once(
        &source[begin..end],
        "        std::free(eos_arr);\n\n        const int last_off",
        "        std::free(eos_arr);\n        if (s->backend == \"qwen3\" && !parakit_asr::valid_eos(n_eos, eos_id, vocab)) {\n            fprintf(stderr, \"crispasr[qwen3]: invalid EOS tokenization (expected one in-vocabulary token)\\n\");\n            std::free(logits);\n            delete r;\n            return nullptr;\n        }\n\n        const int last_off",
        "Qwen EOS validation",
    )?;
    let qwen = replace_once(
        &qwen,
        "        std::free(logits);\n\n        // Detokenize",
        "        std::free(logits);\n        if (s->backend == \"qwen3\" && !parakit_asr::decode_completed(dec.tokens, eos_id, vocab, q3_max_new)) {\n            fprintf(stderr, \"crispasr[qwen3]: incomplete decode (%s, generated %zu of %d tokens); transcription discarded\\n\",\n                    dec.tokens.size() >= (size_t)q3_max_new ? \"generation limit reached without EOS\" : \"decoder stopped before EOS\",\n                    dec.tokens.size(), q3_max_new);\n            delete r;\n            return nullptr;\n        }\n\n        // Detokenize",
        "Qwen completion gate",
    )?;
    let qwen = replace_once(
        &qwen,
        DETOKENIZE,
        DETOKENIZE_REPLACEMENT,
        "Qwen metadata parser",
    )?;
    source.replace_range(begin..end, &qwen);
    Ok(source)
}

/// Apply a correction at one unambiguous source anchor.
///
/// # Arguments
///
/// * `source` - Text to correct.
/// * `needle` - Expected source anchor.
/// * `replacement` - Text to use at the anchor.
/// * `label` - Correction name for diagnostics.
///
/// # Returns
///
/// The source with the matching text replaced.
///
/// # Errors
///
/// Returns an error if the anchor is missing or occurs more than once.
pub(super) fn replace_once(
    source: &str,
    needle: &str,
    replacement: &str,
    label: &str,
) -> Result<String, String> {
    let count = source.matches(needle).count();
    if count != 1 {
        return Err(format!(
            "native correction anchor {label:?}: expected once, found {count}; review the CrispASR source override or upgrade"
        ));
    }
    Ok(source.replacen(needle, replacement, 1))
}

const CHUNK_START: &str = r#"    auto* merged = new crispasr_session_result();
    for (const auto& range : ranges) {
        const size_t b = range.first, e = range.second;
        const int saved_tokens = s->max_new_tokens;
        if (s->max_new_tokens_per_second > 0.0f) {
            session_apply_max_new_tokens(s, core_session::compute_piece_max_tokens(s->max_new_tokens_per_second,
                                                                                   s->max_new_tokens_min, (int)(e - b),
                                                                                   SR, saved_tokens));
        }
        crispasr_session_result* part = transcribe_single(s, pcm + b, (int)(e - b), language);
        if (s->max_new_tokens_per_second > 0.0f) {
            session_apply_max_new_tokens(s, saved_tokens);
        }
        if (!part)
            continue;"#;

const CHUNK_REPLACEMENT: &str = r#"    return parakit_asr::transcribe_chunks<crispasr_session_result>(
        ranges,
        [&](const auto& range) {
            const size_t b = range.first, e = range.second;
            const int saved_tokens = s->max_new_tokens;
            if (s->max_new_tokens_per_second > 0.0f) {
                session_apply_max_new_tokens(s, core_session::compute_piece_max_tokens(
                    s->max_new_tokens_per_second, s->max_new_tokens_min, (int)(e - b), SR, saved_tokens));
            }
            auto* part = transcribe_single(s, pcm + b, (int)(e - b), language);
            if (s->max_new_tokens_per_second > 0.0f) {
                session_apply_max_new_tokens(s, saved_tokens);
            }
            return part;
        },
        [&](auto& merged_result, auto& part_result, const auto& range) {
        auto* merged = &merged_result;
        auto* part = &part_result;
        const size_t b = range.first;"#;

const DETOKENIZE: &str = r#"        std::string transcript;
        std::vector<ca_token_record> toks;
        toks.reserve(dec.tokens.size());
        bool capture_language = false;
        for (size_t i = 0; i < dec.tokens.size(); i++) {
            const int32_t id = dec.tokens[i];
            if (id == eos_id)
                break;
            const char* raw_piece = qwen3_asr_token_text(s->qwen3_ctx, id);
            if (!raw_piece || !*raw_piece)
                continue;
            std::string raw = raw_piece;
            // Skip qwen3 special tokens and structured tags.
            if (raw.size() >= 2 && raw[0] == '<' && raw[1] == '|')
                continue;
            if (raw.size() >= 2 && raw[0] == '<' && raw.back() == '>')
                continue;
            if (raw.size() >= 5 && raw[0] == '[' && raw[1] == 'P' && raw[2] == 'A' && raw[3] == 'D')
                continue;
            std::string piece = gpt2_byte_decode(raw);
            if (!raon && piece == "language") {
                capture_language = true;
                continue;
            }
            if (capture_language) {
                capture_language = false; // language name eaten, no transcript contribution
                continue;
            }
            transcript += piece;
            ca_token_record tk;
            tk.text = piece;
            tk.t0 = -1;
            tk.t1 = -1;
            tk.p = (i < dec.probs.size()) ? dec.probs[i] : -1.0f;
            toks.push_back(std::move(tk));
        }"#;

const DETOKENIZE_REPLACEMENT: &str = r#"        std::vector<std::string> pieces(dec.tokens.size());
        for (size_t i = 0; i < dec.tokens.size(); i++) {
            if (dec.tokens[i] == eos_id)
                break;
            const char* raw = qwen3_asr_token_text(s->qwen3_ctx, dec.tokens[i]);
            if (raw)
                pieces[i] = gpt2_byte_decode(raw);
        }
        pieces = parakit_asr::transcript_pieces(std::move(pieces), !raon && assistant_prefill.empty());
        std::string transcript;
        std::vector<ca_token_record> toks;
        toks.reserve(pieces.size());
        for (size_t i = 0; i < pieces.size(); i++) {
            if (pieces[i].empty())
                continue;
            transcript += pieces[i];
            ca_token_record tk;
            tk.text = std::move(pieces[i]);
            tk.t0 = -1;
            tk.t1 = -1;
            tk.p = (i < dec.probs.size()) ? dec.probs[i] : -1.0f;
            toks.push_back(std::move(tk));
        }"#;
