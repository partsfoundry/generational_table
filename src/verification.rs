//! Machine-checked proofs, with Kani. These are the properties a caller that stores names in
//! long-lived records leans on. A two-slot table exhibits every case that matters: the slot in
//! question, a different slot, and reuse.

use super::*;

/// Falsification: replayable `falsifications/verification.a_removed_name_never_resolves_again.patch`
/// A removed name never resolves again, even after its slot is reused. This is the
/// safety a never-reused counter would give, kept under reuse: the
/// old name and the new occupant's name differ (the generation moved), so `get`, `get_mut`,
/// and `remove` all refuse the old one. The table starts at any generations at all, the last
/// one before retirement and a retired slot included, so this holds for the 2^32nd reuse as
/// for the first; [`a_removed_name_stays_dead_whatever_comes_after`] carries it forward.
#[kani::proof]
#[kani::unwind(3)]
fn a_removed_name_never_resolves_again() {
    let mut t: Table<u8, 2> = Table::new();
    t.generations = [kani::any(), kani::any()];
    kani::cover!(
        t.generations[0] == Table::<u8, 2>::RETIRED - 1,
        "the last occupant a slot takes"
    );
    let Ok(name) = t.insert_with_name(|_| kani::any()) else {
        return;
    };
    t.remove(name);

    // Reuse the slot: the new occupant must not be reachable through the dead name.
    let reused = t.insert_with_name(|_| kani::any());
    if let Ok(new_name) = reused {
        assert_ne!(new_name, name);
    }
    assert!(t.get(name).is_none());
    assert!(t.get_mut(name).is_none());
    assert!(t.remove(name).is_none());
}

/// A table in any state the operations can reach, for N = 2: each slot free or live, with
/// any generation, except that a live slot is never at `RETIRED`. `live` and `top` follow
/// from the slots, as insert and remove keep them. The scan cursor is anywhere at or below the
/// lowest slot free to take, which covers every place insert and remove leave it.
fn any_reachable_table() -> Table<u8, 2> {
    let mut t: Table<u8, 2> = Table::new();
    for slot in 0..2 {
        t.generations[slot] = kani::any();
        if kani::any() {
            kani::assume(t.generations[slot] != Table::<u8, 2>::RETIRED);
            t.slots[slot] = Some(kani::any());
            t.live += 1;
            t.top = slot + 1;
        }
    }
    t.scan_from = kani::any();
    kani::assume(t.scan_from <= 2);
    for slot in 0..2 {
        kani::assume(slot >= t.scan_from || !can_take(&t, slot));
    }
    t
}

/// Whether insert may fill `slot`: it is empty and not retired.
fn can_take(t: &Table<u8, 2>, slot: usize) -> bool {
    t.slots[slot].is_none() && t.generations[slot] != Table::<u8, 2>::RETIRED
}

/// One insert, one remove of any name, one clear, or one retain with any answers: every
/// operation that changes a slot or a generation.
fn any_operation(t: &mut Table<u8, 2>) {
    match kani::any::<u8>() {
        0 => {
            let _ = t.insert_with_name(|_| kani::any());
        }
        1 => t.clear(),
        2 => t.retain(|_, _| kani::any()),
        _ => {
            let _ = t.remove(EntryName::from_bits(kani::any()));
        }
    }
}

/// Falsification: replayable `falsifications/verification.a_removed_name_stays_dead_whatever_comes_after.patch`
/// A dead name stays dead whatever operations follow, with no bound on how many. The
/// induction step: from any reachable table and any name whose generation is below its slot's,
/// which is what a removal leaves behind, two arbitrary operations keep the slot's generation
/// above the name's and every live slot below `RETIRED`, and the name resolves nowhere. Both
/// facts are what the step assumes, so they hold after any number of operations, and a slot
/// reused 2^32 times cannot bring an old name back. Two operations, not one, because a
/// wrapping table needs an insert and a remove to come round.
#[kani::proof]
#[kani::unwind(3)]
fn a_removed_name_stays_dead_whatever_comes_after() {
    let mut t = any_reachable_table();
    let slot: usize = kani::any();
    kani::assume(slot < 2);
    let generation: u32 = kani::any();
    kani::assume(generation < t.generations[slot]);
    let dead = Table::<u8, 2>::name(slot, generation);
    kani::cover!(
        t.generations[slot] == Table::<u8, 2>::RETIRED && t.slots[slot].is_none(),
        "a retired slot"
    );

    for _ in 0..2 {
        any_operation(&mut t);
        assert!(
            generation < t.generations[slot],
            "a slot's generation came back down"
        );
        for s in 0..2 {
            assert!(t.slots[s].is_none() || t.generations[s] != Table::<u8, 2>::RETIRED);
        }
        assert!(t.get(dead).is_none());
    }
}

