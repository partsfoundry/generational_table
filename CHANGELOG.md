# Changelog

Dates are UTC. One line per release, what changed and why, so a reader of the diff has the
sentence beside it.

## 0.1.0 (2026-11-30)

- First version. A fixed-capacity table that needs no allocator, names each entry with a typed `u64`,
  and retires a slot rather than wrap its generation. Kani harnesses prove its safety
  claims, and each carries a patch that makes it fail.

## BUGS

- The template's lag check guards the CI pin, not this file; a change that matters to a user of
  the crate belongs in a release line here.
