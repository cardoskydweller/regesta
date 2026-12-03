# Task 4 re-review, fix round 2 (2c6f9d1..91ab30e)

### Finding Verdicts

- **1. The manifest read had no deadline** — ADDRESSED.
  - `intake.rs:58` sets the deadline on the stream before the first read, and every read after it shares it.
  - The test `a peer that stops after the preamble is dropped` waits 4 seconds and finds the stream closed.
  - Probe: removing the call went RED in two tests (`rr2.log.1`).
- **2. A `count` of 4294967297 wrapped to 1 on a 32-bit host** — ADDRESSED.
  - `intake.rs:64` uses `usize::try_from` and refuses the manifest. The test builds the header with 4294967297.
- **3. No test pins the refusal text** — NOT ADDRESSED (Minor).
  - The new test checks the status only, so a change of the message passes it.
  - Adding `assert!(msg.contains("too many"))` is one line.

### New Breakage in the Fix Diff

None.

### Verdict

**Fix round:** One Minor remains open.
