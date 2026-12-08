//! Fuzz `Table` with an arbitrary sequence of operations, checked against a plain model.
//!
//! Each input byte pair is one operation: insert (by value or by closure), get, get_mut, remove,
//! iter_from_slot_index, get_disjoint_mut over three keys, drain stopped after any
//! number of entries, or extract_if with a test that accepts a third of the values, aimed at a key the table minted
//! earlier (live or removed) or at an arbitrary word from the input. A refused insert must hand
//! back what it was given, and a refused borrow must point at the keys that caused it. After
//! every operation the target holds the table to what the proofs promise: a removed key never
//! resolves again, the live keys are distinct, an entry holds the key it was minted with, and
//! `len` equals the number of entries a walk finds and the number the model holds.

#![no_main]

use generational_table::{GetDisjointMutError, Key, Table};
use libfuzzer_sys::fuzz_target;

/// Few slots, so the table fills, empties and reuses slots within a short input.
const SLOTS: usize = 8;

fuzz_target!(|data: &[u8]| {
    let mut table: Table<(u64, u32), SLOTS> = Table::new();
    // Every key ever minted, with the value last stored under it, or `None` once removed.
    let mut minted: Vec<(u64, Option<u32>)> = Vec::new();
    let mut counter = 0_u32;

    let mut bytes = data.chunks_exact(2);
    for pair in &mut bytes {
        let (op, arg) = (pair[0] % 8, pair[1]);
        // The target of a lookup: a key minted before, or (high bit) a word taken from the input.
        let pick = |arg: u8| {
            if arg & 0x80 == 0 && !minted.is_empty() {
                minted[usize::from(arg) % minted.len()].0
            } else {
                u64::from(arg) | (u64::from(pair[0]) << 32)
            }
        };
        let target = pick(arg);
        let key = Key::from_bits(target);
        let modeled = minted.iter().position(|(bits, _)| *bits == target);
        let live = modeled.and_then(|i| minted[i].1);

        match op {
            0 => {
                counter = counter.wrapping_add(1);
                let value = counter;
                let before = table.len();
                // Low bit clear: insert a value made before the key, and write the key in after.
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
                        .insert_with_key(|n| (n.to_bits(), value))
                        .map_err(|refused| {
                            let f = refused.into_inner();
                            assert_eq!(f(key).1, value, "refused, handing back another closure");
                        })
                };
                match inserted {
                    Ok(new) => {
                        assert_eq!(table.len(), before + 1);
                        assert!(
                            !minted.iter().any(|(bits, _)| *bits == new.to_bits()),
                            "a key was minted twice"
                        );
                        let entry = table.get_mut(new).expect("a key just minted resolves");
                        assert_eq!(entry.1, value, "the new key reaches another value");
                        if arg & 1 == 0 {
                            entry.0 = new.to_bits();
                        }
                        minted.push((new.to_bits(), Some(value)));
                    }
                    Err(()) => assert_eq!(before, SLOTS, "refused with a free slot"),
                }
            }
            1 => {
                let got = table.get(key).map(|e| e.1);
                assert_eq!(got, live);
            }
            2 => {
                if let Some(entry) = table.get_mut(key) {
                    assert_eq!(Some(entry.1), live);
                    counter = counter.wrapping_add(1);
                    entry.1 = counter;
                    minted[modeled.unwrap()].1 = Some(counter);
                } else {
                    assert_eq!(live, None);
                }
            }
            3 => {
                let removed = table.remove(key).map(|e| e.1);
                assert_eq!(removed, live);
                if let Some(i) = modeled {
                    minted[i].1 = None;
                }
                // Gone for good: no operation resolves it again.
                assert!(table.get(key).is_none());
                assert!(table.get_mut(key).is_none());
                assert!(table.remove(key).is_none());
            }
            4 => {
                let from = usize::from(arg) % (SLOTS + 2);
                let mut last = None;
                for (slot, n, entry) in table.iter_from_slot_index(from) {
                    assert!(slot >= from && slot < SLOTS);
                    assert!(last.is_none_or(|l| l < slot), "slots not ascending");
                    last = Some(slot);
                    assert_eq!(n.to_bits(), entry.0, "entry holds a different key");
                }
            }
            5 => {
                // Three keys from one byte, so repeats and dead keys both come often.
                let bits = [target, pick(arg.rotate_left(2)), pick(arg.rotate_left(5))];
                let resolves = |b: u64| minted.iter().any(|(m, v)| *m == b && v.is_some());
                let first_dead = bits.iter().position(|b| !resolves(*b));
                let outcome = table
                    .get_disjoint_mut(bits.map(Key::from_bits))
                    .map(|entries| entries.map(|e| e.0));
                match outcome {
                    Err(GetDisjointMutError::UnresolvedName { position, .. }) => {
                        assert_eq!(
                            Some(position),
                            first_dead,
                            "the position is not the first dead key"
                        );
                    }
                    Err(GetDisjointMutError::RepeatedName { first, second, .. }) => {
                        assert_eq!(first_dead, None, "a repeat outranked a dead key");
                        assert!(first < second && second < 3);
                        assert_eq!(
                            bits[first], bits[second],
                            "the positions hold different keys"
                        );
                    }
                    Err(_) => unreachable!("a cause this target does not know"),
                    Ok(held) => {
                        assert_eq!(first_dead, None, "a dead key was borrowed");
                        assert_eq!(held, bits, "an entry holds another key");
                        assert!(bits[0] != bits[1] && bits[0] != bits[2] && bits[1] != bits[2]);
                    }
                }
            }
            6 => {
                // A drain stopped after `arg % 4` entries: it yields live entries under their own
                // keys in ascending slot order, and once dropped the table is empty and every key
                // it held is dead.
                let mut last = None;
                let mut walk = table.drain();
                for _ in 0..usize::from(arg) % 4 {
                    let Some((key, entry)) = walk.next() else {
                        break;
                    };
                    let bits = key.to_bits();
                    assert!(
                        last.is_none_or(|l| l < bits & 0xffff_ffff),
                        "slots not ascending"
                    );
                    last = Some(bits & 0xffff_ffff);
                    assert_eq!(entry.0, bits, "entry holds a different key");
                    let i = minted
                        .iter()
                        .position(|(m, _)| *m == bits)
                        .expect("unminted key");
                    assert_eq!(
                        minted[i].1,
                        Some(entry.1),
                        "drained a dead or changed entry"
                    );
                    minted[i].1 = None;
                }
                drop(walk);
                assert!(table.is_empty(), "a dropped drain left entries");
                for (_, v) in &mut minted {
                    *v = None;
                }
            }
            _ => {
                // An extraction of the values congruent to `arg % 3`, run to the end when the
                // second-highest bit is set and stopped after one entry otherwise. It yields
                // live matching entries under their own keys, and touches no other.
                let residue = u32::from(arg) % 3;
                let mut walk = table.extract_if(|_, entry| entry.1 % 3 == residue);
                let mut yielded = Vec::new();
                while let Some((key, entry)) = walk.next() {
                    yielded.push((key.to_bits(), entry));
                    if arg & 0x40 == 0 {
                        break;
                    }
                }
                drop(walk);
                let want = |v: Option<u32>| v.is_some_and(|v| v % 3 == residue);
                if arg & 0x40 != 0 {
                    let expected = minted.iter().filter(|(_, v)| want(*v)).count();
                    assert_eq!(yielded.len(), expected, "a full extraction missed entries");
                } else {
                    assert!(yielded.len() <= 1);
                }
                for (bits, entry) in yielded {
                    assert_eq!(entry.0, bits, "entry holds a different key");
                    let i = minted
                        .iter()
                        .position(|(m, _)| *m == bits)
                        .expect("unminted key");
                    assert_eq!(
                        minted[i].1,
                        Some(entry.1),
                        "extracted a dead or changed entry"
                    );
                    assert!(want(minted[i].1), "extracted an entry the test refused");
                    minted[i].1 = None;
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
        let mut keys: Vec<u64> = walked.iter().map(|w| w.0).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), walked.len(), "two live entries share a key");
        for (bits, value) in &modeled_live {
            let entry = table.get(Key::from_bits(*bits)).expect("live key lost");
            assert_eq!((entry.0, entry.1), (*bits, *value));
        }
        for (bits, v) in &minted {
            if v.is_none() {
                assert!(
                    table.get(Key::from_bits(*bits)).is_none(),
                    "removed key resolves"
                );
            }
        }
    }
});
