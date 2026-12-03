# Task 2 re-review, fix round 1 (c7710ab..58e2d13)

### Finding Verdicts

1. **A toast can be hidden by the window:** ADDRESSED.
   - `toast.css:9`: `.toast{position:fixed;z-index:900000}`.
   - Test: `toast_test.js`, "a toast stays above the window's own layers".
   - In the report, `mutations.log` shows the z-index mutation going RED.
2. **The first toast on a screen is not read aloud:** ADDRESSED, in the way the controller picked.
   - The status region is added when the screen opens.
   - Tests:
     - Only one region exists.
     - It is emptied before the text is set.
3. **A toast that is too tall for the screen hides its dismiss button:** ADDRESSED.
   - `toast.css:9`: `max-height:calc(100dvh - 12px)`.

### Out-of-Scope Observations

None.

### Verdict

**Fix round:** All findings addressed, no new Critical/Important breakage.
