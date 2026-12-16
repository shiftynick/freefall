# Optional offline model checks

## Meeting notes

Use the [same preparation commands](#ticket-routing) as the ticket workflow.
Run `clients/linux/scripts/omarchy-model.sh notes-plan-test` to exercise the
[meeting planner](notes_plan.py) offline without a graphical session.

The request parser checks the whole instruction and whether Writer is
requested. Qwen must agree on the topic. Each note then gets an independent
classification as an action, decision or other context. Only the original
lines can become document content. The model cannot generate commands,
file paths or replacement text.

Eight supported requests passed. On the [31 synthetic notes](notes_plan_test.py)
used during development, the model labeled 25 correctly. It selected five
context lines and treated one decision as an action. This sample includes
the five demo notes and was used to tune the prompt. Review each selection.

To test the [Qt workflow](README.md#meeting-notes) in a disposable graphical
session, run `clients/linux/scripts/omarchy-lab.sh notes-test`. The default
`write` case verifies a corrected selection in the actual ODT file. Append
`read`, `scope`, `decline`, `replay`, `invalid` or `changed` for a
read-only task, missing app permission, refusal, stale approval, invalid line
index or a file that appears during review. Each run starts a new sandbox.

## Ticket routing

Run the two preparation commands from the repository root once. They use the
network to populate the local cache. If the lab is already prepared, skip the
first command.

```sh
clients/linux/scripts/omarchy-lab.sh prepare
clients/linux/scripts/omarchy-model.sh prepare-tasks
```

The task model is [Qwen2.5-0.5B-Instruct Q4_K_M](https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/tree/9217f5db79a29953eb74d5343926648285ec7e67).
Its weights add about 491 MB. The 24 MB llama.cpp runtime is shared with
the vision check. [SHA-256 checks](tasks.sha256) run before the model starts.

| Offline command | Purpose |
| --- | --- |
| `clients/linux/scripts/omarchy-model.sh verify-tasks` | Verify both cached files. |
| `clients/linux/scripts/omarchy-model.sh planner-test` | Test eight supported requests and refusals for invalid instructions, app selection and model responses. |
| `clients/linux/scripts/omarchy-lab.sh app-test` | Exercise the [task window](README.md#try-the-task-window) offscreen with the model and real Linux client. |
| `clients/linux/scripts/omarchy-lab.sh tasks` | Run the cross-app workflow on a fresh desktop. |
| `clients/linux/scripts/omarchy-model.sh score-tasks` | Measure the classifier on 20 synthetic messages without a display. It prints the misses and score. |

The [inbox](tickets.py) shuffles four synthetic requests and assigns fresh
four-digit IDs. The Qt draft form switches button positions after each save.
A third app stays in front. Each of the two background apps has its own
ScreenCast stream, process binding and WebSocket session with the Freefall Hub.

The [workflow](tasks.py) reads the GTK labels from AT-SPI. Only the message
goes to the [classifier](routing.py). The model must answer exactly
`Billing` or `Shipping`. The workflow copies the ID directly from the
inbox and finds the matching named button in the current Qt element table.
It uses Freefall's `act` path with the local safety checks and waits for the
updated field and draft labels before proceeding. No model text is executed
as a command. The [Rust test](../tests/omarchy_tasks.rs) checks the saved
rows independently against the inbox's expected results.

In three consecutive runs, 12 drafts matched their source tickets across
33 background actions. These runs repeat the same four messages. On the
broader development sample, which includes those four, the model classified
17 of 20 correctly. It sent a tracking problem and two missing-order reports
to Billing. The check measures a two-choice classifier. It cannot identify
other categories or reliably handle ambiguous requests. Nothing is sent to a
customer or a real queue.

The interactive [planner](planner.py) uses the same local model to pick one
of three operations. A separate parser must agree with that choice and
extract the count or ID directly from the request. The planner test includes
examples similar to the prompt. It checks the supported vocabulary and
doesn't measure how well the model understands arbitrary instructions.

## Window colors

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

The vision download is about 303 MB in `.scratch/omarchy/model`. The pinned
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