/// Falsification: replayable `falsifications/verification.the_walk_bound_and_the_live_count_survive_any_operation.patch`
/// The bookkeeping every walk and `len` lean on survives any operation, with no bound on how
/// many. The induction step: from any reachable table, one arbitrary operation leaves `top` exactly
/// one past the highest live slot (so every slot at or above it is empty), and `live` equal to the
/// number of occupied slots. Those are the facts [`any_reachable_table`] assumes, so they hold after
/// any number of operations, and every walk bounded by `top` reports exactly `len` entries, not
/// only after the fixed sequence of [`a_bounded_walk_yields_every_live_entry`].
#[kani::proof]
#[kani::unwind(3)]
fn the_walk_bound_and_the_live_count_survive_any_operation() {
    let mut t = any_reachable_table();
    any_operation(&mut t);

    assert!(t.top <= 2, "the walk bound passed the capacity");
    assert!(
        t.slots[t.top..].iter().all(Option::is_none),
        "a live entry sits above the walk bound"
    );
    assert!(
        t.top == 0 || t.slots[t.top - 1].is_some(),
        "the walk bound sits above an empty slot"
    );
    assert_eq!(
        t.live,
        t.slots.iter().filter(|s| s.is_some()).count(),
        "the live count drifted from the occupied slots"
    );
    assert_eq!(t.values().count(), t.len());
    assert_eq!(t.values_mut().count(), t.len());
    assert_eq!(t.iter_from_slot_index(0).count(), t.len());

    // `iter_mut` walks the same entries under the same names as `iter`.
    let mut names = [None; 2];
    for (i, (name, _)) in t.iter_mut().enumerate() {
        names[i] = Some(name);
    }
    let mut shared = t.iter().map(|(name, _)| name);
    assert_eq!(names, [shared.next(), shared.next()]);
}

/// Falsification: replayable `falsifications/verification.a_cleared_table_resolves_no_name_it_held.patch`
/// Clear kills every name the table held, for good. From any reachable table and any name, after
/// `clear` the table is empty and walks nothing, the name resolves nowhere, and the entry the next
/// insert takes is never named like an entry the table held before the clear: the cleared slot's
/// generation moved, as a removal moves it.
#[kani::proof]
#[kani::unwind(3)]
fn a_cleared_table_resolves_no_name_it_held() {
    let mut t = any_reachable_table();
    let probe = EntryName::from_bits(kani::any());
    let was_live = t.contains_key(probe);
    kani::cover!(was_live, "a live name before the clear");

    t.clear();
    assert!(t.is_empty());
    assert_eq!(t.top, 0, "a cleared table still walks slots");
    assert!(t.slots.iter().all(Option::is_none));
    assert!(t.get(probe).is_none());

    let next = t.insert_with_name(|_| kani::any()).ok();
    if was_live {
        assert_ne!(next, Some(probe), "a cleared name came back");
    }
    assert!(!t.contains_key(probe) || !was_live);
}

/// Falsification: replayable `falsifications/verification.contains_key_and_get_agree_on_any_name.patch`
/// `contains_key` is `get` without the reference: from any reachable table, for any `u64` at all,
/// the two agree, so membership inherits every refusal `get` is proved to make (a removed name, a
/// previous occupant's name, a forged word).
#[kani::proof]
fn contains_key_and_get_agree_on_any_name() {
    let t = any_reachable_table();
    let probe = EntryName::from_bits(kani::any());
    assert_eq!(t.contains_key(probe), t.get(probe).is_some());
}

/// Falsification: replayable `falsifications/verification.the_scan_cursor_keeps_first_fit_order.patch`
/// The scan cursor changes what an insert reads, never which slot it fills. The induction step:
/// from any reachable table, after any operation, the cursor is at most `N` and no slot below it is
/// free to take, which is what [`any_reachable_table`] assumes, and the next insert fills exactly
/// the lowest free slot a scan from slot 0 would find, or refuses exactly when there is none. So
/// every name the table mints is the name a first-fit scan from 0 would mint.
#[kani::proof]
#[kani::unwind(3)]
fn the_scan_cursor_keeps_first_fit_order() {
    let mut t = any_reachable_table();
    any_operation(&mut t);

    assert!(t.scan_from <= 2, "the cursor passed the capacity");
    for slot in 0..2 {
        assert!(
            slot >= t.scan_from || !can_take(&t, slot),
            "a free slot sits below the cursor"
        );
    }

    let first_fit = (0..2).find(|&slot| can_take(&t, slot));
    let name = t.insert_with_name(|_| kani::any()).ok();
    assert_eq!(
        name.map(|name| name.to_bits() & 0xffff_ffff),
        first_fit.map(|slot| slot as u64),
        "the insert left first-fit order"
    );
}

