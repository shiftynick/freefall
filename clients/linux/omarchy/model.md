# Optional local vision check

The model test asks the same question about two images. SmolVLM must identify
the first background as blue and the second as red. Freefall's
`openai-compatible` provider sends a JPEG and a fixed prompt for each request.
The test checks the streamed replies and token usage. It never executes a
model response.

From the repository root, prepare the [Omarchy lab](README.md) and the model
cache once. These two preparation commands require internet access.

```sh
clients/linux/scripts/omarchy-lab.sh prepare
clients/linux/scripts/omarchy-model.sh prepare
```

Use any of the following commands offline.

| Command | What it verifies |
| --- | --- |
| `clients/linux/scripts/omarchy-model.sh verify` | SHA-256 digests of the cached server, weights and vision projector. |
| `clients/linux/scripts/omarchy-model.sh test` | Two generated JPEGs, without a compositor or GPU. This is the default for the model script. |
| `clients/linux/scripts/omarchy-lab.sh vision` | The two disposable window captures in the full graphical lab. The files exist only in the lab's temporary filesystem. |

## Resources and isolation

The extra download is about 303 MB in `.scratch/omarchy/model`. The pinned
files come from the [llama.cpp b13356 Linux x86-64 release](https://github.com/ggml-org/llama.cpp/releases/tag/b13356)
and the [SmolVLM-256M-Instruct Q8 model and projector](https://huggingface.co/ggml-org/SmolVLM-256M-Instruct-GGUF/tree/b9e4379657e1450d04d02eec8e345667265b0a00).
Each inference run verifies [the checksums](model.sha256) before extracting
the runtime into private temporary storage.

The server runs at reduced priority with two CPU inference threads, GPU
offload disabled and a single request slot. It listens on loopback inside a
fresh network namespace. The host network, login session and credentials are
unavailable. No API key is required. The server exits after the test, including
on a rejected answer or timeout.

This tests local vision and provider streaming. It does not measure general
UI understanding, tool use, or the reliability of a model making decisions
about a live desktop.
