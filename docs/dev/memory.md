# Model Memory and Idle Offload

## Allocation Ownership

Session destruction releases owned weights, graph state, and backend buffers. Process allocators and GPU drivers may keep their caches. Check `parakit status --verbose` and compare memory before and after destruction to distinguish model residency from retained allocations. [Session lifecycle](architecture.md#state-machine)

Loading, readiness, and inference have different allocation patterns. Working space can grow with audio length and generation settings, and GPU inference also uses host memory.

## GPU Reload Accounting

When a bundled build can query free memory on its preferred GPU, it compares available memory with these estimates. The automatic and explicit device policies handle an insufficient result differently. See [idle offload](../running.md#idle-model-offload).

| Model and device | Estimated bytes needed |
| --- | --- |
| Qwen on Metal | Twice the GGUF file size plus 2 GiB |
| Qwen on other GPUs | GGUF file size plus 2 GiB |
| Parakeet, Cohere, or an unknown local model | GGUF file size plus 1 GiB |

The estimate covers model registration and typical dictation workspace. Measure longer inputs separately. See [the estimate](../../src/models/family.rs) and [device selection on reload](../../src/daemon/engine_runtime.rs).

### Metal Qwen Reload Accounting

With the default mmap loader, both Qwen's main model and its audio tower register a full-file Metal buffer view. The reload requirement counts both views against Metal's reported free memory.

Report host RSS and Metal allocations separately because they overlap on unified-memory systems. [Native model validation](model-validation.md#qwen-options-long-input-and-reload)

## Measuring Memory

Sample host RSS and per-process GPU allocation through startup, readiness, short and long inference, idle offload, and reload. Compare the rise from the offloaded baseline with the reload requirement because reported free GPU memory already excludes retained driver allocations. Record the sampling interval. Sampled peaks are lower bounds.

Record the model artifact, input audio, language and token settings, and build configuration alongside the host and backend details from the [native model checklist](model-validation.md). The [Linux GPU procedure](quality.md#linux-cudavulkan) includes example commands.
