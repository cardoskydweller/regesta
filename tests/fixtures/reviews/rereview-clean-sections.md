# Task 5 re-review, fix round 2 (e19b3d0..2f84a6c)

### Finding Verdicts

- **N1. The scanner did not tell the indexer about a changed file.** ADDRESSED.
  - The fix: `scan.rs` compares the length as well as the time.
  - The test separates the two versions: `rerun-b.txt`, from e19b3d0, shows it.

### The metadata call: a platform step, or a stand-in for one?

It is the platform's own answer for that file. What it cannot give is a finer clock.

- **A file saved once:** the time changes, and the length may not.
- **A file saved twice in one tick:** only the length can tell the saves apart.
  1. The first save sets length A.
  2. The second save sets length B, with the same time.
- **What it skips:**
  - the platform's change notifications;
  - the directory cache.
  None of these settles whether the indexer is told.

### New Breakage in the Fix Diff

None.

### Verdict

**Fix round:** All findings addressed.
