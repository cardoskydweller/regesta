# Task 5 re-review, fix round 1 (7d03e1a..e19b3d0)

### Finding Verdicts

- **I1. Nothing proved the sync after an edit, and the README walkthrough never ran it.**
  - README half: ADDRESSED. The walkthrough names the command each step runs (`README.md:52`).
  - Code half, as the lead ruled: ADDRESSED. The notifier is right; the scanner gains a defect (N1).
- **M1. A long item name was cut without an error.** ADDRESSED. `store.rs:88` answers with a refusal. The new test sends 6 KB.
- **M2. The `.csv` header was missing.** ADDRESSED. The new test `a csv export starts with its header row`.
- **M4. A stop racing a new peer.** ADDRESSED. `sync.rs` checks the flag after `accept`, too.
  - The accepted socket is closed at once when the flag is set.

### New Breakage in the Fix Diff

- **N1 (Important): a platform with coarse timestamps hides the change from the scanner.**
  - The cause: `scan.rs` now compares modification times, and a file saved twice in one tick has one time.
  - The test cannot show this: it sleeps 1.1 seconds between the saves.
  - Fix: compare the length as well as the time.
- **Note:** the scan interval is 750 ms; the brief does not name one.

### Verdict

**Fix round:** Findings remain open (N1).
