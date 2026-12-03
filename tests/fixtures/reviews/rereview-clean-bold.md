# Task 6 re-review, fix round 3 (a41c09e..e7d2b58)

### Finding Verdicts

- **A reload left a finished download's row reading "Resume".** ADDRESSED.
  - **The fix:** `rows.rs` `on_done` now calls `caption(d.is_active())`.
  - **Test:** `rows_test.rs` `a finished download's row still offers open after a reload`.
    - It asserts the row was drawn again, is finished, and the caption reads "Open file".
    - The report has it failing before the fix and failing again with the `caption(true)` mutation.
- **I2 still holds: a cancelled download offers Retry.** ADDRESSED.
  - A cancel arrives with the download no longer active, so `caption(false)` gives "Retry".
  - The test `a cancelled download offers retry` has not changed, and the report shows it passing.

### New Breakage in the Fix Diff

None.

### Verdict

**Fix round:** All findings addressed, no new Critical/Important breakage.