/// Falsification: replayable `falsifications/verification.live_names_are_distinct_and_resolve_to_their_own_entry.patch`
/// Two live entries never share a name, and each name resolves to its own entry: the
/// packing cannot alias two occupants.
#[kani::proof]
fn live_names_are_distinct_and_resolve_to_their_own_entry() {
    let mut t: Table<u8, 2> = Table::new();
    let (a_value, b_value): (u8, u8) = (kani::any(), kani::any());
    let a = t.insert_with_name(|_| a_value).unwrap();
    let b = t.insert_with_name(|_| b_value).unwrap();

    assert_ne!(a, b);
    assert_eq!(t.get(a).copied(), Some(a_value));
    assert_eq!(t.get(b).copied(), Some(b_value));
}

/// Falsification: replayable `falsifications/verification.a_name_the_table_never_minted_resolves_to_nothing.patch`
/// A garbage name resolves to nothing. For any u64 whatsoever, the name `from_bits` makes of it
/// either fails to resolve or is exactly the name the table minted: there is no input that
/// reaches an entry through a name the table never issued. (A name may arrive from an untrusted
/// caller; this is the "cannot forge" claim for names.)
#[kani::proof]
fn a_name_the_table_never_minted_resolves_to_nothing() {
    let mut t: Table<u8, 2> = Table::new();
    let minted = t.insert_with_name(|_| kani::any()).ok();
    let probe = EntryName::from_bits(kani::any());
    if t.get(probe).is_some() {
        assert_eq!(Some(probe), minted);
    }
}

/// Falsification: replayable `falsifications/verification.insert_fills_what_insert_with_name_would_and_hands_a_refusal_back.patch`
/// `insert` is `insert_with_name` with the value already made. From any reachable table it fills
/// the slot `insert_with_name` would, under the same name, leaving the two tables alike, and the
/// name reaches the value given. When it refuses, so does `insert_with_name`, the error hands back
/// exactly the value given, and no entry, generation, live count or walk bound changes.
#[kani::proof]
#[kani::unwind(3)]
fn insert_fills_what_insert_with_name_would_and_hands_a_refusal_back() {
    let mut t = any_reachable_table();
    let mut twin = t.clone();
    let (slots, generations, live, top) = (t.slots, t.generations, t.live, t.top);
    let value: u8 = kani::any();
    match t.insert(value) {
        Ok(name) => {
            kani::cover!(
                name.to_bits() & 0xffff_ffff == 1,
                "an insert past a taken slot"
            );
            assert_eq!(twin.insert_with_name(|_| value).ok(), Some(name));
            for slot in 0..2 {
                assert_eq!(t.slots[slot], twin.slots[slot]);
                assert_eq!(t.generations[slot], twin.generations[slot]);
            }
            assert_eq!((t.live, t.top), (twin.live, twin.top));
            assert_eq!(t.get(name), Some(&value), "the name reaches another value");
        }
        Err(refused) => {
            kani::cover!(true, "a refused insert");
            assert!(twin.insert_with_name(|_| value).is_err());
            assert_eq!(
                refused.into_inner(),
                value,
                "the refusal handed back another value"
            );
            for slot in 0..2 {
                assert_eq!(
                    t.slots[slot], slots[slot],
                    "a refused insert changed an entry"
                );
                assert_eq!(
                    t.generations[slot], generations[slot],
                    "a refused insert changed a generation"
                );
            }
            assert_eq!(
                (t.live, t.top),
                (live, top),
                "a refused insert moved a count"
            );
        }
    }
}

