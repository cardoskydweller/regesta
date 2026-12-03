### Finding Verdicts

- **Important 1: the shelf view re-read the file on every redraw.** ADDRESSED.
  - The view now reads `snap.items` (`view.rs:88, 94`). That value changes only when a save lands.
  - The test is `view_test.rs:140-152`. The ruling's failing run is shown: the mutation that restores the per-redraw read fails it.
  - **Other callers:** `view.rs:130`, `list.rs:61, 70, 205` read the saved snapshot too.
- **Minor 1: the docs said nothing else touches the network.** ADDRESSED. `ops.md:97` now lists the update check.
- **Minor 2: a weakened assertion in the import test.** ADDRESSED. `import_test.rs:75` checks the id again.
- **Minor 3: no capture showed the empty state.** NOT ADDRESSED, for the narrow terminal.
  - **Done:** the wide captures show both empty states with their hints.
  - **Not done:** `empty-narrow.txt` is byte-identical to `empty-wide.txt`.
  - Needed: capture at 40 columns and look at it.

### New Breakage in the Fix Diff

- **Minor (test gap):** the new test still passes when the view reads the live file.
  - Today's code is right, because a save is the only thing that touches the file.
  - A test that edits the file by hand and expects the old rows would cover the read too, not only the save.
- **Note:** Enter saves twice. It is the same data, so nothing changes.
