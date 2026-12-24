# regesta
<!-- tool: scope=any | when=while a plan runs through dispatched tasks: record each dispatch, result, review, fix, ruling and deferral as it happens, and query what is still open | run=regesta dispatch <task> --model <m> --worktree <path> --base <sha>; regesta dispatch <task> --round R --model <m> --worktree <path> --base <sha> (a fix round in its own worktree or from its own base: fix-prompt, gate and rereview-prompt read it); regesta dispatch-prompt <task> [--brief <file>] [--note <text>] [--agent-text] (--agent-text on the five prompt verbs prints the whole Agent prompt from <workspace>/dispatch-lines.md); regesta findings <task> --review <review.md> [--review <review.md>]... [--minor [<review>:]<n,...>] [--rulings <file|->]; regesta review <task> --handback <file|-> [--round <R>]; regesta agent <task> <role> <id> [--model <m>] (--model is required for reviewer, rereviewer and security); regesta security-prompt --threats <file> [--task <n>]; regesta fix-prompt <task|final> --findings <file> [--round <R>] [--fresh]; regesta rounds <task> [--max N] (writes a Workflow script that runs fix, gate and re-review rounds); regesta rounds final [--max N] [--findings <file>] [--report <file>] (the same rounds for the final fix wave; --report: the controller made and gated the round, so the script starts at its re-review); regesta done <task> --commit <sha>; regesta review <task> --verdict clean|fix ...; regesta complete <task> [--commits <a>..<b>]; regesta close [--against <ref>] [--apply] (finds each open task's commits on the target by patch id then subject, and prints or records its fix and complete lines); regesta status [--json]; regesta deferred --plans '<glob>' --open; regesta deferred --verdicts <review.md>... [--board|--apply] (reads the D<n>: closed|gone|may stay|open lines of final reviews); regesta gate <task|final> [--base <sha|root>]; regesta review-prompt <task|final> [--base <sha>]; regesta rereview-prompt <task> --fix-base <sha> (both freeze the reviewer's inputs in <prompt>-inputs/); regesta replay [--workspaces '<glob>']... [--against <regesta binary>] [--json] (reads every stored review and re-review with this build beside its record; read-only) -->

regesta is the progress record for a plan that subagents carry out, task by task. A controller calls one verb at each step of the plan. The tool keeps the record as plain files. A person can read the files with `cat`, and a tool can query them.

regesta was called ledger until 0.27.0.

## Why

A controller that runs a plan through many tasks needs a record of what happened. The record must survive a crash. A person must be able to read it. The last step of the plan must be able to query it. A line that someone types by hand into a progress file decays fast.

Under time pressure, people stop the rulings first, then the whole file. regesta helps only if it costs less to call a verb than to skip it. Thus the verbs are short, and the fields that matter (`--why`, `--cost`) are required.

regesta is one Rust binary. It has four direct dependencies: `serde`, `serde_json`, `toolcrates-sha256` and `toolmanifest`. It never starts a model and it never dispatches an agent. It writes files and prints the line that the controller must run next.

## Install

You need Rust 1.88 or later. regesta runs on macOS and Linux, and it needs `git` on the path.

    git clone https://github.com/cardoskydweller/regesta
    cd regesta
    ./install.sh                 # installs a copy to ~/.local/bin

Or install straight from the source:

    cargo install --git https://github.com/cardoskydweller/regesta --locked

