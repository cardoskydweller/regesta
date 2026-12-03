# Task 3 re-review, fix round 1 (4be90d3..b5e8a17)

### Finding Verdicts

- **Important 1: the cached listing was the file's full size.** ADDRESSED, within its scope:
  `listing.rs:71-80` measures the listing, caps the entry at 32 KiB and stores the cut copy. Test `a 1 MiB listing is
  stored as 32 KiB`. But the cut copy breaks a listing that has a closing bracket after the cut: see New breakage 1.
- **Important 2: a failed fetch was cached.** ADDRESSED. `listing.rs:69` returns before the insert unless the fetch
  succeeded. Test `a failed fetch is not stored`.
- **Minor 1: one default in two places.** ADDRESSED, per the lead's call. `listing.rs:95` no longer holds a second default.
- **Minor 2: the entry count was never checked.** ADDRESSED. `listing.rs:93-97` refuses the 501st entry.

### New Breakage in the Fix Diff

**New Important 1: `listing.rs:75`: a listing cut at 32 KiB drops a row's unit column.** The cut keeps the `"qty"`
field but drops the `"unit"` field that follows it, so the reader shows bare numbers.
- Fix: cut at the last `}` before the limit.
- Test: a listing whose row straddles the limit keeps its `unit`.

### Verdict

**Fix round:** Findings remain open (one new Important).
