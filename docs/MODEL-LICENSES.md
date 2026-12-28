# Models and third-party licenses

Models are downloaded on request and not part of Voxrilo. All come from
<https://huggingface.co/ggerganov/whisper.cpp> at revision `5359861c`, which lists
them as MIT. They are conversions of OpenAI's Whisper models.

| Choice | File | Size |
|---|---|---|
| Fast | `ggml-base-q5_1.bin` | 59.7 MB |
| Balanced (default) | `ggml-small-q8_0.bin` | 264.5 MB |
| Accurate | `ggml-large-v3-turbo-q8_0.bin` | 874.2 MB |

Linked code: whisper.cpp and ggml (MIT). Rust crates are listed in `Cargo.lock`; a
generated notice file is needed before the first release.