Or download a binary and `SHA256SUMS` from the [Releases page](https://github.com/cardoskydweller/regesta/releases). The release workflow builds each binary from the public source. Check it before you run it:

    gh attestation verify regesta-<version>-<target> --repo cardoskydweller/regesta
    shasum -a 256 -c SHA256SUMS --ignore-missing

`./install.sh` installs a copy of the binary, never a link into the checkout. It bakes the short sha of the commit and its date into the binary. `regesta --version` shows them. A plain `cargo build` gives a binary that says `(unknown sha)`.

## A short tour

The files of a plan live in a workspace. By default the workspace is `.superpowers/sdd/<plan name>` under the root of the git repository. `init` makes it. `version` prints the version line.

    regesta init docs/plans/my-plan.md
    regesta dispatch 1 --model sonnet --worktree ../wt/t1 --base <sha>
    regesta done 1 --commit <sha> --tests "12 passed"
    regesta gate 1
    regesta review 1 --verdict fix --critical 0 --important 2 --minor 1
    regesta fix 1 --round 1 --addressed 2 --open 0 --commits <a>..<b>
    regesta complete 1
    regesta status

Every verb is listed here. A verb that gets wrong arguments prints its usage and exits with code 2. `regesta --help` lists all verbs.

**The record.**

- `init` starts the record of a plan.
- `dispatch` records that a task went to a model, a worktree and a base commit. `--round R` records a fix round that has its own worktree.
- `agent` records the agent that a launch returned. A review seat needs `--model`.
- `done`, `review`, `fix` and `complete` record the result of a task, its review, each fix round and the end of the task.
- `rule --why --cost` records a ruling of the controller. `defer` records an item that waits. `resolve` closes a deferral.
- `retract` hides one record by its time stamp. A record is never edited.
- `protocol` records the steps of a manual checklist for a device, and says which steps are stale.

**The questions.**

- `status` prints one row for each task. `rulings` and `deferred` print the rulings and the open deferrals. `deferred --plans '<glob>'` reads many plans.
- `gate` runs the checks that a controller repeats after each hand-back: the test result, the commit trailers, and the report lines. It prints one verdict line and records it.
- `replay` reads each stored review with this build, and puts its counts beside the recorded counts. It is read-only.

**The close.** At the end of a plan, some tasks can stay `in-review` or `dispatched` although their commits are on the main branch. This happens when the commits came in by cherry-pick from a rehearsal branch: their shas are not ancestors of the branch.

    regesta close --against main            # print the fix and complete lines
    regesta close --against main --apply    # record them

For each task that is not `complete`, `close` finds the commits of the task on the target. A commit counts when it is reachable from the target, when `git cherry` finds a patch-equal commit there, or when a commit there has the same subject (the output names each match by subject). The range is the dispatch base to the head that `complete` takes: the last passing gate, else the last fix round, else the done commit. A re-review round with no fix record gets a `fix` line. Its range comes from the frozen re-review prompt. Its counts come from the section `## Re-review <round>` of the re-review file, else from the whole file. A task with a commit that is not on the target stays open, and the output names the commit. A task with no commit in the record and with a review closes with `--no-commit`. A task with no review stays open. `close` exits with 1 when a task stays open.

**The verdicts.** The final review prompt asks for one line for each open deferral: `D<n>: closed|gone|may stay|open — <why> (<file:line>)`. `deferred --verdicts` reads these lines from the review files.

    regesta deferred --verdicts final-review-*.md            # print one resolve line for each closed, gone or may stay verdict
    regesta deferred --verdicts final-review-*.md --board    # print the may stay items for `board add --stdin`
    regesta deferred --verdicts final-review-*.md --apply    # record the resolves

`closed` and `gone` resolve the deferral. `may stay` resolves it as moved to the board, and `--board` prints the board item. `open` leaves it open. When two reviews give different verdicts for one deferral, the tool settles nothing for it, names both, and exits with 1. A line that starts with `D<n>:` and has no known verdict or no reason is named with its file and line.

**The prompts.** These verbs fill the templates of the superpowers `subagent-driven-development` skill from the workspace. They write files and print one dispatch line. They record nothing.

- `dispatch-prompt` writes the brief for an implementer.
- `review-prompt` and `rereview-prompt` write the briefs for a task review and a re-review. They freeze each file that the reviewer reads.
- `fix-prompt` writes the message for a fix round.
- `security-prompt` writes the brief for the security review of a branch.
- `findings` cuts the findings file for a fix round out of a review file.
- `--agent-text` on each prompt verb prints the whole Agent prompt, with the rule lines from `dispatch-lines.md` in the workspace.

**The rounds.** `rounds <task>` writes a Workflow script for Claude Code. The script runs the fix rounds of one task: fix, gate, re-review, and then the next fix. The controller runs the script once and wakes once, when it stops.

`rounds final` writes the same script for the final fix wave. The fixer uses `fix-prompt final` and `gate final`. The re-reviewer uses `rereview-prompt final`. Round 1 starts where the final review saw the branch. Each later round starts at the head of the last recorded round.

    regesta findings final --review <final review> --review <security review>
    regesta rounds final --note "<a ruling for the fixer>"
    regesta rounds final --report <your report>     # you made and gated this round yourself

When a fixer needs a ruling, the script stops. Run `rounds final` again, and give the ruling to the script as `args: {"ruling": "<the ruling>"}`.

## The workspace

These file names and formats are stable. A workspace that an older version wrote reads the same under each newer version.

- `progress.jsonl` holds one JSON record on each line. The tool only appends to it.
- `progress.md` is the readable view. The tool writes it again after each record.
- `task-<N>-*.md` are the briefs, prompts, reports, reviews and findings of task N.
- `gate.json` holds the checks that `gate` runs. `standing-rules.md` holds the rules for each prompt. `dispatch-lines.md` holds the Agent lines.

A verb finds its workspace in this order: `--plan <plan-file>`, the `REGESTA_PLAN` variable, and then the one workspace under `--dir`.

## Extending

The tool grows by cases. Each case below is handled today. Add a case beside its code. Do not work around the tool.

- **The record.** `src/main.rs` holds the verbs that write the record. `src/events.rs` reads and appends records and checks each against its schema. `src/render.rs` prints the status table and `progress.md`. A line that a crash cut is skipped and named on stderr. The next write adds the missing newline. Not built: a `--json` mode for `rulings` and `deferred`.
- **The gate.** `src/gate.rs` parses the output of `cargo test`, reads the commit trailers, and checks the suites that a brief names. Add a check or a format there.
- **The prompts.** `src/dispatch.rs`, `src/review.rs` and `src/security.rs` fill the templates. `src/freeze.rs` copies the inputs of a reviewer and writes their sums. `src/agent_text.rs` builds the Agent prompt. Not built: a verb that dispatches an agent.
- **The findings.** `src/findings.rs` reads the counts and the findings out of a review file in the shapes that reviewers use: bullets, numbered items, bold labels, and headings. Add a shape there, with a test file in `tests/fixtures/reviews`.
- **The rounds.** `src/rounds.rs` writes the Workflow script. The routing between rounds comes from the record only. `rounds final` handles four cases. The gate can fail on a file that the review does not name: the fixer repairs it before the re-review. The controller can make a round: `--report` starts the script at its re-review, and the tool copies the report into the workspace. The controller can give a ruling in the middle of a round: `args.ruling`. The previous round can have no fix record: the tool refuses. Not built: a final wave across more than one repository, and a flag to choose the repository. The wave works in the worktree of the plan's last dispatch, as `fix-prompt final --base` does. If the plan has tasks in other repositories, the tool names them on stdout and in the script's description. The controller fixes those by hand. The script puts the base into command lines that its agents run. So the tool resolves each base to a full commit sha of that worktree. A base comes from the flag, a fix record or a gate record. The tool refuses text that is not a commit. Not built: a separate note for the re-reviewer. Each `--note` goes to the fixer and to the re-reviewer.
- **The replay.** `src/replay.rs` reads each stored review in a scratch workspace. A build from before 0.28.0 is still a valid `--against` binary.
- **The close.** `src/close.rs` finds each task's commits on the target with `git cherry` and the subject. It takes the base from the dispatch record, and a missing fix round's range from the frozen re-review prompt. It runs `fix` and `complete` through the same code as the verbs. Not built: a match of a commit by its message trailer or by a squash of several commits into one. Not built: the same section reading in `review --handback --round`.
- **The verdicts.** `src/verdicts.rs` reads the `D<n>:` lines. Add a verdict word there. Not built: a line that gives several deferral numbers (`D1, D2: closed — …`), and a feed for a board verb other than `board add --stdin`.
- **Workspaces across worktrees.** When a verb finds no record of a task, the error names the workspace in another worktree of the repository that has it.

## Tests

    cargo test --locked

The tests run the built binary against temporary git repositories and workspaces. The review files in `tests/fixtures/reviews` are synthetic. `tests/fixtures/sdd` holds copies of the superpowers templates (see Licence).

## Licence

MIT or Apache-2.0, at your choice. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).

### Third-party

`tests/fixtures/sdd` and `tests/fixtures/requesting-code-review` hold copies of files from the superpowers plugin. The plugin is MIT-licensed, and its licence text is in `tests/fixtures/LICENSE-superpowers`. These files are test data. The binary does not include them.
