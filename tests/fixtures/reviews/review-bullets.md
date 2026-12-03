### Issues

#### Critical (Must Fix)

None.

#### Important (Should Fix)

1. **`export.rs:20-31` — a row buffer is never released.** The vector grows with every exported shelf, so a long run
   keeps all of them in memory. Fix: write each shelf out as it is built and drop its rows.

#### Minor (Nice to Have)

- `export_test.rs:38` `a sold-out item is skipped`: the assertion checks the row count, which is also 0 for an empty
  shelf. Check that the item name is absent.
- `export.rs:9`: the doc comment says "sorted", but rows keep the order they were added in.
- `export_test.rs:67`: the test checks two behaviours. Split it.
- `export.rs:57` `rows[i].unwrap()`-style access: use `get`, so a short list does not panic.
- The reported warning "dead code" comes from `export_test.rs:3`.

### Assessment

**Task quality:** Needs fixes
