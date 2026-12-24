# Changelog

What changed in each version, and why.

## 0.30.0 — 2026-12-24

- New verb `close [--against <ref>] [--apply]`. At the end of a plan, the commits of some tasks can be on the main branch by cherry-pick, so no sha of the task is an ancestor of the branch. Those tasks stayed `in-review` or `dispatched`, and the controller typed each `complete` and `fix` line by hand. `close` finds the commits of each task that is not `complete` on the target: reachable, patch-equal (`git cherry`), or the same subject (named in the output). It prints the lines, and `--apply` records them.
- The range of a `complete` line is the dispatch base to the head that `complete` takes: the last passing gate, else the last fix round, else the done commit. A re-review round with no fix record gets a `fix` line with the range of its frozen re-review prompt and the counts of its own `## Re-review <round>` section.
- A task with a commit that is not on the target stays open, and the output names the commit. A task with no commit in the record and with a review closes with `--no-commit`. `close` exits with 1 when a task stays open.
- New flags `deferred --verdicts <review>... [--board | --apply]`. A review file gives one line for each open deferral: `D<n>: closed|gone|may stay|open — <why> (<file:line>)`. `closed` and `gone` print `resolve` lines. `may stay` prints a `resolve` line that says it moved to the board, and `--board` prints the item for `board add --stdin`. `--apply` records the resolves. Two reviews that disagree on one deferral settle nothing for it, and the tool exits with 1.
- `review-prompt final` asks for these lines in its "Open deferrals" section. Before, it asked for `fix before merge` or `may stay` in prose. `fix before merge` is still read as `open`.

## 0.29.0 — 2026-12-20

- `rounds final` writes a Workflow script for the final fix wave. The script runs the same loop as `rounds <task>`: a fixer, the gate, a re-review, and then the next fix. It stops at a clean re-review or at the cap. Before, `rounds` refused `final`, and the controller ran each round of the final wave by hand.
- The fixer runs `fix-prompt final --round R --base <sha>` and `gate final --base <sha> --head <sha> --repo <worktree>`. The re-reviewer runs `rereview-prompt final` and records the round with `review final --handback <file> --round R --commits <a>..<b>`.
- Round 1 starts at the head of the last gate that passed for a task of the plan. Each later round starts at the head of the last recorded final fix round. If the previous round has no fix record, `rounds final` stops and names the command that records it.
- When the gate fails, the fixer repairs the failure, also in a file that the review does not name, before the re-review.
- `--report <file>` tells the script that the controller made round R and gated it. The script starts at the re-review of that round. The tool copies the report into the workspace as `task-final-fix-<R>-report.md`.
- When a fixer needs a ruling, the script stops. Run `rounds final` again and run its script with `args: {"ruling": "<the ruling>"}`. The next fixer and the re-reviewer of the round get the ruling.
- The script fixes and gates one repository: the one of the plan's last dispatch, as the hand rounds did. When the plan has tasks in other repositories, `rounds final` names them on stdout and in the script's description. The controller sees what the wave leaves out. Fix and gate those by hand with `fix-prompt final` and `gate final --repo`.
- `rounds final` resolves the base to a full commit sha of the wave's worktree. The base comes from `--base`, a fix record or a gate record. The tool refuses text that is not a commit, because the script puts the base into command lines that its agents run.
- `findings final` now names `rounds final` on its `next:` line, and `fix-prompt final` on its `or by hand:` line.

## 0.28.1 — 2026-12-14

- `findings --minor` and `findings --list` read a Minor item that starts with a bold lead (`**M1. …**`) as one item. The bullets under the lead are part of that item. Before, each bullet was a separate item, so `--minor 1` took the first bullet only and lost the fix line. The Minor count already read the items this way.

## 0.28.0 — 2026-12-02

**Renamed: ledger is now regesta.** The old name is also the name of a well-known tool for money books. A regesta is a dated register of documents, which is what the tool keeps.

- The crate and the binary are `regesta`. The usage text, the error prefix and `--version` start with `regesta`.
- The environment variables have new names: `REGESTA_PLAN`, `REGESTA_GOPOLA`, `REGESTA_SDD_TEMPLATES` and `REGESTA_NOW`. The build uses `REGESTA_BUILD_SHA` and `REGESTA_BUILD_DATE`. The old names are not read.
- Each command that the tool prints, or writes into a prompt or a Workflow script, names `regesta`.
- The workspace files do not change. A workspace that ledger 0.27.0 wrote reads the same under regesta. `replay --against` accepts a ledger build, so you can check this on your own workspaces.
- The label of the `security-prompt` dispatch line no longer ends in a ruling number in parentheses. It is now `Security review`, `Security review of Task 3` and `Security review, round 2`. Nothing parses the label, so a script that matched it must match the new text.
- The source is public under MIT or Apache-2.0. The tests use synthetic review files that were written from scratch.
- The README's Rust floor is 1.88, which is when let chains became stable, and `Cargo.toml` says so with `rust-version`.

Versions up to 0.27.0 were released as ledger.
