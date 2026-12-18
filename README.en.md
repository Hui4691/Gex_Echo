<p align="center">
  <img src="docs/figures/gex-echo-logo.png" alt="Gex Echo owl logo" width="160" height="160">
</p>

# Gex Echo

**An AI-powered product design and decision framework for complex business systems.**

[中文](README.md) · [Four gates](#from-request-to-handoff) · [Five capabilities](#five-core-capabilities) · [Owner decisions](#owner-decisions) · [System design](#system-design) · [Quick start](#quick-start)

> Carry confirmed product decisions through discovery, design, interaction testing and specification handoff. Use real mistakes to improve how AI checks the next request.

In a complex system, one rule passes through several hands. A product manager decides who can act and what happens to existing records. A designer makes those decisions visible in the interface. Engineers and testers translate them into behavior and acceptance criteria. An exception lost at any handoff can change what the team ships.

Gex Echo keeps those handoffs together. **A worker agent designs the solution. An independent reviewer looks for counterexamples. The product owner decides which trade-offs to accept.** A coordinator records exactly what the owner approved. The dotted line below leads to the next request. Reusing a decision and improving a review method follow separate paths.

[![The coordinator runs four gates with two agents. The owner approves work, selects decisions for reuse and separately authorizes changes to review methods.](docs/figures/system.en.png)](docs/figures/system.en.png)

## Who it helps

| If you are a… | You can use Gex Echo to… |
| --- | --- |
| B2B or SaaS product manager | Trace permissions, existing records, cross-module dependencies and failure recovery through a business process. |
| Solo developer | Check a design before coding, try the interactions and turn expected outcomes into testable requirements. |
| Frequent user of AI coding tools | Give Codex, Claude Code or another coding agent approved rules, a prototype and acceptance tests so it has fewer decisions to guess at. |
| Agent framework developer | Study or reuse role-based disclosure, independent review, versioned approval, decision memory and method evolution. |

## From request to handoff

Each gate answers a different product question. Its outputs become inputs to the next gate.

| Gate | What the team needs to know | What carries forward |
| --- | --- | --- |
| G1 · Discovery | Who is trying to do what? How does the work happen today? What can the current system support, and which direction is feasible? | One `scope.md` records the need, workflow, current behavior and trade-offs. An inline diagram can clarify handoffs or branches. |
| G2 · Product design | Set the UI aside. Who makes each decision, when does it take effect, what happens to existing records and downstream processes, and who can recover from failure? | `design.md` defines the rules, `sequence.md` shows the order of events and `scenarios.md` describes observable outcomes. |
| G3 · Interaction design | Where does a user start? Which existing actions still work? What happens on success, refusal, cancellation or retry? | `map.md` connects features to scenarios. `controls.md` defines each page or process step. The team can replay a prototype or follow a backend walkthrough. |
| G4 · Specifications and handoff | Can engineering and QA implement and verify the change using the package alone? | The service assembles the current artifacts, adds test data, steps, dependencies and release conditions, and exports a ZIP after sign-off. |

At G4, the reviewer first reads only the handoff files and restates the behavior they describe. It then checks those files against the original evidence. This catches specifications that make sense only to someone who was in the room when the team made the decision.

## Five core capabilities

### 1. Progressive disclosure

Past designs help explain the current system. A new goal may call for a different solution. The coordinator starts with the request, binding constraints and a list of sources the role may read. An agent can follow a summary to the original evidence when it needs an answer. The read log distinguishes material that was listed from material actually opened.

The workflow separates observed behavior, approved rules and proposed changes. When a missing fact would change the design, the owner gets a question before work proceeds.

![The role receives the goal, constraints and an index, then opens relevant sources to verify a claim.](docs/figures/context.en.png)

### 2. Independent review

A reviewer who sees the design first may test only the paths the author anticipated. Gex Echo gives the same reviewer two separate assignments.

| Phase | What the reviewer sees | What it must return |
| --- | --- | --- |
| R1 · Plan | Original evidence, valid decisions and applicable constraints. The candidate, earlier documents and personal preferences stay hidden. | A plan with counterexamples, expected outcomes and evidence that would settle each check. |
| R2 · Verify | The locked plan, the corresponding draft and verification evidence, with access to earlier artifacts as needed. | Findings tied to evidence. A failed check identifies the trigger and consequence, then gets retested after revision. |

At G1, both agents independently recommend whether to proceed, defer or stop for the current scope. Disagreement sends the draft back for revision. A sentence about postponing one feature cannot by itself halt the whole request.

![Plan against the request, lock the plan, reveal the draft and inspect the evidence.](docs/figures/sequence.en.png)

### 3. Reuse across gates

Rules define what is allowed. Scenarios describe the observable result. The feature map connects each scenario ID to an action, page or backend step. During assembly, the service checks that each rule has a scenario, each scenario has a path, and acceptance tests preserve the agreed outcomes.

![Scope, rules, scenarios and interactions feed several files in the handoff package.](docs/figures/reuse.en.png)

| In the package | Where it comes from |
| --- | --- |
| Product requirements document, `prd.md` | Scope and workflow from G1, rules from G2, interaction details from G3 and implementation dependencies from G4. |
| `sequence.md`, `map.md` and `architecture.md` | The reviewed sequence and feature map, plus a functional architecture diagram derived from the map. Diagram sources remain editable. |
| `prototype.html` or `demo.md` | The reviewed prototype or scenario walkthrough, ready for engineering and QA to follow. |
| `acceptance.md` and optional `guide.md` | Scenarios, expected results and entry points combined with the data and steps needed to run them. |
| `manifest.json` | File digests for integrity checks. Internal feedback and approval history remain on the execution host. |

### 4. Decision memory

**Does a decision made today apply to the next request?** Later gates use all valid decisions on the current task. For future work in the same project, the owner explicitly selects which decisions to reuse by ID at approval. Each record keeps its meaning, source and version. The owner can trace or revoke it. A task starts with a snapshot so later edits cannot silently change the basis of an ongoing review.

![All approved decisions apply within a task. Only selected decisions carry over to future requests.](docs/figures/memory.en.png)

### 5. Method evolution

Decision memory answers “What did we decide?” A review method answers “What should we check next time?”

After a task closes, maintainers investigate what allowed a defect to slip through. Missing evidence calls for a better source. A missed check may justify changing the worker's or reviewer's procedure. A proposal defines when it applies, when to exclude it and what would invalidate it. Retesting must catch the original error while accepting valid alternatives and excluding unrelated cases.

A second, independently closed request is required for verification. A general method also needs evidence from another project. The owner approves a specific version before new requests can use it. Maintainers can roll back the method. Model weights stay unchanged.

![Trace a missed case to its cause, propose a change, retest independently and approve before reuse.](docs/figures/learning.en.png)

## Owner decisions

**Every gate gets an independent review. When does the owner need to act?** The worker prepares and revises the design, the reviewer checks the evidence, and the owner accepts or returns the version under review.

![Drafting, independent review, revision, grouping and owner sign-off.](docs/figures/cycle.en.png)

By default, the owner reviews each gate. With two checkpoints, the owner first approves discovery and product design together, then interaction and handoff together. With one checkpoint, the owner sees all four gates at the end. A reviewed draft can inform later work while it awaits group approval. If risk rises, the service returns to the earliest missed checkpoint.

![Four, two or one owner checkpoints. Open circles carry drafts forward and gold checks sign off the group.](docs/figures/reviews.en.png)

**通过 accepts the recommendation shown on screen.** A recommendation to defer or stop always brings the request to the owner at G1. Accepting it pauses or ends the entire request. To revisit deferred work, reply with `恢复：…` and the changed conditions.

<details>
<summary>How do the coordinator and the two agents handle a checkpoint?</summary>

The coordinator binds each review to a task, gate, set of files and revision. It verifies the sender and version when a reply arrives. A stale reply cannot approve a newer draft, and a duplicate cannot advance the workflow twice.

![Submission, draft, independent planning, verification, owner decision and the next gate.](docs/figures/checkpoint.en.png)

</details>

<details>
<summary>When should I clarify, return, correct or retry?</summary>

- Supply missing facts with `补充：…`. Work resumes at the current gate unless the question identifies an earlier checkpoint.
- Request changes to the current draft with `退回：…`. A grouped review returns the whole group.
- Correct an earlier assumption with `更正G1：…`. Replace G1 with the earliest affected gate. Earlier valid work remains available.
- If two rounds of revision leave a dispute, the owner can change the scope or stop. For a runtime fault, fix the environment and reply `重试`.

![Different recovery paths for missing facts, rejected drafts, disputes and runtime failures.](docs/figures/recovery.en.png)

</details>

## System design

Four gates represent four product questions. The same two roles span the workflow, and each call can start a fresh session. The coordinator stores evidence, versions and progress and determines which action is allowed next.

| Module | Responsibility and extension points |
| --- | --- |
| [CLI](crates/gex-cli/src/local.rs) and [Multica](crates/gex-cli/src/board/multica.rs) | Receive requests and deliver drafts and packages. Additional channels must preserve project, task, author and notice revision. |
| [Coordinator](crates/gex-engine/src/lib.rs) and [state machine](crates/gex-storage/src/workflow/mod.rs) | Call the agents, check their results and handle revisions and approvals. The agents make judgments. Code enforces identity, version and state. |
| [Disclosure](crates/gex-knowledge/src/disclosure/mod.rs) and [role methods](gex_echo/skills/) | Select sources by project, role and gate. Only the worker sees registered personal preferences. |
| [Model clients](crates/gex-runtime/src/lib.rs) and [interaction checks](gex_echo/preview/) | Codex CLI drafts and Claude Code reviews by default. Ego Browser replays actions and records visible results. Verify permissions, writes and external services in the target environment. |
| [Assembly](crates/gex-core/src/checks/compose.rs) and [verification](crates/gex-delivery/src/lib.rs) | Connect rules, scenarios, pages and acceptance tests. Check files, diagram sources and delivery versions. |

See the [workflow and data contracts in Chinese](docs/engineering-contracts.md) and [illustration sources](docs/figures/README.md).

## Working with spec-driven development tools

Gex Echo can supply inputs to a coding agent. The product team approves business boundaries, interactions and acceptance criteria. Engineers then use the codebase to decide how to implement the change and break it into tasks.

| Downstream workflow | Suggested handoff |
| --- | --- |
| [Spec Kit](https://github.com/github/spec-kit) | Use the PRD and scenarios to describe requirements and success criteria. Check the feature map and sequence diagram for dependencies during planning. |
| [OpenSpec](https://github.com/Fission-AI/OpenSpec) | Compare approved changes with the existing specification. Identify added, changed or removed behavior and check the scope against the acceptance tests. |

Today the handoff uses files. Generating tool-specific directories, synchronizing specifications and reporting implementation progress back to Gex Echo are possible future integrations.

## Quick start

Download [v0.0.3](https://github.com/Hui4691/Gex_Echo/releases/tag/v0.0.3) for Apple silicon Macs, Windows x64, Linux x64 or Linux ARM64. Follow the [installation guide](docs/install-rust.md) to verify and extract the ZIP.

To build from source on Linux or Apple silicon Macs, install stable Rust and a C compiler and run these commands from the repository root.

```bash
cargo test --locked -p gex-cli --test portable
cargo build --release --locked -p gex-cli
export PATH="$PWD/target/release:$PATH"
gex-rs --help
gex-rs doctor
```

Real tasks use Codex CLI to draft and Claude Code to review. Sign in to both clients and check them with `gex-rs doctor`. Linux interaction replay also needs Node.js, Chromium and Ego Browser.

In a separate project directory, prepare a UTF-8 request file. To change the minimum number of checkpoints, add `--reviews 2` or `--reviews 1` to the initialization command.

```bash
gex-rs init --name "Project name"
gex-rs new "Request title" --file requirement.md
gex-rs run
gex-rs status
```

Inspect the current files, then run `gex-rs reply TASK_ID REVISION 'REPLY'` using the identifiers in the latest notice. Reply commands are in Chinese. See [Owner decisions](#owner-decisions).

### Initialize memory

Both stores start empty. Ask your client to read the relevant skill, then review the sources, proposed entries and destination before confirming.

| Skill | Scope |
| --- | --- |
| [Initialize personal memory](skills/gex-init-personal-memory/SKILL.md) | `~/.config/gex-echo-community/personal.json` stores working preferences visible only to the worker. |
| [Initialize project memory](skills/gex-init-project-memory/SKILL.md) | `.gex/knowledge.json` stores sourced facts and constraints for both agents in the current project. |

### Integrations and data

- Keep `.gex/` and the default output directory `deliveries/` out of your project's version control. Real tasks send selected context to model providers.
- The [Multica board](deploy/board.example.json) and terminal share workflow logic but keep separate task records. The board receives comments and attachments. Place its configuration in `~/.local/share/gex-echo-community/board/board.json` and adjust the [service files](deploy/) for your installation.
- Use the [stdio MCP server](crates/gex-cli/src/mcp.rs) with `gex-rs --project <installation> mcp` for project management or `gex-rs --project <project> mcp task` for tasks.

## License

Licensed under [Apache 2.0](LICENSE). The adapted PRD skill retains its [license](gex_echo/skills/pm-prd/LICENSE) and [attribution](gex_echo/skills/pm-prd/NOTICE).
