# Security review findings: the importer work (`import`, `9f20ac4..c31e7d8`)

A review that changed nothing, covering the branch diff and the threat model in the brief. All probes were run in the worktree.

Counts: **High 1 · Medium 2 · Low 3 · Info 1**, plus one item outside this diff.

---

## H1 (High): a zip bomb expands to its real size, whatever size its listing gives

**Where:** `src/unpack.rs:61-84` (`unpack`: it believes the listed length and only tests that it is above 0).

**Input:** a small archive whose entries claim a tiny size and expand to a huge one.

**What happens:** the "limit by listed size" path holds only while the listing is honest. The unpacker writes until the
stream ends, with no running total:

| Archive | Bytes | Disk written | Time |
|---|---|---|---|
| nested archive, 12 levels | 48,310 | 22 MB → **3,840 MB** | 11 s |
| the same, flat (control) | 48,290 | 20–31 MB | 0.9 s |

**Smallest fix:** keep a running total of bytes written, and stop at the cap.

## M1 (Medium): every entry of an archive is held in memory, with no cap

**Where:** `src/unpack.rs:90-92`. The entry list is built in full before the first entry is written.

**Input:** an archive of very many empty entries.

**Smallest fix:** stop at 5,000 entries.

## M2 (Medium): the unpack has no time limit

**Where:** `src/unpack.rs:101`. A stuck unpack cannot be interrupted, so the 20-second bound runs on until it ends.

**Smallest fix:** run the unpack in a thread and give up on it at the bound.

## L1 (Low): an error shows the home folder

**Where:** `src/main.rs:33`.

**Smallest fix:** show the path relative to the working folder.

## L2 (Low): the scratch file is group-writable

**Where:** `src/unpack.rs:120`.

**Smallest fix:** create it with mode 0600.

## L3 (Low): the user agent names the host

**Where:** `src/fetch.rs:9`.

**Smallest fix:** drop the host name.

## I1 (Info): the redirect limit is 5

**Where:** `src/fetch.rs:22`. The limit is the library's default, and no change is needed.

## Checked and sound

- **The URL scheme:** only `https` is fetched.
- **The size cap:** the body is cut at 8 MiB.
