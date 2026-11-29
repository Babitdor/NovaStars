# Vendored kokoro-en 0.1.4 — why this fork exists

Source: [pguso/kokoro](https://github.com/pguso/kokoro) crate `kokoro-en`, version 0.1.4
(crates.io), vendored unchanged except for the patches listed below. License: Apache-2.0
(`LICENSE`), © the upstream authors.

## Why vendor at all

Upstream declares `ort = "^2.0.0-rc.11"` while each release actually targets one exact
`ort` release candidate:

| Pairing | Result |
| --- | --- |
| 0.1.5 + ort rc.15 (what cargo resolves today) | Does not compile: rc.15 requires `&Environment` in `Session::builder`, and `run_async` tensor views now need `'static`. |
| 0.1.5 + ort rc.12–rc.14 | Does not resolve: it enables `lax-feature-matching`, an rc.12+ feature, while its code predates rc.14's `Session::builder` change. |
| 0.1.4 + ort rc.12 | Compiles, but ort-sys rc.12 panics on Windows during `copy_dylibs` (missing-dir bug, fixed in rc.14). |
| 0.1.4 + ort rc.13 | Does not compile: `ort::execution_providers::CUDAExecutionProvider` was renamed. |

No published pairing builds on Windows, so the crate is vendored and patched.

## Patches (all in `src/lib.rs`, `src/synthesizer.rs`, `Cargo.toml`)

1. **ort rc.15** — `Cargo.toml` pins `=2.0.0-rc.15` with only the `ndarray` feature; upstream's
   `coreml`/`cuda` features are dropped because Nova speaks on CPU only.
2. **Environment** — rc.15 requires `Session::builder(&Environment)` and allows one environment
   per process, while `build_and_probe_session` can build a session more than once. The
   environment is now built once in `vendor/nova-onnx-env` and shared with the Canary dictation
   model, so the two never race `ort::init()`.
3. **Execution providers** — the macOS CoreML and CUDA/DirectML branches are removed; this fork
   registers no hardware EPs and always speaks on CPU. `KOKORO_ORT_PROVIDER` is accepted but
   only logged.
4. **Owned tensors** — `TensorRef::from_array_view(&x)` became `Tensor::from_array(x)` wherever
   inputs cross `run_async`, whose rc.15 signature requires `'static` data.

5. **Names read as words** — `src/g2p/letter_sound.rs` adds letter-to-sound rules, used in
   `g2p/backend.rs` where Misaki would otherwise spell an unknown word letter by letter (no
   eSpeak in this build). All-caps words of four letters or fewer stay spelled (acronyms).
   `l_actrice_and_curmer_use_word_phones_not_spelling` also accepts the rules' `ˈkɚmɚ`.
6. **User pronunciations** — `g2p/lexicon.rs` gains `set_user_lexicon`, a runtime word → IPA map
   checked before every other source, so NovaStars' Settings edits apply without a restart.

Everything else — G2P, tokenizer, voice-pack decoding, streaming, tests — is upstream code.

## Updating

Re-check upstream releases first; if a new `kokoro-en` builds against a current `ort` unpatched,
delete this directory and the `[patch.crates-io]` entry in `src-tauri/Cargo.toml`. When re-pinning
`ort`, re-run `cargo test` and read ort's changelog: both the environment model and the EP module
have changed between release candidates.
