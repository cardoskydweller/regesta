# Changelog

What changed in each version, and why.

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
