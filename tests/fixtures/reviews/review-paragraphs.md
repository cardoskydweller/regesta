### Issues

#### Critical (Must Fix)

None.

#### Important (Should Fix)

**I1. `reader.rs:120-131`: an import file of 1 MiB or less can make the reader allocate without a bound.**

- **What the brief assumed:** "a record holds at most 32 fields, so the row stays small".
- **What the reader does:** it collects every field before it counts them. A line with 150,000 fields fills the row first.
- **Fix:** count the fields while collecting, and refuse the record at the 33rd field.
- **Test:** a record with 33 fields is refused, and one with 32 is read.

**I2. `tail.rs:44-70`: the tail follower keeps running after its handle is dropped.**

- Nothing in `Follower` stops the thread when the handle goes away.
- So a program that opens and closes followers leaks one thread for each.
- **Fix:** join the thread in `Drop`.

#### Minor (Nice to Have)

- **m1. `reader.rs:12,20`:** two names for one limit.
- **m2. `reader.rs:88`:** a refusal gives the byte offset but not the line.
- **m3. `tail_test.rs:210-226`:** the test assumes lines arrive in write order.
- **m4. `tail.rs:101` with `tail_test.rs:120`:** the poll gap is 30 s in the code and 1 s in the test.
- **m5. `tail_test.rs:150`:** the scratch folder is removed only when the test passes.
- **Implementer's concern 3** (a follower kept through a log rotation) is correct, and needs no change.
- **Implementer's concern 4** (tests that depend on timing) is folded into m3.

### Assessment

**Task quality:** Needs fixes
