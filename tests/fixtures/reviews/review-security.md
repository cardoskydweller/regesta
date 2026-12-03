Security review of the pantry work (branch `pantry`, head 5be20d7, worktree clean at the time).

Result: nothing above Low. Four Low findings and one note follow.

## Findings

**L1. A newline inside a shelf name reaches the audit log raw (open item 1).**
- Where: `server/audit.rs` `record()` (~:211-240): `Event::Rename { name }` keeps the text as written.
- How I checked: in my probe, the log accepted a name with an embedded newline and wrote a second line.
- Attack: a user renames a shelf to text that ends the line and starts a forged entry.
- Already clean: shelf ids (`id_ok` allows only hex).
- Least fix: have the server reject control characters in any name it stores.

**L2. The offline cache keeps showing a stale price after a sync fails.**
- Where: `ui/cache.rs:77` passes `on_error: () {}`.
- Attack: someone who can drop requests on the network path leaves the old price on screen as if it were saved.
- Mitigations: it needs that position on the path and an open session.
- Not tested: whether both client builds show the same state after a dropped write.
- Least fix: `on_error` reports "The change was not saved" on screen.

**L3. Export files are created world-readable on staging (open item 3).**
- Where: `umask 000` in `ops/stage2.sh` (diff 2210).
- Attack: another user on the host reads `export-*.csv`, which holds supplier names.
- Least fix: create exports with mode 0600.

**L4. The CLI's `--offline` help still claims a confirmation (a deferral marked "fix before merge").**
- Where: `server/cli/sync.rs`: "turning it on asks for a confirmation".
- The help is wrong because the CLI sends a token, and a token skips the confirmation step.
- Least fix: say "a token is never asked to confirm; switching it on in the app asks for one".

**Info. A scheme-less supplier link is opened relative to the app's own address (open item 2).**
- Where: `ui/links.rs` `open()`. A saved `supplier.example/menu` is read as a relative path.
- Harmless, since the link is only read.
- Least fix (optional): open the link only when the scheme is `https`.

## Checked and clean

- **Confirmation:**
  - `require_confirm` (`auth.rs:140-155`) is now a single check that the gate and the handler both call.
  - An expired session is refused, while a token still passes as before.
- **Routes:** the shelf routes require the staff role; the export routes require the manager role.
- **Names:** `shelf` accepts only `[a-z0-9-]` labels, so a path cannot be tampered with through it.
- **Report:** the count runs per shelf and skips a repeated SKU.

## Not checked

- Anything in a client build, including how names are drawn.
