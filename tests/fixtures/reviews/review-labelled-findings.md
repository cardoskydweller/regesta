#### Important (Should Fix)

- **I1. Step 4 of the README walkthrough claims to cover an edit followed by a sync, but nothing in it syncs.** The walkthrough in
  `README.md:52-60` empties the shelf before each check. Fix: add a step that edits an item and waits.

#### The reviewer's Minors, ruled into this round by the controller (each is a Global Constraints clause)

- **M1. A very long item name is cut at 4 KB without an error.** `store.rs:88` stops reading; refuse it with a message
  instead.
- **M2. The `.csv` export has no header row.** `export.rs:22` writes data lines only, so a spreadsheet takes the first
  item as column names.
- **M4. A stop request can lose to a peer that connects at the same moment.** `sync.rs:131` checks the flag once, before `accept`.
