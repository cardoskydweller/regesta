## Final whole-branch review: the pantry work (plan `pantry`, 8d5e1c3..a07b9f2, 17 commits)

I read the range in passes: the store first, then the command line, the docs and the tests.

### Strengths

- Expiry is decided in one place. One `expired` (`store.rs:40-52`) now serves both the listing and the sweep.
- The stock report counts what it should: `count(DISTINCT sku)`, limited to one shelf.
- The CLI builds each output line in one place: fixed choices are enums, and every printed name goes through `clean`.

### Issues

#### Critical

None.

#### Important

**I1. A refusal's marker lands in the wrong column when the line is indented with tabs.**

- `Config.parse` expands tabs before it counts columns (`config.rs:77-80`).
- But `show_refusal` places the marker on the raw line (`report.rs:301`).
- A config indented with tabs is common. The marker then lands left of the fault by up to seven columns per tab.
- The test (`report_test.rs:215`) uses a line with no tabs, so it would miss this.
- Fix: expand tabs in `show_refusal` with the same function.

#### Minor

- **M1. New `.unwrap()` on map lookups:** `report.rs:300` (`labels.get(kind).unwrap()`) and `tiles.rs:49`.
- **M2. The sync and export commands discard the server's answer** and print the re-read listing instead (`cli.rs:88`).
- **M3. Sweeping claims in the docs:**
  - `docs/tour.md`: "Every refusal names its line and the report shows it."
  - The same paragraph says exports are sorted "in every locale".
- **M4. `docs/pantry.md:12` omits the batch cap.** It names a cap but never its value.
- **M5. `README.md`, step 9:** it assumes offline mode is on, but step 2 turns it off.
- **M6. The board entry from c88a1d4 describes the 9 stale rows as older than the pantry work.** That holds.

### Security items still open at the end of the branch

Each item below has a note on where its fix belongs.

- **L1 (item 19):** open at a07b9f2. Notes:
  - Both spots L1 names sit in `fetch.rs` (`name()` and `label()`).
  - The refusal there should be a `Name` error that carries the field.
- **L2:** `cache.rs:139` still has `on_error: () {}`.
- **L3 (item 20):** open (`export.rs:339`).

### Rulings, checked against the code

1. kept: no migration is touched, and nothing is pushed.
2. kept: `main.rs:301-309` `check_flags`.
3. superseded by 4.
