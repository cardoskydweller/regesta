# Task 6 re-review, fix round 2 (6a21f0c..b83e9d7)

### Finding Verdicts

- **The cancel race (a queued completion runs after the list is cleared: a crash on the main thread).** ADDRESSED as far as
  the crash goes, yet one path brings I3 back (below).
  - **The implementer is right here; the suggestion I made in round 1 did not fit.** In the library's source, `abort()` checks
    the list only when it posts, and the posted function only reads the field at run time.
  - **Why posting the removal is safe:** `queue.rs:204-209` calls `abort()`, then posts the removal to the same queue, so
    any completion already queued runs first.
  - **Test:** `queue_test.rs` `a cancel tap followed at once by completion runs without a throw`. The report shows it
    failing with the crash, and failing again when the removal is made immediate.
- **The `Jobs` test double matches the real queue wherever these tests look:**
  - `abort()` posts only when the job was active.
  - When the completion fires it looks the list up afresh, and a null list throws.

### New Breakage in the Fix Diff

**Important, `queue.rs:204-209` with `:517-521`: a retry on a host that handles its own events leaves a running job's
button reading "Retry".**

- **What happens:**
  1. The old order removed the entry first and then called `abort()`; the list was empty by then, so no completion was posted.
  2. The new order calls `abort()` with our callback still registered, so a completion, C, gets posted.
  3. C runs after the retry has started the same job, and calls `caption(false)`: "Retry" while the job runs.
- **Fix:** have the callback caption by the job's state:
  `fn on_done(j: &Job) { caption(j.is_active()) }`. Keep the posted removal.
- **Test:** the retry case above asserts "Cancel" after the idle.

### Verdict

**Fix round:** Findings remain open. The crash is fixed, but the fix brings back the stale caption on the retry path.
