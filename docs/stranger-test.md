# The stranger cadence

The release's whole claim is that a stranger, given this repository and nothing else, can build
the crate and run its proofs from the README alone. An agent with no prior knowledge of the project runs that check on a
cadence, and the weekly `stranger cadence` job fails when the
last run is past 28 days.

What a run is:

1. Start from nothing: a fresh agent with no memory, instructions or other context about the project,
   on a clean stock Ubuntu host, cloning the repository from GitHub. It reads only what a stranger
   finds: this repository, the pages it links to, its public issues, crates.io and docs.rs.
2. Follow the README and nothing else: build, test, and run the proofs.
   The README must name the build and test commands (with any feature a test target needs), the
   bare-metal build with `rustup target add`, the Kani install before the first `cargo kani`, how
   long the proofs take and how to run one harness, what a passing run prints that looks alarming,
   how to run and revert one falsification patch, and how to check the minimum Rust version.
   Each one it lacks is a finding.
3. Note every place the README lied, omitted, or assumed. Those are findings against the README,
   not against the stranger.
4. Commit the agent's report unchanged as `docs/stranger-test-runs/YYYY-MM-DD.md`, record its date
   on the line below, and add a paragraph after that line that begins `Result of that run:`, states
   the outcome in a sentence and links the report. Each finding becomes an issue only when it
   gives a wrong result, is a security matter or blocks other work, and otherwise goes on the
   repository's cleanup issue, the one open issue titled `Cleanup: small findings` (open it if
   there is none). Report a vulnerability privately, as `SECURITY.md` says, never in a public
   issue; when the report describes one, record the date now, and commit and link the report only
   after a release carries the fix, or after the default branch does when the crate has no release.
   Link each public issue from that paragraph. The report sits in its own folder because
   the prose gates read `docs/*.md` only, and the vocabulary, spelling, service-model and link
   checks of `check / standalone` skip a report of that name there; a report kept unchanged is not
   written to pass them.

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
  `a_removed_key_never_resolves_again` patch, then `cargo kani --harness
  verification::a_removed_key_never_resolves_again --exact`, ends with `0 successfully verified
  harnesses, 1 failures, 1 total.` and identifies the failed assertion, `new_key != key`.
  `git checkout -- src` leaves the tree clean.
- At Rust 1.85, the stated minimum, `cargo test` passes as well.

The run found one gap in the README. It said `cargo test` runs one test that must fail to compile,
and there are two: a key from a table of another entry type, and a table of `N` 0. The README now
says two.

Result: pass.
