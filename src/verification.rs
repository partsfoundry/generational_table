//! Machine-checked proofs, with Kani. These are the properties a caller that stores keys in
//! long-lived records leans on. A two-slot table exhibits every case that matters: the slot in
//! question, a different slot, and reuse.

use super::*;

/// Falsification: replayable `falsifications/verification.a_removed_key_never_resolves_again.patch`
/// A removed key never resolves again, even after its slot is reused. This is the
/// safety a never-reused counter would give, kept under reuse: the
/// old key and the new occupant's key differ (the generation moved), so `get`, `get_mut`,
/// and `remove` all refuse the old one. The table starts at any generations at all, the last
/// one before retirement and a retired slot included, so this holds for the 2^32nd reuse as
/// for the first; [`a_removed_key_stays_dead_whatever_comes_after`] carries it forward.
#[kani::proof]
#[kani::unwind(3)]
fn a_removed_key_never_resolves_again() {
    let mut t: Table<u8, 2> = Table::new();
    t.generations = [kani::any(), kani::any()];
    kani::cover!(
        t.generations[0] == Table::<u8, 2>::RETIRED - 1,
        "the last occupant a slot takes"
    );
    let Ok(key) = t.insert_with_key(|_| kani::any()) else {
        return;
    };
    t.remove(key);

    // Reuse the slot: the new occupant must not be reachable through the dead key.
    let reused = t.insert_with_key(|_| kani::any());
    if let Ok(new_key) = reused {
        assert_ne!(new_key, key);
    }
    assert!(t.get(key).is_none());
    assert!(t.get_mut(key).is_none());
    assert!(t.remove(key).is_none());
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

/// One insert, one remove of any key, one clear, one retain with any answers, a drain stopped after
/// one entry, or an extraction with any answers stopped after one entry: every operation that
/// changes a slot or a generation.
fn any_operation(t: &mut Table<u8, 2>) {
    match kani::any::<u8>() {
        0 => {
            let _ = t.insert_with_key(|_| kani::any());
        }
        1 => t.clear(),
        2 => t.retain(|_, _| kani::any()),
        3 => drop(t.drain().next()),
        4 => drop(t.extract_if(|_, _| kani::any()).next()),
        _ => {
            let _ = t.remove(Key::from_bits(kani::any()));
        }
    }
}

/// Falsification: replayable `falsifications/verification.a_removed_key_stays_dead_whatever_comes_after.patch`
/// A dead key stays dead whatever operations follow, with no bound on how many. The
/// induction step: from any reachable table and any key whose generation is below its slot's,
/// which is what a removal leaves behind, two arbitrary operations keep the slot's generation
/// above the key's and every live slot below `RETIRED`, and the key resolves nowhere. Both
/// facts are what the step assumes, so they hold after any number of operations, and a slot
/// reused 2^32 times cannot bring an old key back. Two operations, not one, because a
/// wrapping table needs an insert and a remove to come round.
#[kani::proof]
#[kani::unwind(3)]
fn a_removed_key_stays_dead_whatever_comes_after() {
    let mut t = any_reachable_table();
    let slot: usize = kani::any();
    kani::assume(slot < 2);
    let generation: u32 = kani::any();
    kani::assume(generation < t.generations[slot]);
    let dead = Table::<u8, 2>::key(slot, generation);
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

    // `iter_mut` walks the same entries under the same keys as `iter`.
    let mut keys = [None; 2];
    for (i, (key, _)) in t.iter_mut().enumerate() {
        keys[i] = Some(key);
    }
    let mut shared = t.iter().map(|(key, _)| key);
    assert_eq!(keys, [shared.next(), shared.next()]);
}

/// Falsification: replayable `falsifications/verification.a_cleared_table_resolves_no_key_it_held.patch`
/// Clear kills every key the table held, for good. From any reachable table and any key, after
/// `clear` the table is empty and walks nothing, the key resolves nowhere, and the entry the next
/// insert takes is never given a key the table held before the clear: the cleared slot's
/// generation moved, as a removal moves it.
#[kani::proof]
#[kani::unwind(3)]
fn a_cleared_table_resolves_no_key_it_held() {
    let mut t = any_reachable_table();
    let probe = Key::from_bits(kani::any());
    let was_live = t.contains_key(probe);
    kani::cover!(was_live, "a live key before the clear");

    t.clear();
    assert!(t.is_empty());
    assert_eq!(t.top, 0, "a cleared table still walks slots");
    assert!(t.slots.iter().all(Option::is_none));
    assert!(t.get(probe).is_none());

    let next = t.insert_with_key(|_| kani::any()).ok();
    if was_live {
        assert_ne!(next, Some(probe), "a cleared key came back");
    }
    assert!(!t.contains_key(probe) || !was_live);
}

/// Falsification: replayable `falsifications/verification.contains_key_and_get_agree_on_any_key.patch`
/// `contains_key` is `get` without the reference: from any reachable table, for any `u64` at all,
/// the two agree, so membership inherits every refusal `get` is proved to make (a removed key, a
/// previous occupant's key, a never-minted word).
#[kani::proof]
fn contains_key_and_get_agree_on_any_key() {
    let t = any_reachable_table();
    let probe = Key::from_bits(kani::any());
    assert_eq!(t.contains_key(probe), t.get(probe).is_some());
}

/// Falsification: replayable `falsifications/verification.the_scan_cursor_keeps_first_fit_order.patch`
/// The scan cursor changes what an insert reads, never which slot it fills. The induction step:
/// from any reachable table, after any operation, the cursor is at most `N` and no slot below it is
/// free to take, which is what [`any_reachable_table`] assumes, and the next insert fills exactly
/// the lowest free slot a scan from slot 0 would find, or refuses exactly when there is none. So
/// every key the table mints is the key a first-fit scan from 0 would mint.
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
    let key = t.insert_with_key(|_| kani::any()).ok();
    assert_eq!(
        key.map(|key| key.to_bits() & 0xffff_ffff),
        first_fit.map(|slot| slot as u64),
        "the insert left first-fit order"
    );
}

