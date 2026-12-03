# Task 3 re-review, fix round 2 (b5e8a17..d09f3c4)

### Finding Verdicts

- **Resizing a thumbnail squashed it into a square.** ADDRESSED. `thumb.js:62-64` now uses one factor for both
  sides. The thumbnail keeps the picture's shape and never exceeds the original size.
  - Wide and tall pictures keep their ratio, so nothing changes there.
  - The new test checks that 300x150 in a 64x64 box gives a 128x64 thumbnail.
  - The test fails when the code is broken: replacing `Math.max(` with `Math.min(` printed `RED: exit 1`.
- **The separator characters were invisible.** ADDRESSED. `thumb.js:71` is now written as escapes.

### New Breakage in the Fix Diff

None Critical or Important.
- Minor, `thumb.js:62-64`: for a very long picture the factor leaves the long side long. A 100000x50 picture in the 64x64
  box asks the decoder for a 100000-wide thumbnail, and the decoder refuses a side above 65,535 px.
- Minor, test: the wide case asserts the size but not the `resize` arguments.
- Two commits carry the fix: 3ab71de has the code, d09f3c4 has its test.

### Verdict

**Fix round:** All findings addressed, no new Critical/Important breakage.