/// Falsification: replayable `falsifications/verification.a_refused_borrow_points_at_the_names_that_caused_it.patch`
/// A refused [`Table::get_disjoint_mut`] points at the names that caused it, by their positions
/// in the caller's array, whatever order the slots sort in. For three names of any bits, against
/// any reachable table: `UnresolvedName { position }` names the first name, in the caller's order,
/// that resolves to nothing, and every name before it resolves; `RepeatedName { first, second }`
/// comes only when every name resolves, with `first < second` and the two positions holding the
/// same name; and a borrow that succeeds was given live names, no two the same.
#[kani::proof]
#[kani::unwind(4)]
fn a_refused_borrow_points_at_the_names_that_caused_it() {
    let mut t = any_reachable_table();
    let names: [EntryName<u8>; 3] = [
        EntryName::from_bits(kani::any()),
        EntryName::from_bits(kani::any()),
        EntryName::from_bits(kani::any()),
    ];
    let outcome = t.get_disjoint_mut(names).map(|_| ());
    match outcome {
        Err(GetDisjointMutError::UnresolvedName { position }) => {
            kani::cover!(position == 2, "a dead name behind two live ones");
            assert!(position < 3);
            assert!(
                !t.contains_key(names[position]),
                "the position holds a live name"
            );
            for earlier in &names[..position] {
                assert!(t.contains_key(*earlier), "an earlier name is dead");
            }
        }
        Err(GetDisjointMutError::RepeatedName { first, second }) => {
            kani::cover!(first == 0 && second == 2, "a repeat around another name");
            assert!(first < second && second < 3);
            assert_eq!(
                names[first], names[second],
                "the positions hold different names"
            );
            for name in names {
                assert!(t.contains_key(name), "a repeat outranked a dead name");
            }
        }
        Ok(()) => {
            for (position, name) in names.into_iter().enumerate() {
                assert!(t.contains_key(name));
                for other in &names[position + 1..] {
                    assert_ne!(name, *other);
                }
            }
        }
    }
}

/// Falsification: replayable `falsifications/verification.a_bounded_walk_yields_every_live_entry.patch`
/// The occupancy bound never hides a live entry. Fill three slots, remove an arbitrary subset
/// (all eight, holes under a live entry and the empty table included), and every walk must
/// report exactly as many entries as `len` claims. A subset rather than an operation sequence,
/// which did not finish in a practical time under Kani. Unwound to five, past the longest walk
/// over three slots: without one, the model checker found no bound for the named walks' loops.
#[kani::proof]
#[kani::unwind(5)]
fn a_bounded_walk_yields_every_live_entry() {
    let mut t: Table<u8, 3> = Table::new();
    let names = [
        t.insert_with_name(|_| 1).unwrap(),
        t.insert_with_name(|_| 2).unwrap(),
        t.insert_with_name(|_| 3).unwrap(),
    ];

    let drop_it: [bool; 3] = [kani::any(), kani::any(), kani::any()];
    for (name, drop_it) in names.iter().zip(drop_it) {
        if drop_it {
            t.remove(*name);
        }
    }

    assert_eq!(t.values().count(), t.len());
    assert_eq!(t.values_mut().count(), t.len());
    assert_eq!(t.iter_from_slot_index(0).count(), t.len());

    // And each survivor is still reachable by name, so the walk and the lookup agree.
    for (name, dropped) in names.iter().zip(drop_it) {
        assert_eq!(t.get(*name).is_some(), !dropped);
    }
}

/// Falsification: replayable `falsifications/verification.a_clone_resolves_exactly_the_same_names.patch`
/// A clone resolves exactly the names the original does: for any name at all, `get` agrees
/// between the two tables, so a live name reaches an equal entry and a dead or forged name
/// reaches nothing in both.
#[kani::proof]
fn a_clone_resolves_exactly_the_same_names() {
    let t = any_reachable_table();
    let copy = t.clone();
    let probe = EntryName::from_bits(kani::any());
    assert_eq!(t.get(probe), copy.get(probe));
    assert_eq!(t.len(), copy.len());
}

/// Falsification: replayable `falsifications/verification.retain_removes_exactly_what_the_test_refuses.patch`
/// `retain` removes exactly the entries its test refuses, as `remove` would. From any reachable
/// table and any answers, the test sees each live entry once under the name that resolves to it,
/// a kept entry still resolves under that name, and a refused one resolves nowhere and leaves its
/// slot one generation on, so the slot's next occupant is named anew.
#[kani::proof]
#[kani::unwind(3)]
fn retain_removes_exactly_what_the_test_refuses() {
    let mut t = any_reachable_table();
    let before = t.clone();
    let keep: [bool; 2] = [kani::any(), kani::any()];
    let mut seen = [None; 2];
    t.retain(|name, _| {
        let slot = (name.to_bits() & 0xffff_ffff) as usize;
        assert!(seen[slot].is_none(), "the test saw an entry twice");
        seen[slot] = Some(name);
        keep[slot]
    });

    for slot in 0..2 {
        let name = Table::<u8, 2>::name(slot, before.generations[slot]);
        if before.slots[slot].is_none() {
            assert!(seen[slot].is_none(), "the test saw a free slot");
            assert_eq!(t.generations[slot], before.generations[slot]);
            continue;
        }
        assert_eq!(seen[slot], Some(name), "the test saw the wrong name");
        if keep[slot] {
            assert_eq!(t.get(name), before.get(name));
        } else {
            assert!(t.get(name).is_none(), "a refused entry still resolves");
            assert_eq!(t.generations[slot], before.generations[slot] + 1);
        }
    }
}
