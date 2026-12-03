#### Important (Should Fix)

1. **`store.rs:31-47` — an item key with `..` writes outside the pantry folder.** The key is joined to the root before
   it is checked, so `put ../shared/stock.txt` replaces a file one level up. Fix: reject a key that has a `..` part,
   then join it.
2. **`sync.rs:66` — a silent peer blocks the only sync thread.** The read has no limit, so one idle connection stops
   every other sync. Fix: set a read limit of 4 seconds and report a timeout when it ends.

#### The reviewer's Minors, ruled into this round by the controller (each is a Global Constraints clause)

1. **`store.rs:14` — the default shelf size is a bare `24` in two places.** Name it once.
2. **`README.md:41` — the example command uses a flag that was renamed.**
3. **`sync_test.rs:73` — the test waits a fixed 300 ms instead of waiting for the lock file.**
4. **`store.rs:118` — `expect()` on the shelf-name parse.** The name is checked earlier, so it should not fail now.
5. **`sync_test.rs:16` — a helper that is used once.** Inline it.
