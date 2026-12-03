### Issues

#### Critical (Must Fix)

None.

#### Important (Should Fix)

- **I1. Step 4 of the README walkthrough claims to cover an edit followed by a sync, but nothing in it syncs.** The walkthrough in
  `README.md:52-60` empties the shelf before each check. Fix: add a step that edits an item and waits.

#### Minor (Nice to Have)

- **M1. A very long item name is cut at 4 KB without an error.** `store.rs:88` stops reading; refuse it with a message
  instead.
- **M2. The `.csv` export has no header row.** `export.rs:22` writes data lines only, so a spreadsheet takes the first
  item as column names.
- **M3. Warnings in the test output:** `warning: unused variable` at `store_test.rs:9`.
- **M4. A stop request can lose to a peer that connects at the same moment.** `sync.rs:131` checks the flag once, before `accept`.
- **M5. Two copies of the empty-shelf message.** `cli.rs:6` and `cli.rs:29` hold the same text.
- **M6. Out of this task's scope, but near it:** `main.rs:18` still reads the old config name.

### Verdict on the implementer's own points

- **Decision: the exporter writes to a temp file first.** Agreed. A half-written export is worse than none.
- **Untested: the Windows path separator.** The code is right by reading.

### Checks run

- `cargo test`: 27 passed.
