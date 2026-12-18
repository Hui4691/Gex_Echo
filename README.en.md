# Gex Echo Community

[中文](README.md) · [Workflow and data contracts (Chinese)](docs/engineering-contracts.md) · [Apache 2.0](LICENSE)

Gex Echo takes a product request through design, review and handoff. One AI agent drafts the solution, a second checks it independently, and the product owner makes the decisions. **The prototype, product requirements document (PRD) and acceptance tests all refer back to the same business rules.**

## From request to handoff

| Stage | Key question | What carries forward |
| --- | --- | --- |
| 1 · Scope | Who needs what, how does the process work today, and is the change feasible? | One `scope.md` captures the problem, workflow, current system and proposed direction. It sets the design boundary and supplies the PRD background. |
| 2 · Design | Which rules, permissions and exceptions determine the outcome? | Rule and scenario IDs connect the design and sequence diagrams to the prototype and tests. |
| 3 · Validation | Can users complete the task and recover from errors? | An interactive prototype or a walkthrough of a backend process connects each step to a scenario through the feature map. |
| 4 · Handoff | Can engineering and QA implement and verify the design? | The service assembles the current artifacts with dependencies, test steps and release requirements. Owner approval releases the package. |

## How review works

- **The worker** starts with the goal, constraints and a source index. It looks up details as needed. Missing information that affects a decision pauses the task for clarification.
- **The reviewer** plans checks and counterexamples before seeing the draft, then inspects the evidence and retests earlier findings. At the first stage both agents independently assess whether the current scope should proceed.
- **The service** tracks versions and evidence. It checks who replied and which task and revision the reply covers. Changing an assumption reopens the earliest affected stage and preserves earlier valid work.
- **The product owner** confirms each stage by default. Use `gex init --reviews 2` for stages 2 and 4 or `--reviews 1` for a final review. Every stage still receives independent review. Higher risk can require more checkpoints.

## What carries over to another request

| Information | Scope |
| --- | --- |
| [Personal preferences](skills/gex-init-personal-memory/SKILL.md) | Only the worker sees them. Stored in `~/.config/gex-echo-community/personal.json`. |
| [Project knowledge](skills/gex-init-project-memory/SKILL.md) | Both agents can check sourced facts and constraints in the project's `.gex/knowledge.json`. |
| Decisions | Only decisions explicitly selected by the owner carry over within a project. Their sources are traceable and reuse can be revoked. |
| [Review methods](gex_echo/evolution.py) | After a task closes, missed issues can inform new checks. Changes require retesting and separate approval, and can be rolled back. |

Both memory stores start empty. To initialize either, ask your client to read the linked skill and review the proposed content and destination before confirming. Existing tasks keep their original snapshots.

## Quick start

On Linux, use system Python 3.13 or 3.14. Run these commands from the repository root. The offline tests use simulated agents and approvals and need no model accounts.

```bash
/usr/bin/python3 -m venv .venv
.venv/bin/python -m pip install -r gex_echo/requirements.txt
.venv/bin/python -B -m unittest discover -s gex_echo/tests -t .
export PATH="$PWD/scripts:$PATH"
gex --help
```

Real tasks use Codex CLI as the worker and Claude Code as the reviewer by default. Install and sign in to both, then run `.venv/bin/python -B -m gex_echo.runtime` to check the clients. Interactive replay also requires Node.js, Chromium and Ego Browser.

In a separate project directory, prepare a UTF-8 request file and run the following commands.

```bash
gex init --name "Project name"
gex new "Request title" --file requirement.md
gex run
gex status
```

Review the current files and use `gex reply TASK_ID REVISION 'REPLY'` with the identifiers from the latest notice. Reply commands are in Chinese. Use `补充：…` to supply facts, `退回：…` to request changes or `更正G1：…` to correct a prior decision. Replace G1 with the earliest affected stage.

**通过 accepts the recommendation on screen.** At stage 1, accepting a recommendation to defer or stop will pause or end the entire task. Use `恢复：…` with the changed conditions to reopen a deferred request.

## Integrations and data

- Keep `.gex/` and the default output directory `deliveries/` out of your project's version control. Real tasks send selected context to model providers.
- The [Multica board](deploy/board.example.json) and terminal share workflow logic but keep separate task records. The board receives comments and attachments. Place its configuration in `~/.local/share/gex-echo-community/board/board.json` and adjust the [service files](deploy/) for your installation.
- The [MCP entry point](mcp/server.py) keeps separate project registration, memory and approval records. Before using it, run `.venv/bin/python -m pip install -r mcp/requirements.txt` from the repository root.

Verify real permissions and integrations in the target environment after prototype replay.

Licensed under [Apache 2.0](LICENSE). The adapted PRD skill retains its [license](gex_echo/skills/pm-prd/LICENSE) and [attribution](gex_echo/skills/pm-prd/NOTICE).
