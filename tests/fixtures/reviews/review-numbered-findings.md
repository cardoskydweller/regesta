#### Important (Should Fix)

1. **`store.rs:31-47` — an item key with `..` writes outside the pantry folder.** The key is joined to the root before
   it is checked, so `put ../shared/stock.txt` replaces a file one level up. Fix: reject a key that has a `..` part,
   then join it.
2. **`sync.rs:66` — a silent peer blocks the only sync thread.** The read has no limit, so one idle connection stops
   every other sync. Fix: set a read limit of 4 seconds and report a timeout when it ends.
