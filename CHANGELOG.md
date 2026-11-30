# Changelog

Dates are UTC. One line per release, what changed and why, so a reader of the diff has the
sentence beside it.

## 0.1.0-pre.7

- The documentation of `EntryName` makes three promises about its word. `from_bits` of `to_bits`
  gives back the same name within semver-compatible versions. `from_bits` accepts every `u64`, and a
  word no table minted resolves to nothing. `NEVER_MINTED` is the word `u64::MAX`, which no table
  mints. The documentation no longer states how the crate packs the generation and the slot into the
  word, which word a fresh table's first insert gets, or which of two names sorts first, so a later
  incompatible release may change them. Behavior stays the same.
- `Iter` and `Values` implement `fold` as one pass over the slots left, so `sum`, `count`, `max`
  and the other consuming adapters no longer search for each occupied slot with a loop inside their
  own. They yield the same entries in the same order. A model checker that unrolls loops no longer
  unrolls that inner search once per turn of the outer loop: a proof that sums a filtered walk of a
  two-slot table needed 656,324 program steps through `next` and 185,236 through the new
  `fold`.

## 0.1.0-pre.6

- Breaking: `Table::insert` returns `Result<EntryName<T>, InsertError<T>>` in place of
  `Option<EntryName<T>>`. A full table no longer drops the value it refused: `InsertError::into_inner`
  hands it back. `InsertError` implements `Debug`, `Display` and `core::error::Error` for every `T`
  without printing the value, so `?` carries it into a caller's error, and `.ok()` gives the old
  `Option`.
- Breaking: `Table::insert_with_name` returns `Result<EntryName<T>, InsertError<F>>` in place of
  `Option<EntryName<T>>`, and its refusal hands back the closure it never called, with whatever the
  closure captured.
- Breaking: `Table::get_disjoint_mut` returns `Result<[&mut T; M], GetDisjointMutError>` in place of
  `Option<[&mut T; M]>`. The error names the cause, `UnresolvedName { position }` for a name that
  resolves to no entry and `RepeatedName { first, second }` for a name given twice, as the standard
  library's slice method does. Each field is an index into the `names` array the caller passed.

## 0.1.0-pre.5

- The walks return named types, `Values`, `ValuesMut`, `Iter`, `IterMut` and `IterFromSlotIndex`, in
  place of `impl Iterator`, so a caller can keep one in a field. Each implements
  `DoubleEndedIterator` and `FusedIterator`, and each but `IterFromSlotIndex` implements
  `ExactSizeIterator`, counting down from the table's live count. The shared walks implement `Clone`
  for every entry type.
- `Table` implements `IntoIterator` by shared reference, by mutable reference and by value, so
  `for (name, entry) in &table` compiles. The walk by value is the new `IntoIter`.
- `Table::retain` removes every entry a test refuses, as `remove` removes it, and hands the test
  each entry's name. A `no_std` caller had no buffer to hold the names between a walk and the
  removals. A new Kani harness proves it, and the induction harnesses take it as one more
  operation.
- `Table::get_disjoint_mut` returns a mutable reference to each of several named entries at once,
  or `None` if any name is dead or two names repeat, so moving a value between two entries no
  longer needs a remove and a reinsert. It allocates nothing and costs what the names cost, not `N`.
- Every public method now carries a short example in its documentation, `new` a `static` table
  and a refused `N` of 0 among them.
- The manifest names the documentation on docs.rs and adds the `no-std::no-alloc` category, which
  fits a table that never allocates.

## 0.1.0-pre.4

- Breaking: the crate removes `Table::live_slot_indices` and makes `Table::slot_index` private. They served a
  parallel pool of entries indexed by table slot, which nothing used. `iter_from_slot_index(0)`
  still yields each live slot index beside its name and entry.

## 0.1.0-pre.3

- Five `Table` methods change name, with no alias for the old spelling: `slot_of` is `slot_index`,
  `live_slots` is `live_slot_indices`, `iter_from` is `iter_from_slot_index` (its parameter is
  `first_slot_index`), `insert_with` is `insert_with_name` and `capacity` is `slot_count`.
  `slot_count` counts live, free and retired slots alike. The `Debug` output names that field
  `slot_count` too, in place of `capacity`.

## 0.1.0-pre.2

- No change to the library. The repository's workflow pins and the mutation-diff time budget moved,
  and the version is the one a release rehearsal names.

## 0.1.0-pre.1

- First version.
- `Table` implements `Debug` and `Clone`, and `EntryName` implements `Hash`.
- `Table` has `insert`, `contains_key`, `iter_mut`, `capacity` and `clear`, and `EntryName`
  implements `PartialOrd` and `Ord` by its packed value.
- Insert scans from a cursor below which no slot is free, rather than from slot 0, so refilling
  a freed slot costs no scan; `cargo bench` reproduces the figures the documentation states.
- `EntryName::from_bits`, `to_bits` and `eq` are `#[inline(always)]`, so an unoptimized build of a
  caller does not pay a call for each of them.
- `Table::get`, `get_mut`, `slot_of` and the name unpacking are `#[inline(always)]`, and `slot_of`
  widens a slot without a checked conversion on a target whose `usize` is 32 bits or more, so an
  unoptimized build of a caller makes fewer calls per lookup.

## BUGS

- The template's lag check guards the CI pin, not this file; a change that matters to a user of
  the crate belongs in a release line here.
