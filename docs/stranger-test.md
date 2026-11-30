# The stranger cadence

The release's whole claim is that a stranger, given this repository and nothing else, can build
the crate and run its proofs from the README alone. A real agent runs that check on a
cadence, and the weekly `stranger cadence` job fails when the
last run is past 28 days.

What a run is:

1. Clone the repository fresh.
2. Follow the README and nothing else: build, test, and run the proofs.
3. Note every place the README lied, omitted, or assumed. Those are findings against the README,
   not against the stranger.
4. Record the date on the line below.

Last run: 2026-11-30

## What the last run did

A fresh clone of `main` at the commit of tag `v0.1.0-pre.7`, and the README, on a machine that
already had Rust and Kani 0.68.0. It followed the "Building and proving" section command by
command.

- `cargo build` and `cargo test` pass: 58 unit tests and 29 documentation tests, the README's
  example among them. Two of the documentation tests must fail to compile, and do.
- `cargo kani` ends with `Complete - 13 successfully verified harnesses, 0 failures, 13 total.`
  after about two and a half minutes, with the compiler warnings, the unsupported constructs and
  the `UNREACHABLE` checks the README says to expect.
- The README's three falsification commands do what it says. `git apply` of the
  `a_removed_name_never_resolves_again` patch, then `cargo kani --harness
  verification::a_removed_name_never_resolves_again --exact`, ends with `0 successfully verified
  harnesses, 1 failures, 1 total.` and names the failed assertion, `new_name != name`.
  `git checkout -- src` leaves the tree clean.
- At Rust 1.85, the stated minimum, `cargo test` passes as well.

The run found one gap in the README. It said `cargo test` runs one test that must fail to compile,
and there are two: a name from a table of another entry type, and a table of `N` 0. The README now
says two.

Result: pass.
