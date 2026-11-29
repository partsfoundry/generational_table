//! Fuzz `Table` with an arbitrary sequence of operations, checked against a plain model.
//!
//! Each input byte pair is one operation: insert (by value or by closure), get, get_mut, remove,
//! iter_from_slot_index, or get_disjoint_mut over three names, aimed at a name the table minted
//! earlier (live or removed) or at an arbitrary word from the input. A refused insert must hand
//! back what it was given, and a refused borrow must point at the names that caused it. After
//! every operation the target holds the table to what the proofs promise: a removed name never
//! resolves again, the live names are distinct, an entry holds the name it was minted with, and
//! `len` equals the number of entries a walk finds and the number the model holds.

#![no_main]

use generational_table::{EntryName, GetDisjointMutError, Table};
use libfuzzer_sys::fuzz_target;

/// Few slots, so the table fills, empties and reuses slots within a short input.
const SLOTS: usize = 8;

fuzz_target!(|data: &[u8]| {
    let mut table: Table<(u64, u32), SLOTS> = Table::new();
    // Every name ever minted, with the value last stored under it, or `None` once removed.
    let mut minted: Vec<(u64, Option<u32>)> = Vec::new();
    let mut counter = 0_u32;

    let mut bytes = data.chunks_exact(2);
    for pair in &mut bytes {
        let (op, arg) = (pair[0] % 6, pair[1]);
        // The target of a lookup: a name minted before, or (high bit) a word taken from the input.
        let pick = |arg: u8| {
            if arg & 0x80 == 0 && !minted.is_empty() {
                minted[usize::from(arg) % minted.len()].0
            } else {
                u64::from(arg) | (u64::from(pair[0]) << 32)
            }
        };
        let target = pick(arg);
        let name = EntryName::from_bits(target);
        let modeled = minted.iter().position(|(bits, _)| *bits == target);
        let live = modeled.and_then(|i| minted[i].1);

        match op {
            0 => {
                counter = counter.wrapping_add(1);
                let value = counter;
                let before = table.len();
                // Low bit clear: insert a value made before the name, and write the name in after.
                let inserted = if arg & 1 == 0 {
                    let given = (target, value);
                    table.insert(given).map_err(|refused| {
                        assert_eq!(
                            refused.into_inner(),
                            given,
                            "refused, handing back another value"
                        );
                    })
                } else {
                    table
                        .insert_with_name(|n| (n.to_bits(), value))
                        .map_err(|refused| {
                            let f = refused.into_inner();
                            assert_eq!(f(name).1, value, "refused, handing back another closure");
                        })
                };
                match inserted {
                    Ok(new) => {
                        assert_eq!(table.len(), before + 1);
                        assert!(
                            !minted.iter().any(|(bits, _)| *bits == new.to_bits()),
                            "a name was minted twice"
                        );
                        let entry = table.get_mut(new).expect("a name just minted resolves");
                        assert_eq!(entry.1, value, "the new name reaches another value");
                        if arg & 1 == 0 {
                            entry.0 = new.to_bits();
                        }
                        minted.push((new.to_bits(), Some(value)));
                    }
                    Err(()) => assert_eq!(before, SLOTS, "refused with a free slot"),
                }
            }
            1 => {
                let got = table.get(name).map(|e| e.1);
                assert_eq!(got, live);
            }
            2 => {
                if let Some(entry) = table.get_mut(name) {
                    assert_eq!(Some(entry.1), live);
                    counter = counter.wrapping_add(1);
                    entry.1 = counter;
                    minted[modeled.unwrap()].1 = Some(counter);
                } else {
                    assert_eq!(live, None);
                }
            }
            3 => {
                let removed = table.remove(name).map(|e| e.1);
                assert_eq!(removed, live);
                if let Some(i) = modeled {
                    minted[i].1 = None;
                }
                // Gone for good: no operation resolves it again.
                assert!(table.get(name).is_none());
                assert!(table.get_mut(name).is_none());
                assert!(table.remove(name).is_none());
            }
            4 => {
                let from = usize::from(arg) % (SLOTS + 2);
                let mut last = None;
                for (slot, n, entry) in table.iter_from_slot_index(from) {
                    assert!(slot >= from && slot < SLOTS);
                    assert!(last.is_none_or(|l| l < slot), "slots not ascending");
                    last = Some(slot);
                    assert_eq!(n.to_bits(), entry.0, "entry holds a different name");
                }
            }
            _ => {
                // Three names from one byte, so repeats and dead names both come often.
                let bits = [target, pick(arg.rotate_left(2)), pick(arg.rotate_left(5))];
                let resolves = |b: u64| minted.iter().any(|(m, v)| *m == b && v.is_some());
                let first_dead = bits.iter().position(|b| !resolves(*b));
                let outcome = table
                    .get_disjoint_mut(bits.map(EntryName::from_bits))
                    .map(|entries| entries.map(|e| e.0));
                match outcome {
                    Err(GetDisjointMutError::UnresolvedName { position, .. }) => {
                        assert_eq!(
                            Some(position),
                            first_dead,
                            "the position is not the first dead name"
                        );
                    }
                    Err(GetDisjointMutError::RepeatedName { first, second, .. }) => {
                        assert_eq!(first_dead, None, "a repeat outranked a dead name");
                        assert!(first < second && second < 3);
                        assert_eq!(
                            bits[first], bits[second],
                            "the positions hold different names"
                        );
                    }
                    Err(_) => unreachable!("a cause this target does not know"),
                    Ok(held) => {
                        assert_eq!(first_dead, None, "a dead name was borrowed");
                        assert_eq!(held, bits, "an entry holds another name");
                        assert!(bits[0] != bits[1] && bits[0] != bits[2] && bits[1] != bits[2]);
                    }
                }
            }
        }

        // Invariants after every operation.
        let walked: Vec<(u64, u32)> = table.iter().map(|(n, e)| (n.to_bits(), e.1)).collect();
        assert_eq!(table.len(), walked.len(), "len differs from the walk");
        assert_eq!(table.is_empty(), walked.is_empty());
        let modeled_live: Vec<(u64, u32)> = minted
            .iter()
            .filter_map(|(bits, v)| v.map(|v| (*bits, v)))
            .collect();
        assert_eq!(
            table.len(),
            modeled_live.len(),
            "len differs from the model"
        );
        let mut names: Vec<u64> = walked.iter().map(|w| w.0).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), walked.len(), "two live entries share a name");
        for (bits, value) in &modeled_live {
            let entry = table
                .get(EntryName::from_bits(*bits))
                .expect("live name lost");
            assert_eq!((entry.0, entry.1), (*bits, *value));
        }
        for (bits, v) in &minted {
            if v.is_none() {
                assert!(
                    table.get(EntryName::from_bits(*bits)).is_none(),
                    "removed name resolves"
                );
            }
        }
    }
});
