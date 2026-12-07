# Changelog

Dates are UTC. One line per release, what changed and why, so a reader of the diff has the
sentence beside it.

## 0.2.0 (2026-12-07)

- Breaking: the handle is a key, as in slotmap and the standard library, and no longer a name. The crate
  called it a name beside its own `contains_key`. `EntryName<T>` is now `Key<T>`, `insert_with_name`
  is now `insert_with_key`, and `EntryName::NEVER_MINTED` is now `Key::NEVER_MINTED`. `to_bits` and
  `from_bits` keep their names and their three promises. The old names are gone, with no deprecated
  aliases; the documentation, the README and the proof harness names say key throughout, and the
  fuzz target `generational_table_names` is now `generational_table_keys`.

## 0.1.0 (2026-11-30)

- First version. A fixed-capacity table that needs no allocator, names each entry with a typed `u64`,
  and retires a slot rather than wrap its generation. Kani harnesses prove its safety
  claims, and each carries a patch that makes it fail.

## BUGS

- The template's lag check guards the CI pin, not this file; a change that matters to a user of
  the crate belongs in a release line here.
