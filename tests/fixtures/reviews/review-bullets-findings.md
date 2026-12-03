#### Important (Should Fix)

1. **`export.rs:20-31` — a row buffer is never released.** The vector grows with every exported shelf, so a long run
   keeps all of them in memory. Fix: write each shelf out as it is built and drop its rows.

#### The reviewer's Minors, ruled into this round by the controller (each is a Global Constraints clause)

- `export_test.rs:38` `a sold-out item is skipped`: the assertion checks the row count, which is also 0 for an empty
  shelf. Check that the item name is absent.
- `export_test.rs:67`: the test checks two behaviours. Split it.
- `export.rs:57` `rows[i].unwrap()`-style access: use `get`, so a short list does not panic.
