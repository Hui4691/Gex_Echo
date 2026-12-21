# <img src="docs/figures/gex-echo-logo.png" alt="" width="32" height="32" align="absmiddle"> Gex Echo

[![Gex Echo product design and independent review](docs/figures/system.en.png)](docs/figures/system.en.png)

**Gex Echo turns business requests into independently reviewed designs, prototypes and engineering specifications.** Codex CLI investigates and drafts. Pi reviews. The product owner makes the decisions.

[中文](README.md) · [Quick start](#quick-start) · [Linux download](https://github.com/Hui4691/Gex_Echo/releases/latest) · [Installation](docs/install-rust.md#install-and-try-it)

## Routing

[![G0 routing, escalation and linked requests](docs/figures/routing.en.png)](docs/figures/routing.en.png)

The CLI and Multica default to four gates. For local changes, set `project.fast_review` to `final` for delivery approval or `both` for scope and delivery approval. Use the local [family commands](crates/gex-cli/src/local/family.rs) to split and verify linked requests.

## Four gates

[![From scope to handoff](docs/figures/reuse.en.png)](docs/figures/reuse.en.png)

| Gate | Work | Deliverables |
| --- | --- | --- |
| G1 Discovery | Establish the real goal, current behavior and feasibility. Test reuse, simplification and doing nothing. | Scope, evidence and a flow diagram for branches or handoffs |
| G2 Product design | Locate each feature, define upstream and downstream behavior, walk through scenarios and remove redundant steps. | Product plan, sequence diagram and scenarios |
| G3 Interaction | Replay normal paths, failures and recovery. | Feature map, control details and a prototype or backend walkthrough |
| G4 Handoff | Read the package blind, then check approved rules and scenarios. | PRD, architecture diagram, acceptance tests and a ZIP with a manifest |

## Independent review

[![Freeze the plan before revealing the draft](docs/figures/sequence.en.png)](docs/figures/sequence.en.png)

**R1 plans.** Pi investigates the request and defines counterexamples and expected outcomes. From G2 it also receives prior rules with approval status and any approved G1 scope and evidence. The draft and personal preferences stay hidden.

**R2 verifies.** In a fresh session Pi checks the draft and evidence against each plan item. Defects go back for revision. The owner can arbitrate consequential design choices.

## Evidence and memory

[![Role-based access to sources and skills](docs/figures/context.en.png)](docs/figures/context.en.png)

The host scopes frozen sources by project, role and gate. Optional [G1 snapshot MCP](crates/gex-cli/src/snapshot.rs) lets each role search Wiki and code, open originals and record evidence. Skills expand from an index to conditions, exceptions and full references.

[![Task decisions and reuse across requests](docs/figures/memory.en.png)](docs/figures/memory.en.png)

Both roles can check project facts. Only the worker receives personal preferences. The owner selects decisions for reuse. Source and version records trace the impact of changes.

Knowledge and memory use progressive L0, L1 and L2 reads. L0 provides triggers, L1 provides conditions and status, and L2 opens frozen originals with hash verification when evidence is needed. Project facts, business decisions, personal judgments, historical experience and product methods remain separate. Originals stay authoritative and indexes are rebuildable.

## Owner decisions

[![Owner checkpoints on the standard route](docs/figures/reviews.en.png)](docs/figures/reviews.en.png)

Owners approve each gate by default. Use `--reviews 2` or `--reviews 1` at initialization to group approvals. Each approval binds to a card and revision.

<details>
<summary>Review cycle</summary>

[![Review cycle](docs/figures/cycle.en.png)](docs/figures/cycle.en.png)

The worker checks the draft before review. The host presents verified work at the configured checkpoints.

</details>

<details>
<summary>Sign-off sequence</summary>

[![Sign-off sequence](docs/figures/checkpoint.en.png)](docs/figures/checkpoint.en.png)

Reply with the card and revision from the current notice.

</details>

<details>
<summary>Clarification, revision and retry</summary>

[![Clarification, revision and retry](docs/figures/recovery.en.png)](docs/figures/recovery.en.png)

Commands include `补充：事实` for facts, `退回：意见` for revision, `更正G1：新前提` for corrections and `重试` for retry.

</details>

<details>
<summary>Method evolution</summary>

[![Method evolution](docs/figures/learning.en.png)](docs/figures/learning.en.png)

Methods derived from missed cases become available to new tasks after independent testing and owner approval.

</details>

## System design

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

The Rust host records tasks, evidence, versions and approvals in SQLite. Each client uses a separate endpoint.

## Quick start

Follow the [installation guide](docs/install-rust.md#install-and-try-it) for Linux x86_64, Codex CLI, Pi and browser replay. Choose different model families in `~/.config/gex-echo/routes.json`. Run these commands in a project with a UTF-8 request file.

```bash
gex-rs doctor
gex-rs init --name "Project name"
gex-rs new "Request title" --file requirement.md
gex-rs run
gex-rs status
```

Running `run` sends selected context to the configured model providers. After reviewing the draft, approve it with `gex-rs reply CARD REV 通过`.

[Project memory](skills/gex-init-project-memory/SKILL.md) · [Preferences](skills/gex-init-personal-memory/SKILL.md) · [Multica](deploy/board.example.json) · [Contracts](docs/engineering-contracts.md) · [Figures](docs/figures/README.md)

Licensed under [Apache 2.0](LICENSE). The adapted PRD skill retains its [license](gex_echo/skills/pm-prd/LICENSE) and [attribution](gex_echo/skills/pm-prd/NOTICE).
