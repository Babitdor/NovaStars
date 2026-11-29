# Vendored canary-rs 0.3.0 — why this fork exists

Source: [`mmende/canary-rs`](https://github.com/mmende/canary-rs) crate `canary-rs` 0.3.0
(crates.io). License: MIT (`LICENSE.md`), © the upstream authors.

## Why vendor at all

Upstream declares `ort = "2.0.0-rc.12"`. Cargo resolves that requirement to the `rc.15` Nova
already uses for Kokoro, and 0.3.0 does not compile against rc.15:

| Problem | Patch |
| --- | --- |
| rc.15 requires `Session::builder(&Environment)` | Both model crates share the one process-wide environment in `vendor/nova-onnx-env`. |
| rc.15 gates `ort::ep::coreml` behind a feature and moved its API | CoreML is removed from this fork. Nova runs Canary on CPU only. |
| Upstream's CoreML branch enabled external initializer loading | Removed with the provider; the pinned 180M int8 export is self-contained. |

No published Canary crate pairs with the current `ort` on Windows, so the crate is vendored and
patched. The fork keeps every other execution provider and the upstream decoding code.

## Patches

1. **`Cargo.toml`** — pins `ort = "=2.0.0-rc.15"`, adds `nova-onnx-env`, and drops the
   `coreml` feature and the example/test targets that are not vendored.
2. **`src/model.rs`** — builds sessions from `nova_onnx_env::environment()`, removes the
   `CoreML` provider variant, its `ExecutionConfig` fields/methods, and the external-data path.
3. **`src/execution.rs` / `src/lib.rs`** — removes the CoreML provider arm and its re-exports.

Everything else — audio loading, resampling, 128-bin mel features, prompt construction, greedy
and beam decoding, tokenizer, streaming — is upstream code.

## Updating

A newer `canary-rs` that builds against current `ort` should replace this directory and the
`[patch.crates-io]` entry in `src-tauri/Cargo.toml`. Re-check the 180M Flash `use_itn` warning
in the upstream README before dropping the patch: enabling ITN on this export produces empty
output.
