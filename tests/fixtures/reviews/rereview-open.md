# Task 4 re-review, fix round 1 (e4a7c20..2c6f9d1)

### Finding Verdicts

- **Important 1: a read has no deadline** — NOT ADDRESSED (partly fixed). Fixed: the intake now sets a deadline on the
  first read, so a peer that never sends a byte is dropped after 4 seconds. The new tests `intake_test.rs:96-110`
  pin both cases. Still open: the ruling says "every read", and the manifest read after the preamble has none:
  - `intake.rs:55` `read_to_end` runs on the same stream with no deadline set.
  - A peer that sends the preamble and then stops holds the worker for good.
  Ways to close it (for the controller to choose):
  - (a) Set the deadline once, on the stream, before the first read.
  - (b) Set it before each read, with the time that is left.
- **Important 2: the name check ran after the lookup** — ADDRESSED. `intake.rs:31` checks the parts first, and the test
  `a dotted part is refused` fails when the check is removed.

### New Breakage in the Fix Diff

- **New Important: on a 32-bit host, a `count` over 4294967295 wraps.** `intake.rs:64` casts the header value with
  `as usize`, so 4294967297 reads as 1:
  - the manifest is then cut after one entry;
  - the next manifest on the stream starts in the middle of the first.

  Fix: parse with `usize::try_from` and refuse the manifest when it fails.
- **Minor: a stale comment.** `intake.rs:28` still says "no deadline".

### Out-of-Scope Observations

- None.

### Checks run

- `cargo test`: 31 passed.

### Verdict

**Fix round:** Findings remain open.
- Important 1: the manifest read has no deadline.
- New Important: a `count` over 4294967295 wraps on a 32-bit host.