/// Falsification: replayable `falsifications/verification.live_keys_are_distinct_and_resolve_to_their_own_entry.patch`
/// Two live entries never share a key, and each key resolves to its own entry: the
/// packing cannot alias two occupants.
#[kani::proof]
fn live_keys_are_distinct_and_resolve_to_their_own_entry() {
    let mut t: Table<u8, 2> = Table::new();
    let (a_value, b_value): (u8, u8) = (kani::any(), kani::any());
    let a = t.insert_with_key(|_| a_value).unwrap();
    let b = t.insert_with_key(|_| b_value).unwrap();

    assert_ne!(a, b);
    assert_eq!(t.get(a).copied(), Some(a_value));
    assert_eq!(t.get(b).copied(), Some(b_value));
}

/// Falsification: replayable `falsifications/verification.a_key_the_table_never_minted_resolves_to_nothing.patch`
/// A word the table never minted resolves to nothing. For any u64 whatsoever, the key
/// `from_bits` makes of it either fails to resolve or is exactly the key the table minted: there
/// is no input that reaches an entry through a key the table never issued. Keys are predictable,
/// not capabilities or secrets; a guessed word that matches a live key resolves like any other.
/// A caller accepting words from untrusted callers must check ownership itself.
#[kani::proof]
fn a_key_the_table_never_minted_resolves_to_nothing() {
    let mut t: Table<u8, 2> = Table::new();
    let minted = t.insert_with_key(|_| kani::any()).ok();
    let probe = Key::from_bits(kani::any());
    if t.get(probe).is_some() {
        assert_eq!(Some(probe), minted);
    }
}

