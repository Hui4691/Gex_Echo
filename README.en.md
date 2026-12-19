# <img src="docs/figures/gex-echo-logo.png" alt="" width="32" height="32" align="absmiddle"> Gex Echo

**AI product design and independent review for complex business systems.**

[中文](README.md) · [Four gates](#from-request-to-handoff) · [Five capabilities](#five-core-capabilities) · [Owner decisions](#owner-decisions) · [System design](#system-design) · [Quick start](#quick-start)

A customer asks for a booking button. Two people can still reserve the same slot from different screens. **What should the second person see, and which system decides who gets the slot?** Gex Echo helps a product owner answer those questions before implementation and carry the decision into a prototype, a PRD and acceptance tests.

**Codex CLI** investigates and drafts. **Pi** uses a different model family to plan checks before seeing the draft, then tests it against the frozen plan. The **Rust host** controls access, records evidence and ties each approval to a version in SQLite. The product owner decides what to ship.

[Choose a route](#routing) · [Configure both agents](docs/install-rust.md#install-and-try-it) · [Linux x86_64 release](https://github.com/Hui4691/Gex_Echo/releases/tag/v0.0.10)

[![The coordinator runs four gates with two agents. The owner approves work, selects decisions for reuse and separately authorizes changes to review methods.](docs/figures/system.en.png)](docs/figures/system.en.png)

## Who it helps

| If you are a… | You can use Gex Echo to… |
| --- | --- |
| B2B or SaaS product manager | Trace permissions, existing records, cross-module dependencies and failure recovery through a business process. |
| Solo developer | Check a design before coding, try the interactions and turn expected outcomes into testable requirements. |
| Frequent user of AI coding tools | Give Codex, Pi or another coding agent approved rules, a prototype and acceptance tests so it has fewer decisions to guess at. |
| Agent framework developer | Study or reuse role-based disclosure, independent review, versioned approval, decision memory and method evolution. |

## Routing

G0 uses the worker's and independent reviewer's first assessments to judge scope and risk. It adds no separate model call. Local projects and Multica use the standard four gates by default.

![G0 routes local changes, standard requests and linked work. A veto sends fast work to G1.](docs/figures/routing.en.png)

| Request | Route | Owner decision |
| --- | --- | --- |
| A local change with clear boundaries, such as a message that leaves permissions and state unchanged | Opt in to the fast path. F1 establishes scope and evidence. F2 delivers and independently checks the change. A review veto sends it to standard G1. | `final` asks at delivery. `both` also asks after F1. |
| A new booking rule affecting two entry points | Standard G1–G4. Test who gets the slot, how the other user recovers and how both screens reflect the result. | Choose 4, 2 or 1 checkpoints. Each gate still gets an independent review. |
| Coupled outcomes such as booking, cancellation and waitlist promotion | In the local CLI, agree on overall G1 before splitting by outcome. Check dependent designs after G2 and handoffs after G4. | Approve the split and sign off on the combined result. [Family commands](crates/gex-cli/src/local/family.rs) |

The Linux ZIP includes `fast-trial`. Before intake, set `project.fast_review` in `.gex/project.json` or the board configuration to `final` or `both`. Leave it unset for standard routing. Use `init --require-all-gates` to require all four approvals. After escalation, the owner reviews the standard design afresh.

## From request to handoff

Each gate answers a different product question. Its outputs become inputs to the next gate.

| Gate | What the team needs to know | What carries forward |
| --- | --- | --- |
| G1 · Discovery | What outcome matters? What exists, what can be reused and what simpler approach would work? | `scope.md` describes the goal, feasibility and trade-offs. For branches and handoffs, include current evidence in `facts.md` and a business flow in `flow.md`. |
| G2 · Product design | What changes at each entry point? How do systems exchange results? Which changes could we omit? | `design.md` maps functions to modules, rules and rollout order. `sequence.md` shows handoffs. `scenarios.md` tests the plan through real user actions. |
| G3 · Interaction design | Where does a user start? Which existing actions still work? What happens on success, refusal, cancellation or retry? | `map.md` connects features to scenarios. `controls.md` defines each page or process step. The team can replay a prototype or follow a backend walkthrough. |
| G4 · Specifications and handoff | Can engineering and QA implement and verify the change using the package alone? | The service assembles the current artifacts, adds test data, steps, dependencies and release conditions, and exports a ZIP after sign-off. |

At G4, the reviewer first reads only the handoff files and restates the behavior they describe. It then checks those files against the original evidence. This catches specifications that make sense only to someone who was in the room when the team made the decision.

## Five core capabilities

### 1. Progressive disclosure

Past designs help explain the current system. A new goal may call for a different solution. The coordinator starts with the request, binding constraints and a list of sources the role may read. An agent can follow a summary to the original evidence when it needs an answer. The read log distinguishes material that was listed from material actually opened.

The workflow separates observed behavior, approved rules and proposed changes. When a missing fact would change the design, the owner gets a question before work proceeds.

The host supplies evidence by default. For optional G1 investigation, add `"investigation":"g1-mcp-v1"` to either role before creating the ledger. This requires a compatible Responses gateway and a frozen research snapshot. Each role can search authorized Wiki and code, open source ranges and follow skill references. L0 lists entries, L1 shows conditions and exceptions, and L2 opens the full text and dependencies. Search results point to evidence. Only the opened source can support a claim. With ChatGPT login, the worker uses host-mediated lookup. Other gates also use host-mediated lookup. [Snapshot tools](crates/gex-cli/src/snapshot.rs)

![The role receives the goal, constraints and an index, then opens relevant sources to verify a claim.](docs/figures/context.en.png)

### 2. Independent review

Pi runs R1 and R2 in separate sessions. The host controls which evidence enters each session.

| Phase | What Pi receives | What Pi returns |
| --- | --- | --- |
| R1 · Plan | At G1, the original request and authorized evidence. From G2 on, applicable prior rules with approval status and, once approved, the G1 scope and supporting evidence. The current draft and personal preferences stay private. | Counterexamples, expected outcomes and evidence needed. The host freezes this plan before revealing the draft. |
| R2 · Verify | The frozen plan, the matching draft and evidence. At G4 a separate blind read of the handoff files comes first. | Findings for each check, with evidence and consequences. Revisions go back for verification. |

At G1, both roles independently recommend whether to proceed, defer or stop the whole request. For the booking example, R1 can ask what happens when two requests arrive together. R2 checks that only one reservation takes effect and the second user gets a usable next step. At G1 and G2, materially different viable options can go to the owner for arbitration. A missing fact can trigger a question.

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

**When does the owner review a standard request?** The worker prepares and revises the design, the reviewer checks the evidence, and the owner accepts or returns the version under review.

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
- If a dispute remains unresolved, the owner can change the scope or stop. For a runtime fault, fix the environment and reply `重试`.

![Different recovery paths for missing facts, rejected drafts, disputes and runtime failures.](docs/figures/recovery.en.png)

</details>

## System design

The Rust host owns the workflow. It can rebuild a role's view from the ledger when the client starts a new session. Each client runs in isolation with its own endpoint. Personal preferences are available only to the worker.

```mermaid
flowchart TD
    A["CLI or Multica"] <--> H["Rust host · gex-rs"]
    H <--> D[("SQLite · revisions and approvals")]
    H --> S["Authorized snapshot"]
    S --> W["Codex CLI · draft"]
    S --> R["Pi · independent plan"]
    W --> C["Host freezes draft and plan"]
    R --> C
    C --> V["Pi · new verification session"]
    V --> H
    H --> O["Owner review and handoff"]
```

| Module | Responsibility |
| --- | --- |
| [CLI](crates/gex-cli/src/local.rs) and [Multica](crates/gex-cli/src/board/multica.rs) | Receive requests and deliver drafts and packages. Additional channels must preserve project, task, author and notice revision. |
| [Coordinator](crates/gex-engine/src/lib.rs) and [state machine](crates/gex-storage/src/workflow/mod.rs) | Call the agents, check their results and handle revisions and approvals. The agents make judgments. Code enforces identity, version and state. |
| [Disclosure](crates/gex-knowledge/src/disclosure/mod.rs) and [role methods](gex_echo/skills/) | Select sources by project, role and gate. Only the worker sees registered personal preferences. |
| [Model clients](crates/gex-runtime/src/lib.rs) and [interaction checks](gex_echo/preview/) | Codex CLI drafts and Pi reviews. Ego Browser replays actions and records visible results. Verify permissions, writes and external services in the target environment. |
| [Routing](crates/gex-core/src/workflow/routing.rs) and [linked requests](crates/gex-storage/src/workflow/portfolio.rs) | Evaluate fast-path eligibility, track dependencies and check handoffs. |
| [Decisions](crates/gex-storage/src/workflow/decisions.rs) and [changes](crates/gex-storage/src/workflow/changes.rs) | Track decision versions and the approvals affected by a change. |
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

**Linux x86_64.** Download the [v0.0.10 ZIP and SHA256SUMS](https://github.com/Hui4691/Gex_Echo/releases/tag/v0.0.10) and follow the [installation guide](docs/install-rust.md). Keep the extracted folder intact. The [changes since v0.0.10](https://github.com/Hui4691/Gex_Echo/compare/v0.0.10...main) include G3 support for titled page headings and more specific revision feedback.

The ZIP includes the Rust host. Supply bubblewrap, Codex CLI, Pi and separate endpoints for the two clients. The default setup uses two private Unix sockets serving `POST /v1/responses`. The review endpoint must accept screenshots. Browser replay also needs Node.js, Chromium and Ego Browser.

<details>
<summary>Build from source with the release feature set</summary>

Install stable Rust and a C compiler, then run these commands at the repository root.

```bash
cargo build --release --locked --features fast-trial -p gex-cli --bin gex-rs
export PATH="$PWD/target/release:$PATH"
gex-rs --version
```

</details>

Configure `worker` and `reviewer` in `~/.config/gex-echo/routes.json` before creating the ledger. Select different model families and set each role's `model`, `thinking` and `timeout_secs`. The [sample routes](docs/install-rust.md) are examples. For a separate test environment, set `GEX_AGENT_ROUTES` and use a separate ledger. Keep old tasks with their original configuration. Run `gex-rs doctor` to check the local setup. It makes no inference request, so provider identity and image support still need verification.

In a separate project directory, prepare a UTF-8 request file. To change the minimum number of checkpoints, add `--reviews 2` or `--reviews 1` to the initialization command.

```bash
gex-rs init --name "Project name"
gex-rs new "Request title" --file requirement.md
gex-rs run
gex-rs status
```

Inspect the current files, then run `gex-rs reply CARD REV 'REPLY'` using the identifiers in the latest notice. Reply commands are in Chinese. See [Owner decisions](#owner-decisions).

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
