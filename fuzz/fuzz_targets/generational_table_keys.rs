//! Fuzz `Table` lookups with arbitrary 64-bit words as keys.
//!
//! The first byte sets how many entries to insert and the next how many to remove again, so the
//! table holds live, removed and never-minted slots. Every following eight bytes are a word turned
//! into a key with `Key::from_bits`. A word the table never minted must resolve to nothing
//! or to its own entry, never to another one, and a word that resolved must remove to exactly the
//! entry it showed and never resolve again.

#![no_main]

use generational_table::{Key, Table};
use libfuzzer_sys::fuzz_target;

const SLOTS: usize = 16;

fuzz_target!(|data: &[u8]| {
    let Some((&inserts, rest)) = data.split_first() else {
        return;
    };
    let Some((&removals, rest)) = rest.split_first() else {
        return;
    };
    let mut table: Table<u64, SLOTS> = Table::new();
    let mut minted = Vec::new();
    for _ in 0..inserts % 20 {
        if let Ok(key) = table.insert_with_key(|n| n.to_bits()) {
            minted.push(key);
        }
    }
    for i in 0..usize::from(removals % 20) {
        if let Some(&key) = minted.get(i * 3 % minted.len().max(1)) {
            table.remove(key);
        }
    }

    for word in rest.chunks_exact(8) {
        let bits = u64::from_le_bytes(word.try_into().unwrap());
        let key = Key::from_bits(bits);
        let len = table.len();
        match table.get(key).copied() {
            None => {
                assert!(table.get_mut(key).is_none());
                assert!(table.remove(key).is_none());
                assert_eq!(table.len(), len);
            }
            Some(own) => {
                assert_eq!(own, bits, "a word resolved to another entry");
                assert_eq!(table.remove(key), Some(bits));
                assert_eq!(table.len(), len - 1);
                assert!(table.get(key).is_none(), "a removed key resolved again");
            }
        }
        assert_eq!(table.len(), table.iter().count());
        assert_eq!(table.len(), table.iter_from_slot_index(0).count());
    }
});