/// Falsification: replayable `falsifications/verification.insert_fills_what_insert_with_key_would_and_hands_a_refusal_back.patch`
/// `insert` is `insert_with_key` with the value already made. From any reachable table it fills
/// the slot `insert_with_key` would, under the same key, leaving the two tables alike, and the
/// key reaches the value given. When it refuses, so does `insert_with_key`, the error hands back
/// exactly the value given, and no entry, generation, live count or walk bound changes.
#[kani::proof]
#[kani::unwind(3)]
fn insert_fills_what_insert_with_key_would_and_hands_a_refusal_back() {
    let mut t = any_reachable_table();
    let mut twin = t.clone();
    let (slots, generations, live, top) = (t.slots, t.generations, t.live, t.top);
    let value: u8 = kani::any();
    match t.insert(value) {
        Ok(key) => {
            kani::cover!(
                key.to_bits() & 0xffff_ffff == 1,
                "an insert past a taken slot"
            );
            assert_eq!(twin.insert_with_key(|_| value).ok(), Some(key));
            for slot in 0..2 {
                assert_eq!(t.slots[slot], twin.slots[slot]);
                assert_eq!(t.generations[slot], twin.generations[slot]);
            }
            assert_eq!((t.live, t.top), (twin.live, twin.top));
            assert_eq!(t.get(key), Some(&value), "the key reaches another value");
        }
        Err(refused) => {
            kani::cover!(true, "a refused insert");
            assert!(twin.insert_with_key(|_| value).is_err());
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

/// Falsification: replayable `falsifications/verification.a_refused_borrow_points_at_the_keys_that_caused_it.patch`
/// A refused [`Table::get_disjoint_mut`] points at the keys that caused it, by their positions
/// in the caller's array, whatever order the slots sort in. For three keys of any bits, against
/// any reachable table: `UnresolvedName { position }` points at the first key, in the caller's order,
/// that resolves to nothing, and every key before it resolves; `RepeatedName { first, second }`
/// comes only when every key resolves, with `first < second` and the two positions holding the
/// same key; and a borrow that succeeds was given live keys, no two the same.
#[kani::proof]
#[kani::unwind(4)]
fn a_refused_borrow_points_at_the_keys_that_caused_it() {
    let mut t = any_reachable_table();
    let keys: [Key<u8>; 3] = [
        Key::from_bits(kani::any()),
        Key::from_bits(kani::any()),
        Key::from_bits(kani::any()),
    ];
    let outcome = t.get_disjoint_mut(keys).map(|_| ());
    match outcome {
        Err(GetDisjointMutError::UnresolvedName { position }) => {
            kani::cover!(position == 2, "a dead key behind two live ones");
            assert!(position < 3);
            assert!(
                !t.contains_key(keys[position]),
                "the position holds a live key"
            );
            for earlier in &keys[..position] {
                assert!(t.contains_key(*earlier), "an earlier key is dead");
            }
        }
        Err(GetDisjointMutError::RepeatedName { first, second }) => {
            kani::cover!(first == 0 && second == 2, "a repeat around another key");
            assert!(first < second && second < 3);
            assert_eq!(
                keys[first], keys[second],
                "the positions hold different keys"
            );
            for key in keys {
                assert!(t.contains_key(key), "a repeat outranked a dead key");
            }
        }
        Ok(()) => {
            for (position, key) in keys.into_iter().enumerate() {
                assert!(t.contains_key(key));
                for other in &keys[position + 1..] {
                    assert_ne!(key, *other);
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
/// over three slots: without one, the model checker found no bound for the walks' loops.
#[kani::proof]
#[kani::unwind(5)]
fn a_bounded_walk_yields_every_live_entry() {
    let mut t: Table<u8, 3> = Table::new();
    let keys = [
        t.insert_with_key(|_| 1).unwrap(),
        t.insert_with_key(|_| 2).unwrap(),
        t.insert_with_key(|_| 3).unwrap(),
    ];

    let drop_it: [bool; 3] = [kani::any(), kani::any(), kani::any()];
    for (key, drop_it) in keys.iter().zip(drop_it) {
        if drop_it {
            t.remove(*key);
        }
    }

    assert_eq!(t.values().count(), t.len());
    assert_eq!(t.values_mut().count(), t.len());
    assert_eq!(t.iter_from_slot_index(0).count(), t.len());

    // And each survivor is still reachable by key, so the walk and the lookup agree.
    for (key, dropped) in keys.iter().zip(drop_it) {
        assert_eq!(t.get(*key).is_some(), !dropped);
    }
}

/// Falsification: replayable `falsifications/verification.a_clone_resolves_exactly_the_same_keys.patch`
/// A clone resolves exactly the keys the original does: for any key at all, `get` agrees
/// between the two tables, so a live key reaches an equal entry and a dead or never-minted key
/// reaches nothing in both.
#[kani::proof]
fn a_clone_resolves_exactly_the_same_keys() {
    let t = any_reachable_table();
    let copy = t.clone();
    let probe = Key::from_bits(kani::any());
    assert_eq!(t.get(probe), copy.get(probe));
    assert_eq!(t.len(), copy.len());
}

/// Falsification: replayable `falsifications/verification.retain_removes_exactly_what_the_test_refuses.patch`
/// `retain` removes exactly the entries its test refuses, as `remove` would. From any reachable
/// table and any answers, the test sees each live entry once under the key that resolves to it,
/// a kept entry still resolves under that key, and a refused one resolves nowhere and leaves its
/// slot one generation on, so the slot's next occupant gets a new key.
#[kani::proof]
#[kani::unwind(3)]
fn retain_removes_exactly_what_the_test_refuses() {
    let mut t = any_reachable_table();
    let before = t.clone();
    let keep: [bool; 2] = [kani::any(), kani::any()];
    let mut seen = [None; 2];
    t.retain(|key, _| {
        let slot = (key.to_bits() & 0xffff_ffff) as usize;
        assert!(seen[slot].is_none(), "the test saw an entry twice");
        seen[slot] = Some(key);
        keep[slot]
    });

    for slot in 0..2 {
        let key = Table::<u8, 2>::key(slot, before.generations[slot]);
        if before.slots[slot].is_none() {
            assert!(seen[slot].is_none(), "the test saw a free slot");
            assert_eq!(t.generations[slot], before.generations[slot]);
            continue;
        }
        assert_eq!(seen[slot], Some(key), "the test saw the wrong key");
        if keep[slot] {
            assert_eq!(t.get(key), before.get(key));
        } else {
            assert!(t.get(key).is_none(), "a refused entry still resolves");
            assert_eq!(t.generations[slot], before.generations[slot] + 1);
        }
    }
}

/// Falsification: replayable `falsifications/verification.drain_empties_the_table_and_kills_every_key.patch`
/// `drain` empties the table whether or not its walk is run to the end. From any reachable table
/// and a walk stopped after any number of entries, the walk yields the live entries in slot order
/// under the keys that resolved to them, and once it is dropped the table is empty, walks nothing,
/// and resolves none of those keys. Each occupied slot is one generation on, as `remove` leaves
/// it, free slots keep their generations, and the next insert fills the first slot that is not
/// retired under a key the table never held.
#[kani::proof]
#[kani::unwind(3)]
fn drain_empties_the_table_and_kills_every_key() {
    let mut t = any_reachable_table();
    let before = t.clone();
    let stop_after: usize = kani::any();
    kani::assume(stop_after <= 2);
    kani::cover!(stop_after < before.len(), "a walk dropped before its end");

    let mut yielded = [None; 2];
    let mut count = 0;
    {
        let mut walk = t.drain();
        for _ in 0..stop_after {
            let Some((key, _)) = walk.next() else {
                break;
            };
            yielded[count] = Some(key);
            count += 1;
        }
    }

    assert_eq!(count, stop_after.min(before.len()));
    assert!(t.is_empty());
    assert_eq!(t.top, 0, "a drained table still walks slots");
    assert!(t.slots.iter().all(Option::is_none));
    let mut next_yield = 0;
    for slot in 0..2 {
        let key = Table::<u8, 2>::key(slot, before.generations[slot]);
        if before.slots[slot].is_some() {
            assert!(t.get(key).is_none(), "a drained key resolves");
            assert_eq!(t.generations[slot], before.generations[slot] + 1);
            if next_yield < count {
                assert_eq!(yielded[next_yield], Some(key), "the walk skipped an entry");
                next_yield += 1;
            }
        } else {
            assert_eq!(t.generations[slot], before.generations[slot]);
        }
    }

    // The free slots are sound: insert fills the first slot not retired, under a new key.
    let expected = (0..2).find(|&slot| t.generations[slot] != Table::<u8, 2>::RETIRED);
    match t.insert_with_key(|_| kani::any()) {
        Ok(new) => {
            assert_eq!(Some((new.to_bits() & 0xffff_ffff) as usize), expected);
            for slot in 0..2 {
                if before.slots[slot].is_some() {
                    let old = Table::<u8, 2>::key(slot, before.generations[slot]);
                    assert_ne!(new, old, "a drained key came back");
                }
            }
        }
        Err(_) => assert_eq!(expected, None),
    }
}

/// Falsification: replayable `falsifications/verification.extract_if_removes_exactly_what_the_test_accepts.patch`
/// `extract_if` removes exactly the entries its test accepts among those its walk reaches, as
/// `remove` would, and touches no other. From any reachable table, any answers and a walk stopped
/// after any number of entries, the test sees each entry it is shown once under the key that
/// resolves to it, every entry it accepts is yielded under that key and resolves nowhere, with
/// its slot one generation on, and every other entry, refused or never reached, still resolves
/// with its slot's generation unchanged.
#[kani::proof]
#[kani::unwind(3)]
fn extract_if_removes_exactly_what_the_test_accepts() {
    let mut t = any_reachable_table();
    let before = t.clone();
    let accept: [bool; 2] = [kani::any(), kani::any()];
    let stop_after: usize = kani::any();
    kani::assume(stop_after <= 2);

    let mut seen = [None; 2];
    let mut yielded = [None; 2];
    let mut count = 0;
    {
        let mut walk = t.extract_if(|key, _| {
            let slot = (key.to_bits() & 0xffff_ffff) as usize;
            assert!(seen[slot].is_none(), "the test saw an entry twice");
            seen[slot] = Some(key);
            accept[slot]
        });
        for _ in 0..stop_after {
            let Some((key, _)) = walk.next() else {
                break;
            };
            yielded[count] = Some(key);
            count += 1;
        }
    }

    for slot in 0..2 {
        let key = Table::<u8, 2>::key(slot, before.generations[slot]);
        if before.slots[slot].is_none() {
            assert!(seen[slot].is_none(), "the test saw a free slot");
            assert_eq!(t.generations[slot], before.generations[slot]);
            continue;
        }
        if seen[slot].is_some() {
            assert_eq!(seen[slot], Some(key), "the test saw the wrong key");
        }
        let extracted = yielded.contains(&Some(key));
        assert_eq!(extracted, seen[slot].is_some() && accept[slot]);
        if extracted {
            assert!(t.get(key).is_none(), "an extracted entry still resolves");
            assert_eq!(t.generations[slot], before.generations[slot] + 1);
        } else {
            assert_eq!(t.get(key), before.get(key));
            assert_eq!(t.generations[slot], before.generations[slot]);
        }
    }
    assert_eq!(t.len(), before.len() - count);
}
