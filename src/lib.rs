//! A fixed-capacity generational table: keys that die with the entries they were minted for. A key is an
//! [`Key<T>`], which is one `u64` word and carries the table's entry type, so a key minted
//! by a table of one entry type cannot be handed to a table of another. A
//! removal bumps the slot's generation, so a stale key is `None` forever, slot reused or not
//! (proved below). Slots are reused, so the table stays a fixed array, while a stale key is
//! neither a dangling reference nor somebody else's entry. Game engines call it a slotmap.
//!
//! ```
//! use generational_table::{Key, Table};
//!
//! let mut sessions: Table<&str, 4> = Table::new();
//! let alice = sessions.insert("alice").unwrap();
//! sessions.remove(alice);
//! let bob = sessions.insert("bob").unwrap(); // takes the slot Alice left
//! assert_eq!(sessions.get(alice), None, "a stale key reaches nothing");
//! // A key crosses a boundary as a plain word and comes back.
//! assert_eq!(sessions.get(Key::from_bits(bob.to_bits())), Some(&"bob"));
//! ```
//!
//! # Limits
//!
//! - `N` is between 1 and `u32::MAX`; [`Table::new`] refuses any other `N` at compile time.
//! - The table is an array of `N` slots held inline, so a large table built as a local sits on the
//!   stack. Put a large one in a `static`, which `new`, a `const fn`, can initialize.
//! - Capacity is fixed: a full table refuses an insert with an [`InsertError`] that holds the value.
//! - Generations are 32-bit and never wrap. A slot whose generation reaches `u32::MAX` retires:
//!   it is never filled again, so the table's capacity shrinks by one. A slot retires only after
//!   2^32 - 1 occupants of that slot; a loop of nothing but one insert and one remove, about 8
//!   nanoseconds a cycle (`cargo bench`, a 2.1 gigahertz server core), gets there in about half a
//!   minute. A table whose every slot has retired refuses every insert for good.
//! - Insert takes the lowest free slot, scanning up from a cursor no free slot sits below: no
//!   scan to refill a slot a removal just freed, O(N) at worst. `get` and `get_mut` are O(1).
//!
//! # Traits
//!
//! `Table<T, N>` implements `Clone` when `T: Clone`, `Debug` when `T: Debug`, and `IntoIterator`
//! by shared reference, by mutable reference and by value, each yielding a live entry with its
//! key. It has no `Default` beyond [`Table::new`]'s empty table, no `PartialEq` and no `Hash`.
//! `Key<T>` implements `Clone`, `Copy`, `PartialEq`, `Eq`, `PartialOrd`, `Ord`, `Hash` and
//! `Debug` for every `T`, and no `Default`: every `u64` is a key, so none is the default.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

use core::cmp::Ordering;
use core::fmt;
use core::hash::{Hash, Hasher};
use core::marker::PhantomData;

mod iter;

pub use iter::{Drain, ExtractIf, IntoIter, Iter, IterFromSlotIndex, IterMut, Values, ValuesMut};

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExample;

/// The key of an entry in a [`Table`] whose entries are of type `T`, held in one `u64` word.
///
/// The type parameter is the whole point. Two tables of different entry types mint keys of
/// different types, so the compiler refuses a key from one where the other's is expected. Two
/// tables of the *same* entry type share a key type; a caller that keeps two such tables apart
/// gives each its own entry type (a one-field wrapper is enough).
///
/// `T` is only a tag. The key holds no `T` and needs nothing of it: `Copy`, `Clone`, `PartialEq`,
/// `Eq`, `PartialOrd`, `Ord`, `Hash` and `Debug` hold for every `T`, implemented by hand because a
/// derive would demand them of `T`, and `Send` and `Sync` hold for every `T` because the marker is
/// `PhantomData<fn() -> T>`.
///
/// [`from_bits`](Self::from_bits) and [`to_bits`](Self::to_bits) cross a boundary that carries a
/// plain word, such as a syscall register. The word carries three promises, and only these:
///
/// 1. `Key::from_bits(key.to_bits())` is the same key, within semver-compatible versions
///    of this crate: a word written by one release reads back as the same key in a compatible
///    one.
/// 2. `from_bits` accepts every `u64`, and a word no table minted resolves to nothing, which
///    `a_key_the_table_never_minted_resolves_to_nothing` proves. So a key is a claim the table
///    checks at every use, never a reference it trusts.
/// 3. [`NEVER_MINTED`](Self::NEVER_MINTED) is the word `u64::MAX`, and no table ever mints it, so
///    a caller may store it as "no entry".
///
/// How a key is packed into its word, and which word any particular insert receives, is
/// unspecified and may change between incompatible releases. A caller treats the word as opaque.
///
/// The slot is checked whole on every target. On a target whose `usize` is narrower than 32 bits, a
/// key whose slot that `usize` cannot hold resolves to nothing; its high bits are never dropped
/// to reach a lower slot.
///
/// ```compile_fail,E0308
/// use generational_table::Table;
///
/// let mut threads: Table<&str, 4> = Table::new();
/// let mut counts: Table<u32, 4> = Table::new();
/// let thread = threads.insert_with_key(|_| "boot").unwrap();
/// // A thread's key is not a count's key: this does not compile.
/// counts.get(thread);
/// ```
#[doc(alias = "generational index")]
#[doc(alias = "slotmap key")]
pub struct Key<T> {
    bits: u64,
    entry: PhantomData<fn() -> T>,
}

impl<T> Key<T> {
    /// The key no table mints, for a caller that stores "no entry" in a key-sized field. Its
    /// word is `u64::MAX`, and no table ever mints it.
    // Why it is never minted, in today's packing (not promised): its generation half is
    // `u32::MAX`, and a slot at that generation is retired and never filled again, so no live
    // entry carries it; and its slot half is `u32::MAX`, which no table has, because
    // `Table::new` refuses `N` above `u32::MAX`. Either fact alone keeps it unminted.
    pub const NEVER_MINTED: Self = Self::from_bits(u64::MAX);

    /// The key's word, for a boundary that carries a plain `u64`: a syscall register, an atomic.
    /// [`from_bits`](Self::from_bits) of the result is this key again, within semver-compatible
    /// versions of this crate. How the key is packed into the word is unspecified.
    ///
    /// ```
    /// use generational_table::{Key, Table};
    ///
    /// let mut t: Table<char, 4> = Table::new();
    /// t.insert('a').unwrap();
    /// let b = t.insert('b').unwrap();
    /// assert_eq!(Key::from_bits(b.to_bits()), b);
    /// assert_eq!(Key::<char>::NEVER_MINTED.to_bits(), u64::MAX);
    /// ```
    #[inline(always)]
    pub const fn to_bits(self) -> u64 {
        self.bits
    }

    /// The key a word spells. Total: every `u64` is a key, and one the table never minted
    /// resolves to nothing.
    ///
    /// ```
    /// use generational_table::{Key, Table};
    ///
    /// let mut t: Table<char, 4> = Table::new();
    /// let a = t.insert('a').unwrap();
    /// // A word that came back across a boundary leads to the entry again.
    /// let word = a.to_bits();
    /// assert_eq!(t.get(Key::from_bits(word)), Some(&'a'));
    /// // A word the table never minted leads to nothing.
    /// assert_eq!(t.get(Key::from_bits(0x1234_5678_9abc)), None);
    /// ```
    #[inline(always)]
    pub const fn from_bits(bits: u64) -> Self {
        Self {
            bits,
            entry: PhantomData,
        }
    }

    /// The key of `slot` at `generation`: the generation in the high 32 bits, the slot in the low.
    const fn new(slot: usize, generation: u32) -> Self {
        Self::from_bits(((generation as u64) << 32) | slot as u64)
    }
}

impl<T> Clone for Key<T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Key<T> {}

impl<T> PartialEq for Key<T> {
    #[inline(always)]
    fn eq(&self, other: &Self) -> bool {
        self.bits == other.bits
    }
}

impl<T> Eq for Key<T> {}

/// A total order that agrees with `==`. The order exists so a key can key a `BTreeMap` or sort.
/// Which of two keys sorts first is unspecified and may change between incompatible releases,
/// and it carries no meaning about insertion time: a key below another may belong to the newer
/// entry.
impl<T> PartialOrd for Key<T> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The total order the `PartialOrd` implementation states.
impl<T> Ord for Key<T> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.bits.cmp(&other.bits)
    }
}

impl<T> Hash for Key<T> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.bits.hash(state);
    }
}

/// Prints the generation and the slot, the two things a reader of a key wants.
impl<T> fmt::Debug for Key<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Key")
            .field("generation", &(self.bits >> 32))
            .field("slot", &(self.bits & 0xffff_ffff))
            .finish()
    }
}

/// The refusal of an insert into a table with no free slot: every slot is live or retired. It holds
/// what the insert was given and hands it back through [`into_inner`](Self::into_inner), so a
/// refused value is never dropped behind the caller's back.
///
/// [`Table::insert`] refuses with `InsertError<T>`, holding the value. [`Table::insert_with_key`]
/// refuses with `InsertError<F>`, holding the closure it never called, so whatever the closure
/// captured survives the refusal too.
///
/// `Debug`, `Display` and `core::error::Error` hold for every `T` and never print the value, so a
/// caller can pass the refusal up with `?`. Into a `Box<dyn Error>`, `?` also needs `T: 'static`,
/// as the box may outlive any borrow: a refusal holding a borrowed value, or a closure that
/// borrows, has to be mapped first, with `into_inner` or into an error of the caller's own.
/// `Clone`, `PartialEq` and `Eq` hold when `T` has them, and `Send` and `Sync` exactly when `T`
/// has them.
///
/// ```
/// use generational_table::Table;
///
/// let mut t: Table<String, 1> = Table::new();
/// t.insert("kept".to_string()).unwrap();
/// let refused = t.insert("refused".to_string()).unwrap_err();
/// assert_eq!(refused.to_string(), "the table has no free slot");
/// // The value comes back whole.
/// assert_eq!(refused.into_inner(), "refused");
///
/// // An owned value is `'static`, so `?` boxes its refusal.
/// fn store(t: &mut Table<String, 1>) -> Result<(), Box<dyn std::error::Error>> {
///     t.insert("another".to_string())?;
///     Ok(())
/// }
/// assert!(store(&mut t).is_err());
/// ```
#[derive(Clone, PartialEq, Eq)]
pub struct InsertError<T> {
    refused: T,
}

impl<T> InsertError<T> {
    const fn new(refused: T) -> Self {
        Self { refused }
    }

    /// What the refused insert was given: the value [`Table::insert`] did not store, or the
    /// closure [`Table::insert_with_key`] did not call.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<Vec<u8>, 1> = Table::new();
    /// t.insert(vec![1]).unwrap();
    /// let buffer = vec![2, 3];
    /// let back = t.insert(buffer).map_err(|refused| refused.into_inner());
    /// assert_eq!(back, Err(vec![2, 3]));
    /// ```
    pub fn into_inner(self) -> T {
        self.refused
    }
}

/// Prints `InsertError { .. }` for every `T`, never the refused value, so it holds where `T` has no
/// `Debug`.
impl<T> fmt::Debug for InsertError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InsertError").finish_non_exhaustive()
    }
}

impl<T> fmt::Display for InsertError<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the table has no free slot")
    }
}

impl<T> core::error::Error for InsertError<T> {}

/// The refusal of [`Table::get_disjoint_mut`], one variant for each cause, as the standard
/// library's `GetDisjointMutError` has for a slice.
///
/// ```
/// use generational_table::{GetDisjointMutError, Table};
///
/// let mut t: Table<u32, 4> = Table::new();
/// let a = t.insert(1).unwrap();
/// let b = t.insert(2).unwrap();
/// let repeated = t.get_disjoint_mut([b, a, a]).unwrap_err();
/// assert!(matches!(repeated, GetDisjointMutError::RepeatedName { first: 1, second: 2, .. }));
/// t.remove(b);
/// let refused = t.get_disjoint_mut([a, b]).unwrap_err();
/// assert!(matches!(refused, GetDisjointMutError::UnresolvedName { position: 1, .. }));
/// assert_eq!(refused.to_string(), "a key resolves to no entry");
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum GetDisjointMutError {
    /// A key resolves to no entry: its entry was removed, it belongs to a previous occupant of the
    /// slot, or the table never minted it. The table cannot tell these apart, as
    /// [`get`](Table::get) cannot.
    #[non_exhaustive]
    UnresolvedName {
        /// The unresolved key's index in the `keys` array the caller passed.
        position: usize,
    },
    /// Two of the keys are the same key, which would borrow one entry mutably twice.
    #[non_exhaustive]
    RepeatedName {
        /// The index of the earlier of the two keys in the `keys` array the caller passed.
        first: usize,
        /// The index of the later of the two, always greater than `first`.
        second: usize,
    },
}

impl fmt::Display for GetDisjointMutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnresolvedName { .. } => "a key resolves to no entry",
            Self::RepeatedName { .. } => "a key repeats",
        })
    }
}

impl core::error::Error for GetDisjointMutError {}

/// A fixed-capacity table whose entries are keyed by [`Key<T>`].
///
/// # Examples
///
/// A key is a slot index plus a generation, so a key never refers to a later occupant of the
/// same slot. That is the property worth showing:
///
/// ```
/// use generational_table::Table;
///
/// let mut t: Table<&str, 4> = Table::new();
/// let a = t.insert_with_key(|_key| "first").unwrap();
/// assert_eq!(t.get(a), Some(&"first"));
/// assert_eq!(t.len(), 1);
///
/// // Remove it, then fill the same slot again.
/// assert_eq!(t.remove(a), Some("first"));
/// let b = t.insert_with_key(|_key| "second").unwrap();
///
/// // The old key does NOT resolve to the new occupant.
/// assert_ne!(a, b);
/// assert_eq!(t.get(a), None);
/// assert_eq!(t.get(b), Some(&"second"));
/// ```
///
/// # Traits
///
/// `Clone` needs `T: Clone`. A clone holds the same entries in the same slots at the same
/// generations, so every key that resolves in the original resolves to a clone of the same entry
/// in the copy, and every dead key stays dead. The two tables then evolve apart. `Debug` needs
/// `T: Debug`; see its implementation for the format.
#[derive(Clone)]
pub struct Table<T, const N: usize> {
    slots: [Option<T>; N],
    /// The current generation of each slot: the one a live occupant's key carries, and the one
    /// the *next* occupant's key will carry after a bump. Survives the occupant on purpose. It
    /// only rises, and [`RETIRED`](Self::RETIRED) marks a slot that is never filled again, so no
    /// live key ever carries it.
    generations: [u32; N],
    /// Live-entry count, maintained so `len` is O(1).
    live: usize,
    /// One past the highest live slot. Every slot at or above it is `None`, so a walk bounded by
    /// it sees every live entry and costs what the table holds rather than `N`. First-fit insert
    /// keeps it near [`len`](Self::len), and [`remove`](Self::remove) brings it down in amortized
    /// O(1): a step down happens at most once per slot that was filled and freed.
    top: usize,
    /// Where the next insert's scan starts. No slot below it is free to take: each is live or
    /// retired. Insert moves it past the slot it fills, and remove brings it down to the slot it
    /// frees, so the scan finds the same first free slot a scan from 0 would, without reading the
    /// full slots below it.
    scan_from: usize,
}

impl<T, const N: usize> Table<T, N> {
    /// An empty table: every slot free, every generation at 0.
    ///
    /// `new` is a `const fn`, so a table can fill a `static` and never touch the stack.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// static EMPTY: Table<u64, 1024> = Table::new();
    /// assert!(EMPTY.is_empty());
    ///
    /// let mut local: Table<&str, 8> = Table::new();
    /// assert!(local.insert("first").is_ok());
    /// ```
    ///
    /// `N` of 0 does not compile:
    ///
    /// ```compile_fail
    /// let t: generational_table::Table<u8, 0> = generational_table::Table::new();
    /// ```
    pub const fn new() -> Self {
        // A compile-time guard on the packing: slots must fit in the low 32 bits.
        const { assert!(N > 0 && N <= u32::MAX as usize) };
        Self {
            slots: [const { None }; N],
            generations: [0; N],
            live: 0,
            top: 0,
            scan_from: 0,
        }
    }

    /// The generation a slot saturates at. A slot there is retired: insert passes over it, so no
    /// key is ever minted with this generation and a removed key can never come back.
    const RETIRED: u32 = u32::MAX;

    const fn key(slot: usize, generation: u32) -> Key<T> {
        Key::new(slot, generation)
    }

    /// The slot and the generation a key spells, each as the 32 bits it holds. The slot stays a
    /// `u32` here because a `usize` narrower than 32 bits cannot hold every slot a word spells.
    #[inline(always)]
    const fn unpack(key: Key<T>) -> (u32, u32) {
        let bits = key.to_bits();
        (bits as u32, (bits >> 32) as u32)
    }

    /// Insert `value` and return its key.
    /// [`insert_with_key`](Self::insert_with_key) builds the value only once a slot is found,
    /// and hands the entry its own key.
    ///
    /// # Errors
    ///
    /// [`InsertError`] if every slot is live or retired. The caller observes no change: every
    /// entry and key stays as it was, and the error hands `value` back through
    /// [`into_inner`](InsertError::into_inner).
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<&str, 1> = Table::new();
    /// let a = t.insert("a").unwrap();
    /// assert_eq!(t.get(a), Some(&"a"));
    /// let refused = t.insert("b").unwrap_err();
    /// assert_eq!(refused.into_inner(), "b", "a full table hands the value back");
    /// ```
    pub fn insert(&mut self, value: T) -> Result<Key<T>, InsertError<T>> {
        match self.free_slot() {
            Some(slot) => Ok(self.occupy(slot, value)),
            None => Err(InsertError::new(value)),
        }
    }

    /// Insert, minting the entry's key first so the entry can carry it: `f` receives the key
    /// and returns the value to store.
    ///
    /// # Errors
    ///
    /// [`InsertError`] if every slot is live or retired. `f` is never called, the caller observes
    /// no change to any entry or key, and the error hands `f` back through
    /// [`into_inner`](InsertError::into_inner), with whatever it captured.
    ///
    /// # Examples
    ///
    /// The table is fixed-size, so a full one refuses rather than allocating:
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<u32, 2> = Table::new();
    /// assert!(t.insert_with_key(|_| 1).is_ok());
    /// assert!(t.insert_with_key(|_| 2).is_ok());
    /// assert!(t.insert_with_key(|_| 3).is_err(), "a full table refuses");
    /// ```
    pub fn insert_with_key<F>(&mut self, f: F) -> Result<Key<T>, InsertError<F>>
    where
        F: FnOnce(Key<T>) -> T,
    {
        let Some(slot) = self.free_slot() else {
            return Err(InsertError::new(f));
        };
        // The closure runs before the table changes, so a closure that panics leaves it whole.
        let value = f(Self::key(slot, self.generations[slot]));
        Ok(self.occupy(slot, value))
    }

    /// The lowest slot an insert may fill, found by scanning up from the cursor. `None` when every
    /// slot is live or retired, and then the cursor parks at `N`, so the next refusal reads no slot.
    fn free_slot(&mut self) -> Option<usize> {
        let found = self
            .slots
            .iter()
            .zip(&self.generations)
            .enumerate()
            .skip(self.scan_from)
            .find_map(|(slot, (s, &g))| (s.is_none() && g != Self::RETIRED).then_some(slot));
        if found.is_none() {
            // Every slot from the cursor on is live or retired, as every slot below it already is.
            self.scan_from = N;
        }
        found
    }

    /// Store `value` in `slot`, which [`free_slot`](Self::free_slot) just found, and return its key.
    fn occupy(&mut self, slot: usize, value: T) -> Key<T> {
        let key = Self::key(slot, self.generations[slot]);
        self.slots[slot] = Some(value);
        self.live += 1;
        self.scan_from = slot + 1;
        // First-fit, so the free slot found is at most `top`, and this is the only way `top` grows.
        if slot >= self.top {
            self.top = slot + 1;
        }
        key
    }

    /// The validated slot index behind a key, or `None` exactly when the key is dead or
    /// garbage. This is the first half of every lookup: `get`, `get_mut` and `remove` are built
    /// on it, so every harness that proves a stale key never resolves proves it for this too.
    #[inline(always)]
    fn slot_index(&self, key: Key<T>) -> Option<usize> {
        let (slot, generation) = Self::unpack(key);
        // A slot the target's `usize` cannot hold is no slot of any table there, so it resolves to
        // nothing rather than truncating onto a low slot that some live entry may hold. A `usize` of
        // 32 bits or more holds every `u32`, so there the widening is lossless and needs no check.
        #[cfg(any(target_pointer_width = "32", target_pointer_width = "64"))]
        let slot = slot as usize;
        #[cfg(not(any(target_pointer_width = "32", target_pointer_width = "64")))]
        let slot = usize::try_from(slot).ok()?;
        if *self.generations.get(slot)? != generation {
            return None;
        }
        self.slots[slot].as_ref()?;
        Some(slot)
    }

    /// Resolve a key. `None` for a key whose entry was removed (however long ago), a key from
    /// a previous occupant of the slot, or garbage. Never the wrong entry.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<&str, 4> = Table::new();
    /// let a = t.insert("a").unwrap();
    /// assert_eq!(t.get(a), Some(&"a"));
    /// t.remove(a);
    /// assert_eq!(t.get(a), None);
    /// ```
    #[inline(always)]
    pub fn get(&self, key: Key<T>) -> Option<&T> {
        let slot = self.slot_index(key)?;
        self.slots[slot].as_ref()
    }

    /// Whether `key` resolves to a live entry: [`get`](Self::get) without the reference. `false`
    /// for a removed key, a key from a previous occupant of the slot, or garbage.
    ///
    /// ```
    /// use generational_table::{Key, Table};
    ///
    /// let mut t: Table<u8, 4> = Table::new();
    /// let a = t.insert(1).unwrap();
    /// assert!(t.contains_key(a));
    /// assert!(!t.contains_key(Key::NEVER_MINTED));
    /// t.remove(a);
    /// assert!(!t.contains_key(a));
    /// ```
    pub fn contains_key(&self, key: Key<T>) -> bool {
        self.slot_index(key).is_some()
    }

    /// [`get`](Self::get), mutably.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut counters: Table<u32, 4> = Table::new();
    /// let hits = counters.insert(0).unwrap();
    /// *counters.get_mut(hits).unwrap() += 1;
    /// assert_eq!(counters.get(hits), Some(&1));
    /// ```
    #[inline(always)]
    pub fn get_mut(&mut self, key: Key<T>) -> Option<&mut T> {
        let slot = self.slot_index(key)?;
        self.slots[slot].as_mut()
    }

    /// [`get_mut`](Self::get_mut) for several keys at once: a mutable reference to each entry, in
    /// the order of `keys`. The cost grows with `M`, not with `N`: the keys are sorted by slot,
    /// with no allocation, and the table is split once between each pair.
    ///
    /// # Errors
    ///
    /// - [`GetDisjointMutError::UnresolvedName`] if any key resolves to no entry, with the index
    ///   in `keys` of the first such key. It is checked first, so a dead key given twice is
    ///   refused as dead.
    /// - [`GetDisjointMutError::RepeatedName`] if every key resolves and two are the same key,
    ///   with the indices in `keys` of the two. When more than one key repeats, which pair is
    ///   reported is not specified.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut accounts: Table<u32, 4> = Table::new();
    /// let alice = accounts.insert(100).unwrap();
    /// let bob = accounts.insert(20).unwrap();
    ///
    /// // Move 30 from Alice to Bob, holding both entries at once.
    /// let [from, to] = accounts.get_disjoint_mut([alice, bob]).unwrap();
    /// *from -= 30;
    /// *to += 30;
    /// assert_eq!((accounts.get(alice), accounts.get(bob)), (Some(&70), Some(&50)));
    ///
    /// // The same key twice is refused, as is a dead key.
    /// assert!(accounts.get_disjoint_mut([alice, alice]).is_err());
    /// accounts.remove(bob);
    /// assert!(accounts.get_disjoint_mut([alice, bob]).is_err());
    /// ```
    pub fn get_disjoint_mut<const M: usize>(
        &mut self,
        keys: [Key<T>; M],
    ) -> Result<[&mut T; M], GetDisjointMutError> {
        // Each key's slot beside its position in `keys`, sorted by slot, so a repeat sits next to
        // its twin and the slots can be split off the table from the low end up.
        let mut slots = [(0, 0); M];
        for (position, key) in keys.into_iter().enumerate() {
            let slot = self
                .slot_index(key)
                .ok_or(GetDisjointMutError::UnresolvedName { position })?;
            slots[position] = (slot, position);
        }
        // The positions differ, so a twin with the same slot sorts after the earlier position.
        slots.sort_unstable();
        if let Some(pair) = slots.windows(2).find(|pair| pair[0].0 == pair[1].0) {
            return Err(GetDisjointMutError::RepeatedName {
                first: pair[0].1,
                second: pair[1].1,
            });
        }
        let mut found: [Option<&mut T>; M] = [const { None }; M];
        let mut rest: &mut [Option<T>] = &mut self.slots;
        let mut first_in_rest = 0;
        for (slot, position) in slots {
            // Every slot resolved and the slots rise strictly, so the split always finds one.
            let (entry, tail) = core::mem::take(&mut rest)[slot - first_in_rest..]
                .split_first_mut()
                .expect("a resolved slot above the last one split lies in the rest");
            found[position] = entry.as_mut();
            rest = tail;
            first_in_rest = slot + 1;
        }
        // Every slot resolved above, so every position holds its entry.
        Ok(found.map(|entry| entry.expect("a slot that resolved holds its entry")))
    }

    /// Remove and return the entry, bumping the slot's generation: from this moment `key` (and
    /// every copy of it, wherever it is held) resolves to `None`, forever. The bump saturates, so
    /// the occupant at `RETIRED - 1` leaves its slot retired rather than wrapping it to 0.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<String, 4> = Table::new();
    /// let a = t.insert("a".to_string()).unwrap();
    /// let copy = a;
    /// assert_eq!(t.remove(a).as_deref(), Some("a"));
    /// assert_eq!(t.remove(copy), None, "every copy of the key died with the entry");
    /// ```
    pub fn remove(&mut self, key: Key<T>) -> Option<T> {
        let slot = self.slot_index(key)?;
        let value = self.slots[slot].take()?;
        self.generations[slot] = self.generations[slot].saturating_add(1);
        self.live -= 1;
        self.scan_from = self.scan_from.min(slot);
        // Removing anything below the top leaves a hole, which costs a walk nothing to skip.
        // Removing the top one means the bound can come down, past however many holes are under it.
        if slot + 1 == self.top {
            // A `for` over `N`, not a `while`: CBMC cannot see `top <= N` from the field, so a
            // `while` unwinds without limit and the Kani harness never finishes. The `break` keeps
            // the cost amortized O(1).
            let mut top = self.top;
            for _ in 0..N {
                if top == 0 || self.slots[top - 1].is_some() {
                    break;
                }
                top -= 1;
            }
            self.top = top;
        }
        Some(value)
    }

    /// Remove every entry, bumping each occupied slot's generation as
    /// [`remove`](Self::remove) does: every key the table had minted resolves to `None` from this
    /// moment, and the next insert into a cleared slot mints a new key. Free slots keep their
    /// generations, and an occupant at the last generation leaves its slot retired. The cost is
    /// what the table held, not `N`.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<u32, 4> = Table::new();
    /// let a = t.insert(1).unwrap();
    /// t.clear();
    /// assert!(t.is_empty());
    /// assert_eq!(t.get(a), None);
    /// assert_ne!(t.insert(2).ok(), Some(a), "the cleared slot mints a new key");
    /// ```
    pub fn clear(&mut self) {
        let top = self.top;
        for (slot, generation) in self.slots.iter_mut().zip(&mut self.generations).take(top) {
            if let Some(value) = slot.take() {
                *generation = generation.saturating_add(1);
                self.live -= 1;
                // Dropped after the bookkeeping, so an entry whose drop panics leaves the count
                // and the generations true.
                drop(value);
            }
        }
        self.top = 0;
        self.scan_from = 0;
    }

    /// Keep only the entries `keep` accepts: `keep` sees each live entry once, in slot order, with
    /// its key, and every entry it answers `false` for is removed as [`remove`](Self::remove)
    /// removes it, so its key and every copy of it resolve to `None` from then on. `keep` may
    /// change an entry it keeps. The cost is what the table holds, not `N`.
    ///
    /// If `keep` panics, the entries it already refused are removed and the rest stay, and the
    /// table stays whole.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<u32, 8> = Table::new();
    /// let keys: Vec<_> = (1..=6).map(|v| t.insert(v).unwrap()).collect();
    /// t.retain(|_key, value| *value % 2 == 0);
    /// assert_eq!(t.values().copied().collect::<Vec<_>>(), [2, 4, 6]);
    /// assert_eq!(t.get(keys[0]), None, "a refused entry's key is dead");
    /// assert_eq!(t.get(keys[1]), Some(&2));
    /// ```
    pub fn retain(&mut self, mut keep: impl FnMut(Key<T>, &mut T) -> bool) {
        // A `for` over `N` with a `break`, as in `remove`, so CBMC sees the bound. `top` only comes
        // down as entries go, and every slot at or above it is free, so the walk misses nothing.
        for slot in 0..N {
            if slot >= self.top {
                break;
            }
            let key = Self::key(slot, self.generations[slot]);
            let Some(value) = self.slots[slot].as_mut() else {
                continue;
            };
            if !keep(key, value) {
                // `remove` keeps the count, the bound and the cursor true before the entry drops.
                drop(self.remove(key));
            }
        }
    }

    /// Remove every entry and yield each with its key, in slot order. This is
    /// [`HashMap::drain`](https://doc.rust-lang.org/std/collections/struct.HashMap.html#method.drain)
    /// for a table: each entry leaves as [`remove`](Self::remove) removes it, so its slot's
    /// generation goes up by one and its key, and every copy of it, resolves to `None` from the
    /// moment the walk yields it. The cost is what the table held, not `N`.
    ///
    /// Dropping the [`Drain`] before it ends removes every entry it has not reached, as
    /// [`clear`](Self::clear) does, and each of those slots moves one generation on too. Whatever
    /// the walk did or did not reach, the table is empty once it is gone, and every key the table
    /// had minted before the call resolves to `None`. If the walk is leaked with
    /// [`core::mem::forget`] instead, the entries it has not reached stay in the table, whole and
    /// reachable, and the table stays sound.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<u32, 4> = Table::new();
    /// let a = t.insert(1).unwrap();
    /// let b = t.insert(2).unwrap();
    /// let drained: Vec<_> = t.drain().collect();
    /// assert_eq!(drained, [(a, 1), (b, 2)]);
    /// assert!(t.is_empty());
    /// assert_eq!(t.get(a), None, "a drained key is dead");
    /// assert_ne!(t.insert(3).ok(), Some(a), "the slot mints a new key");
    ///
    /// // Dropping the walk early removes the rest.
    /// let c = t.insert(4).unwrap();
    /// t.drain().next();
    /// assert!(t.is_empty());
    /// assert_eq!(t.get(c), None);
    /// ```
    pub fn drain(&mut self) -> Drain<'_, T, N> {
        Drain::new(self)
    }

    /// Remove and yield each entry `predicate` accepts: `predicate` sees each live entry once, in
    /// slot order, with its key, and may change the entry. This is
    /// [`HashMap::extract_if`](https://doc.rust-lang.org/std/collections/struct.HashMap.html#method.extract_if)
    /// for a table. Each accepted entry leaves as [`remove`](Self::remove) removes it, so its key
    /// resolves to `None` from the moment the walk yields it, and a refused entry stays under its
    /// key. The cost is what the table holds, not `N`.
    ///
    /// The walk is lazy. It tests an entry only as it advances, and an entry it has not reached
    /// when the [`ExtractIf`] is dropped stays in the table, untested. If `predicate` panics, the
    /// entries already yielded stay removed, the rest stay, and the table stays whole.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<u32, 8> = Table::new();
    /// let keys: Vec<_> = (1..=6).map(|v| t.insert(v).unwrap()).collect();
    /// let evens: Vec<_> = t.extract_if(|_key, value| *value % 2 == 0).collect();
    /// assert_eq!(evens, [(keys[1], 2), (keys[3], 4), (keys[5], 6)]);
    /// assert_eq!(t.values().copied().collect::<Vec<_>>(), [1, 3, 5]);
    /// assert_eq!(t.get(keys[1]), None, "an extracted key is dead");
    /// assert_eq!(t.get(keys[0]), Some(&1));
    ///
    /// // Stopping early leaves the entries the walk never reached.
    /// let first = t.extract_if(|_, _| true).next();
    /// assert_eq!(first, Some((keys[0], 1)));
    /// assert_eq!(t.len(), 2);
    /// ```
    pub fn extract_if<F>(&mut self, predicate: F) -> ExtractIf<'_, T, N, F>
    where
        F: FnMut(Key<T>, &mut T) -> bool,
    {
        ExtractIf::new(self, predicate)
    }

    /// The number of slots, `N`, live, free and retired alike: for code generic over the table's
    /// size. It is not how many entries fit once a slot retires. A table holds at most this many entries, and fewer once a slot retires.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<u8, 16> = Table::new();
    /// t.insert(1).unwrap();
    /// assert_eq!(t.slot_count(), 16);
    /// assert_eq!(t.len(), 1);
    /// ```
    pub const fn slot_count(&self) -> usize {
        N
    }

    /// The number of live entries. O(1): maintained on every insert and remove rather than
    /// counted by walking `slots`.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<u8, 4> = Table::new();
    /// let a = t.insert(1).unwrap();
    /// t.insert(2).unwrap();
    /// assert_eq!(t.len(), 2);
    /// t.remove(a);
    /// assert_eq!(t.len(), 1);
    /// ```
    pub fn len(&self) -> usize {
        self.live
    }

    /// Whether the table currently holds no live entries.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<u8, 4> = Table::new();
    /// assert!(t.is_empty());
    /// let a = t.insert(1).unwrap();
    /// assert!(!t.is_empty());
    /// t.remove(a);
    /// assert!(t.is_empty());
    /// ```
    pub fn is_empty(&self) -> bool {
        self.live == 0
    }

    /// Every live entry by mutable reference, in slot order. For whole-table sweeps, such as revoking every record that refers to something that is
    /// going away; nothing on a hot path should iterate.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut balances: Table<u32, 4> = Table::new();
    /// balances.insert(10).unwrap();
    /// balances.insert(20).unwrap();
    /// for balance in balances.values_mut() {
    ///     *balance *= 2;
    /// }
    /// assert_eq!(balances.values().copied().collect::<Vec<_>>(), [20, 40]);
    /// ```
    pub fn values_mut(&mut self) -> ValuesMut<'_, T> {
        ValuesMut::new(self)
    }

    /// Every live entry by shared reference, in slot order. For a table whose values *are* the
    /// storage (a table of raw pointers to entries that live elsewhere, for example), this is
    /// how the caller reaches each without a second lookup.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<u32, 4> = Table::new();
    /// let a = t.insert(1).unwrap();
    /// t.insert(2).unwrap();
    /// t.insert(3).unwrap();
    /// t.remove(a);
    /// assert_eq!(t.values().sum::<u32>(), 5);
    /// assert_eq!(t.values().len(), 2);
    /// ```
    pub fn values(&self) -> Values<'_, T> {
        Values::new(self)
    }

    /// Every live entry with its current key, in slot order. For sweeps that must *remove* what
    /// they find and so need the key, not just the value (for example, find every entry
    /// that refers to something going away, then remove it by key). `values`/`values_mut` suffice when the caller
    /// only needs the entry, as when each entry carries its own key.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<&str, 4> = Table::new();
    /// let a = t.insert("a").unwrap();
    /// let b = t.insert("b").unwrap();
    /// let walked: Vec<_> = t.iter().collect();
    /// assert_eq!(walked, [(a, &"a"), (b, &"b")]);
    /// ```
    pub fn iter(&self) -> Iter<'_, T> {
        Iter::new(self)
    }

    /// Every live entry with its current key, by mutable reference, in slot order. For sweeps
    /// that change entries and also need each entry's key, which
    /// [`values_mut`](Self::values_mut) does not give.
    ///
    /// ```
    /// use generational_table::{Key, Table};
    ///
    /// // Each entry records its own key, as `insert_with_key` would have handed it.
    /// let mut t: Table<(u64, &str), 4> = Table::new();
    /// t.insert((0, "a")).unwrap();
    /// t.insert((0, "b")).unwrap();
    /// for (key, entry) in t.iter_mut() {
    ///     entry.0 = key.to_bits();
    /// }
    /// assert!(t.iter().all(|(key, entry)| entry.0 == key.to_bits()));
    /// ```
    pub fn iter_mut(&mut self) -> IterMut<'_, T> {
        IterMut::new(self)
    }

    /// Every live entry from slot `first_slot_index` onward, as `(slot, key, &T)`, in slot order.
    ///
    /// The slot index makes a sweep resumable across calls that give the lock back, which
    /// [`iter`](Self::iter) cannot be: removals below a slot do not move it, and if the entry at
    /// slot `k` died, `k` is empty rather than somebody else's. A caller can hand the slot out as a
    /// cursor, so a resumed sweep is a sequence of snapshots: it never reports an entry twice and
    /// never resolves a cursor to the wrong entry. `first_slot_index >= N` yields nothing.
    ///
    /// ```
    /// use generational_table::Table;
    ///
    /// let mut t: Table<&str, 4> = Table::new();
    /// let a = t.insert_with_key(|_| "a").unwrap();
    /// let b = t.insert_with_key(|_| "b").unwrap();
    ///
    /// // Resume after the first entry's slot and the second is what comes back.
    /// let (slot, _, _) = t.iter_from_slot_index(0).next().unwrap();
    /// let rest: Vec<_> = t.iter_from_slot_index(slot + 1).map(|(_, n, v)| (n, *v)).collect();
    /// assert_eq!(rest, vec![(b, "b")]);
    ///
    /// // The resumed entry is not affected by what happened to the one before it.
    /// t.remove(a);
    /// let rest: Vec<_> = t.iter_from_slot_index(slot + 1).map(|(_, n, v)| (n, *v)).collect();
    /// assert_eq!(rest, vec![(b, "b")], "a removal below the cursor moved the resume point");
    ///
    /// // And a cursor past the end is empty rather than a panic.
    /// assert_eq!(t.iter_from_slot_index(99).count(), 0);
    /// ```
    pub fn iter_from_slot_index(&self, first_slot_index: usize) -> IterFromSlotIndex<'_, T> {
        IterFromSlotIndex::new(self, first_slot_index)
    }
}

impl<T, const N: usize> Default for Table<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

/// Prints the table as `Table { len, slot_count, entries }`. `len` is the number of live entries
/// and `slot_count` is `N`. `entries` is a map from each live entry's key (printed as its
/// generation and slot) to the entry, in slot order. Free and retired slots print nothing, so the output
/// grows with the live entries and not with `N`, and printing never panics.
///
/// ```
/// use generational_table::Table;
///
/// let mut t: Table<&str, 1000> = Table::new();
/// let a = t.insert_with_key(|_| "a").unwrap();
/// t.insert_with_key(|_| "b").unwrap();
/// t.remove(a);
/// let c = t.insert_with_key(|_| "c").unwrap();
///
/// assert_eq!(
///     format!("{t:?}"),
///     "Table { len: 2, slot_count: 1000, entries: \
///      {Key { generation: 1, slot: 0 }: \"c\", Key { generation: 0, slot: 1 }: \"b\"} }"
/// );
///
/// // A clone resolves the same keys, and then goes its own way.
/// let mut copy = t.clone();
/// assert_eq!(copy.get(c), Some(&"c"));
/// copy.remove(c);
/// assert_eq!(t.get(c), Some(&"c"));
/// assert_eq!(copy.get(c), None);
/// ```
impl<T: fmt::Debug, const N: usize> fmt::Debug for Table<T, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Table")
            .field("len", &self.live)
            .field("slot_count", &N)
            .field("entries", &LiveEntries(self))
            .finish()
    }
}

/// The live entries of a table, printed as a map from key to entry.
struct LiveEntries<'a, T, const N: usize>(&'a Table<T, N>);

impl<T: fmt::Debug, const N: usize> fmt::Debug for LiveEntries<'_, T, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.0.iter()).finish()
    }
}

#[cfg(kani)]
mod verification;

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    /// The first-key contract: the first insert into a fresh table gets key 0.
    #[test]
    fn the_first_key_is_zero() {
        let mut t: Table<&str, 8> = Table::new();
        assert_eq!(t.insert_with_key(|_| "boot").ok(), Some(Key::from_bits(0)));
        assert_eq!(t.get(Key::from_bits(0)), Some(&"boot"));
    }

    /// The entry can carry its own key, which is how a record learns its own key.
    #[test]
    fn the_entry_is_handed_its_key() {
        let mut t: Table<u64, 8> = Table::new();
        let key = t.insert_with_key(|n| n.to_bits()).unwrap();
        assert_eq!(t.get(key), Some(&key.to_bits()));
    }

    /// `iter` yields each live entry paired with the very key that resolves to it, and skips the
    /// dead. This is what lets a sweep find every entry that matches a test and then
    /// remove it by key (an entry that does not carry its own key needs this).
    #[test]
    fn iter_yields_keys_that_resolve_to_their_entry() {
        let mut t: Table<&str, 4> = Table::new();
        let a = t.insert_with_key(|_| "a").unwrap();
        let b = t.insert_with_key(|_| "b").unwrap();
        let c = t.insert_with_key(|_| "c").unwrap();
        t.remove(b); // a hole in the middle: iter must skip it

        let (mut count, mut saw_a, mut saw_c) = (0, false, false);
        for (key, &value) in t.iter() {
            count += 1;
            // Every key iter hands back resolves to exactly that entry.
            assert_eq!(t.get(key), Some(&value));
            match value {
                "a" => {
                    assert_eq!(key, a);
                    saw_a = true;
                }
                "c" => {
                    assert_eq!(key, c);
                    saw_c = true;
                }
                other => panic!("iter yielded a removed or unknown entry: {other}"),
            }
        }
        assert_eq!(count, 2, "iter must skip the removed slot");
        assert!(saw_a && saw_c, "iter must yield every live entry");
    }

    /// `fold` on `iter` and `values` yields what `next` yields, in the same order, from a fresh
    /// walk and from one already advanced at either end.
    #[test]
    fn fold_yields_what_next_yields() {
        let mut t: Table<u32, 8> = Table::new();
        let keys: Vec<_> = (0..6).map(|v| t.insert(v).unwrap()).collect();
        t.remove(keys[0]);
        t.remove(keys[2]);
        t.remove(keys[5]);
        // A `for` loop calls `next`, never `fold`.
        fn by_next<I: Iterator>(walk: I) -> Vec<I::Item> {
            let mut out = Vec::new();
            for item in walk {
                out.push(item);
            }
            out
        }
        fn by_fold<I: Iterator>(walk: I) -> Vec<I::Item> {
            walk.fold(Vec::new(), |mut out, item| {
                out.push(item);
                out
            })
        }
        assert_eq!(by_fold(t.iter()), by_next(t.iter()));
        let mut front = t.iter();
        front.next();
        assert_eq!(by_fold(front.clone()), by_next(front));
        let mut back = t.iter();
        back.next_back();
        assert_eq!(by_fold(back.clone()), by_next(back));

        assert_eq!(by_fold(t.values()), by_next(t.values()));
        let mut values = t.values();
        values.next_back();
        assert_eq!(by_fold(values.clone()), by_next(values));
        let mut values = t.values();
        values.next();
        assert_eq!(values.copied().sum::<u32>(), 3 + 4);
    }

    #[test]
    fn a_full_table_refuses_and_does_not_call_the_closure() {
        let mut t: Table<u32, 2> = Table::new();
        t.insert_with_key(|_| 1).unwrap();
        t.insert_with_key(|_| 2).unwrap();
        assert_eq!(
            t.insert_with_key(|_| unreachable!("closure ran on a full table"))
                .ok(),
            None
        );
        assert_eq!(t.len(), 2);
    }

    /// Remove, then reuse: the slot comes back, the key does not.
    #[test]
    fn reuse_changes_the_key_and_kills_the_old_one() {
        let mut t: Table<&str, 1> = Table::new();
        let first = t.insert_with_key(|_| "first").unwrap();
        assert_eq!(t.remove(first), Some("first"));

        let second = t.insert_with_key(|_| "second").unwrap();
        assert_ne!(first, second, "a reused slot must mint a fresh key");
        assert_eq!(t.get(first), None, "the dead key resolved");
        assert_eq!(t.get(second), Some(&"second"));
    }

    #[test]
    fn values_mut_sees_only_live_entries() {
        let mut t: Table<u32, 4> = Table::new();
        let a = t.insert_with_key(|_| 1).unwrap();
        t.insert_with_key(|_| 2).unwrap();
        t.remove(a);

        let live: Vec<u32> = t.values_mut().map(|v| *v).collect();
        assert_eq!(live, vec![2]);
        assert_eq!(t.len(), 1);
    }

    /// `get_mut` hands back the entry itself, and a write through it lands in that slot and no
    /// other. A caller that reaches every entry this way and `unwrap()`s the result on a hot path
    /// would panic, rather than miss a lookup, if `get_mut` refused a live key.
    #[test]
    fn get_mut_reaches_the_live_entry_and_writes_through_it() {
        let mut t: Table<u32, 4> = Table::new();
        let a = t.insert_with_key(|_| 1).unwrap();
        let b = t.insert_with_key(|_| 2).unwrap();

        *t.get_mut(a).expect("a live key must resolve") = 41;
        assert_eq!(t.get(a), Some(&41));
        assert_eq!(t.get(b), Some(&2), "the write landed in the wrong slot");

        t.remove(a);
        assert_eq!(t.get_mut(a), None, "a dead key resolved through get_mut");
    }

    /// Empty in both directions. `is_empty` exists because a
    /// type with `len` owes one, which makes it exactly the kind of accessor that can rot into a
    /// constant with no caller to notice.
    #[test]
    fn a_table_is_empty_only_while_it_holds_nothing() {
        let mut t: Table<u32, 2> = Table::new();
        assert!(t.is_empty(), "a fresh table holds nothing");
        let a = t.insert_with_key(|_| 9).unwrap();
        assert!(!t.is_empty());
        t.remove(a);
        assert!(t.is_empty(), "removing the last entry must empty the table");
    }

    /// A hole below the bound is skipped, and the bound still reaches what is above it. The
    /// case the occupancy bound could get wrong: remove from the middle and the walk must still
    /// find the entry in the higher slot, because `top` may only come down over slots that are
    /// empty.
    #[test]
    fn a_hole_below_the_bound_does_not_truncate_the_walk() {
        let mut t: Table<u32, 8> = Table::new();
        let a = t.insert_with_key(|_| 10).unwrap();
        let b = t.insert_with_key(|_| 20).unwrap();
        let c = t.insert_with_key(|_| 30).unwrap();

        t.remove(b);
        assert_eq!(t.values().copied().collect::<Vec<_>>(), vec![10, 30]);
        assert_eq!(
            t.iter_from_slot_index(0)
                .map(|(slot, _, _)| slot)
                .collect::<Vec<_>>(),
            vec![0, 2]
        );
        assert_eq!(t.iter().map(|(n, _)| n).collect::<Vec<_>>(), vec![a, c]);

        // Removing the top one lets the bound come down past the hole; what is left is still found.
        t.remove(c);
        assert_eq!(t.values().copied().collect::<Vec<_>>(), vec![10]);
        // The values alone cannot see the bound: a `top` stuck at 3 walks two empty slots and yields
        // the same list. What the bound buys is the walk's length, so read it directly; slot 0 is
        // the highest live slot left, and the shrink stepped over the hole at slot 1 to get there.
        assert_eq!(
            t.top, 1,
            "the bound comes down past the hole to the highest live slot"
        );

        // And it grows again on the next insert, which first-fit puts back in the hole.
        let d = t.insert_with_key(|_| 40).unwrap();
        assert_eq!(t.values().copied().collect::<Vec<_>>(), vec![10, 40]);
        assert_eq!(t.get(d), Some(&40));
        assert_eq!(
            t.iter_from_slot_index(1).count(),
            1,
            "a resumed sweep still reaches the refilled slot"
        );
    }

    /// An emptied table walks nothing at all, which is the bound at its floor: `top` came all
    /// the way back to zero rather than staying at the high-water mark.
    #[test]
    fn an_emptied_table_costs_a_walk_nothing() {
        let mut t: Table<u32, 8> = Table::new();
        let keys: Vec<_> = (0..5).map(|i| t.insert_with_key(|_| i).unwrap()).collect();
        for n in &keys {
            t.remove(*n);
        }
        assert_eq!(t.len(), 0);
        assert_eq!(t.values().count(), 0);
        assert_eq!(t.iter_from_slot_index(0).count(), 0);
        assert_eq!(t.top, 0, "an emptied table's walks visit no slot at all");
    }

    /// The last occupant a slot takes leaves it retired: the slot is passed over from then on,
    /// the key it carried stays dead, and the next insert lands in the slot after it. Without
    /// the saturation the bump wraps to 0 and the slot's 2^32nd successor gets the same key as its first.
    #[test]
    fn a_slot_at_its_last_generation_retires_on_removal() {
        let mut t: Table<u32, 2> = Table::new();
        t.generations[0] = Table::<u32, 2>::RETIRED - 1;
        let last = t.insert_with_key(|_| 1).unwrap();
        assert_eq!(
            last.to_bits(),
            (u64::from(u32::MAX - 1) << 32),
            "slot 0 is still filled first"
        );
        assert_eq!(t.remove(last), Some(1));

        let next = t.insert_with_key(|_| 2).unwrap();
        assert_eq!(
            next.to_bits() & 0xffff_ffff,
            1,
            "a retired slot was filled again"
        );
        assert_eq!(t.get(last), None);
        assert_eq!(
            t.get(Key::from_bits(u64::from(u32::MAX) << 32)),
            None,
            "no key carries the retired generation"
        );
        assert_eq!(t.len(), 1);
    }

    /// A table whose every free slot has retired refuses an insert, as a full one does, and
    /// without calling the closure.
    #[test]
    fn a_table_of_retired_slots_refuses() {
        let mut t: Table<u32, 2> = Table::new();
        t.generations = [Table::<u32, 2>::RETIRED; 2];
        assert_eq!(
            t.insert_with_key(|_| unreachable!("closure ran on a retired table"))
                .ok(),
            None
        );
        assert!(t.is_empty());
    }

    /// Out-of-range slots and wrong generations are both just `None`.
    #[test]
    fn garbage_keys_are_none() {
        let mut t: Table<u32, 2> = Table::new();
        t.insert_with_key(|_| 7).unwrap();
        assert_eq!(t.get(Key::from_bits(1)), None); // valid slot, nothing there
        assert_eq!(t.get(Key::from_bits(99)), None); // no such slot
        assert_eq!(t.get(Key::from_bits(1 << 32)), None); // slot 0, wrong generation
        assert_eq!(t.get(Key::NEVER_MINTED), None);
    }

    /// A key whose slot is past the table resolves to nothing, however its bits sit. Slot
    /// `0x1_0000` with slot 0's live generation is the key a 16-bit `usize` would truncate onto
    /// slot 0, and the largest slot is the one no target can hold in 16 bits.
    #[test]
    fn a_key_whose_slot_is_past_the_table_resolves_to_nothing() {
        let mut t: Table<u32, 2> = Table::new();
        let first = t.insert_with_key(|_| 7).unwrap();
        for high_slot in [0x1_0000, 0x1_0001, 0xffff_ffff] {
            let past = Key::from_bits(first.to_bits() | high_slot);
            assert_eq!(t.slot_index(past), None, "slot {high_slot:#x} resolved");
            assert_eq!(t.get(past), None);
            assert_eq!(t.remove(past), None);
        }
        assert_eq!(
            t.get(first),
            Some(&7),
            "a refused key disturbed the live entry"
        );
    }

    /// A word survives the trip through a key unchanged, so a boundary that carries plain words
    /// (a syscall register, an atomic) loses nothing by converting at its edge.
    #[test]
    fn a_key_round_trips_through_its_bits() {
        let mut t: Table<u32, 4> = Table::new();
        t.insert_with_key(|_| 1).unwrap();
        let key = t.insert_with_key(|_| 2).unwrap();
        assert_eq!(Key::<u32>::from_bits(key.to_bits()), key);
        assert_eq!(t.get(Key::from_bits(key.to_bits())), Some(&2));
        assert_eq!(Key::<u32>::NEVER_MINTED.to_bits(), u64::MAX);
    }

    /// The sentinel stays unminted even when every slot is driven to its last generation: the slot
    /// a key would need is past any table, and the generation it carries is the retired one.
    #[test]
    fn no_table_mints_the_never_minted_key() {
        let mut t: Table<u32, 2> = Table::new();
        t.generations = [Table::<u32, 2>::RETIRED - 1; 2];
        let a = t.insert_with_key(|_| 1).unwrap();
        let b = t.insert_with_key(|_| 2).unwrap();
        assert_ne!(a, Key::NEVER_MINTED);
        assert_ne!(b, Key::NEVER_MINTED);
        t.remove(a);
        t.remove(b);
        assert_eq!(t.insert_with_key(|_| 3).ok(), None, "both slots retired");
    }

    /// `insert` stores the value under the key `insert_with_key` would have minted, and a full table
    /// refuses it and hands the same value back, neither dropped nor copied.
    #[test]
    fn insert_keys_the_value_and_a_full_table_hands_it_back() {
        use std::rc::Rc;
        let mut t: Table<Rc<u32>, 2> = Table::new();
        let a = t.insert(Rc::new(1)).unwrap();
        assert_eq!(a, Key::from_bits(0));
        let b = t.insert(Rc::new(2)).unwrap();
        assert_eq!(t.get(b).map(|v| **v), Some(2));
        assert_eq!(t.len(), 2);

        let refused = Rc::new(3);
        let error = t.insert(Rc::clone(&refused)).unwrap_err();
        assert_eq!(
            Rc::strong_count(&refused),
            2,
            "the refused value was dropped"
        );
        assert_eq!(t.len(), 2);
        let back = error.into_inner();
        assert!(Rc::ptr_eq(&back, &refused), "a different value came back");
        drop(back);
        assert_eq!(Rc::strong_count(&refused), 1);
    }

    /// `contains_key` answers exactly what `get` answers.
    #[test]
    fn contains_key_holds_for_live_keys_only() {
        let mut t: Table<u32, 2> = Table::new();
        let a = t.insert(1).unwrap();
        let b = t.insert(2).unwrap();
        assert!(t.contains_key(a) && t.contains_key(b));
        t.remove(a);
        assert!(!t.contains_key(a), "a removed key is still a key");
        assert!(t.contains_key(b));
        let c = t.insert(3).unwrap();
        assert!(t.contains_key(c) && !t.contains_key(a));
        assert!(!t.contains_key(Key::NEVER_MINTED));
        assert!(!t.contains_key(Key::from_bits(99)));
    }

    /// `iter_mut` pairs each live entry with the key that resolves to it, skips holes, and a
    /// write through it lands in that entry.
    #[test]
    fn iter_mut_yields_each_live_key_and_writes_through() {
        let mut t: Table<u32, 4> = Table::new();
        let a = t.insert(10).unwrap();
        let b = t.insert(20).unwrap();
        let c = t.insert(30).unwrap();
        t.remove(b);

        let mut seen = Vec::new();
        for (key, value) in t.iter_mut() {
            seen.push(key);
            *value += 1;
        }
        assert_eq!(seen, vec![a, c]);
        assert_eq!(t.get(a), Some(&11));
        assert_eq!(t.get(c), Some(&31));
        assert_eq!(t.get(b), None);
        assert_eq!(
            t.iter().map(|(n, v)| (n, *v)).collect::<Vec<_>>(),
            vec![(a, 11), (c, 31)]
        );
    }

    /// `slot_count` is `N` whatever the table holds.
    #[test]
    fn slot_count_is_n_whatever_the_table_holds() {
        let mut t: Table<u32, 3> = Table::new();
        assert_eq!(t.slot_count(), 3);
        t.insert(1).unwrap();
        assert_eq!(t.slot_count(), 3);
        assert_eq!(Table::<u8, 1>::new().slot_count(), 1);
    }

    /// `clear` empties the table, kills every key it held, brings the walk bound to zero, and
    /// leaves each cleared slot to mint a fresh key. Free slots keep their generations.
    #[test]
    fn clear_kills_every_key_and_empties_every_walk() {
        let mut t: Table<u32, 4> = Table::new();
        let a = t.insert(1).unwrap();
        let b = t.insert(2).unwrap();
        let c = t.insert(3).unwrap();
        t.remove(b);
        t.generations[3] = 7;
        t.clear();

        assert!(t.is_empty());
        assert_eq!(t.top, 0, "a cleared table still walks slots");
        assert_eq!(t.values().count(), 0);
        for key in [a, b, c] {
            assert!(t.get(key).is_none(), "a key survived clear");
        }
        assert_eq!(t.generations, [1, 1, 1, 7], "only occupied slots move");

        let again = t.insert(4).unwrap();
        assert_ne!(again, a);
        assert_eq!(again.to_bits(), 1 << 32, "slot 0 at its next generation");
        assert_eq!(t.len(), 1);
    }

    /// The last occupant a slot takes leaves it retired through `clear` as through `remove`.
    #[test]
    fn clear_retires_a_slot_at_its_last_generation() {
        let mut t: Table<u32, 2> = Table::new();
        t.generations[0] = Table::<u32, 2>::RETIRED - 1;
        let last = t.insert(1).unwrap();
        t.clear();
        assert_eq!(t.generations[0], Table::<u32, 2>::RETIRED);
        assert!(t.get(last).is_none());
        let next = t.insert(2).unwrap();
        assert_eq!(
            next.to_bits() & 0xffff_ffff,
            1,
            "a retired slot was filled again"
        );
    }

    /// An entry whose drop panics during `clear` leaves the count and the generations true for
    /// what was already taken.
    #[test]
    fn a_panicking_drop_in_clear_keeps_the_count_true() {
        struct Loud(bool);
        impl Drop for Loud {
            fn drop(&mut self) {
                if self.0 {
                    panic!("loud drop");
                }
            }
        }
        let mut t: Table<Loud, 2> = Table::new();
        let quiet = t.insert(Loud(false)).unwrap();
        let loud = t.insert(Loud(true)).unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.clear()));
        assert!(result.is_err());
        assert_eq!(t.len(), 0);
        assert!(t.get(quiet).is_none() && t.get(loud).is_none());
        assert_eq!(t.generations, [1, 1]);
    }

    /// The scan cursor follows every operation: insert moves it past the slot it fills, remove
    /// brings it down to the slot it frees, a refused insert parks it at `N`, and clear sends it
    /// back to 0. First-fit order holds throughout.
    #[test]
    fn the_scan_cursor_follows_every_operation() {
        let mut t: Table<u32, 4> = Table::new();
        let keys: Vec<_> = (0..4).map(|i| t.insert(i).unwrap()).collect();
        assert_eq!(t.scan_from, 4);
        assert_eq!(t.insert(9).ok(), None);
        assert_eq!(t.scan_from, 4, "a refused insert moved the cursor");

        t.remove(keys[2]);
        assert_eq!(t.scan_from, 2);
        t.remove(keys[3]);
        assert_eq!(t.scan_from, 2, "a higher removal raised the cursor");
        t.remove(keys[1]);
        assert_eq!(t.scan_from, 1);

        let refilled = t.insert(5).unwrap();
        assert_eq!(refilled.to_bits() & 0xffff_ffff, 1, "first fit is slot 1");
        assert_eq!(t.scan_from, 2);
        t.clear();
        assert_eq!(t.scan_from, 0);
    }

    /// A refused insert parks the cursor at `N`, so every later refusal reads no slot.
    #[test]
    fn a_refused_insert_parks_the_cursor_at_the_end() {
        let mut t: Table<u32, 3> = Table::new();
        t.generations = [Table::<u32, 3>::RETIRED, 0, Table::<u32, 3>::RETIRED];
        let only = t.insert(1).unwrap();
        assert_eq!(t.scan_from, 2);
        assert_eq!(t.insert(2).ok(), None);
        assert_eq!(t.scan_from, 3);
        t.remove(only);
        assert_eq!(t.scan_from, 1);
        assert_eq!(t.insert(3).ok().map(|n| n.to_bits() & 0xffff_ffff), Some(1));
    }

    /// The table's size is `N * (size_of::<Option<T>>() + 4)` plus three words (the live count,
    /// the walk bound and the scan cursor), rounded up to the alignment. The `Option` tag is the
    /// whole difference between a `T` without a niche and one with.
    #[test]
    fn the_table_size_is_the_slots_the_generations_and_three_words() {
        const WORDS: usize = 3 * size_of::<usize>();
        assert_eq!(size_of::<Option<u64>>(), 16, "u64 has no niche");
        assert_eq!(size_of::<Table<u64, 256>>(), 256 * (16 + 4) + WORDS);
        assert_eq!(size_of::<Option<u32>>(), 8);
        assert_eq!(size_of::<Table<u32, 256>>(), 256 * (8 + 4) + WORDS);
        assert_eq!(
            size_of::<Option<&u8>>(),
            size_of::<&u8>(),
            "a reference has a niche"
        );
        assert_eq!(
            size_of::<Table<&u8, 256>>(),
            256 * (size_of::<&u8>() + 4) + WORDS
        );
    }

    /// A key prints as its generation and slot, and needs nothing of the entry type to do so.
    #[test]
    fn a_key_prints_its_generation_and_slot() {
        struct NotDebug;
        let key = Key::<NotDebug>::from_bits((3 << 32) | 5);
        assert_eq!(format!("{key:?}"), "Key { generation: 3, slot: 5 }");
    }

    /// The alternate form indents a key like any other struct.
    #[test]
    fn a_key_pretty_prints_with_indented_fields() {
        let key = Key::<u8>::from_bits((3 << 32) | 5);
        assert_eq!(
            format!("{key:#?}"),
            "Key {\n    generation: 3,\n    slot: 5,\n}"
        );
    }

    /// Keys order by their packed value, so they key a `BTreeMap` and sort, and nothing of the
    /// entry type is needed for either.
    #[test]
    fn keys_order_by_packed_value_without_bounds_on_the_entry() {
        use std::collections::BTreeMap;
        struct Bare;
        let low = Key::<Bare>::from_bits(1 << 32);
        let high_slot = Key::<Bare>::from_bits(5);
        let never_minted = Key::<Bare>::NEVER_MINTED;
        assert!(high_slot < low, "the generation outranks the slot");
        assert!(low < never_minted);
        assert_eq!(low.cmp(&low), Ordering::Equal);
        assert_eq!(low.partial_cmp(&never_minted), Some(Ordering::Less));

        let mut keys = vec![never_minted, low, high_slot];
        keys.sort();
        assert_eq!(keys, vec![high_slot, low, never_minted]);

        let mut by_key = BTreeMap::new();
        by_key.insert(low, "low");
        by_key.insert(high_slot, "high slot");
        assert_eq!(by_key.get(&low), Some(&"low"));
        assert_eq!(
            by_key.keys().copied().collect::<Vec<_>>(),
            vec![high_slot, low]
        );
    }

    /// A key hashes and compares by its bits, and needs nothing of the entry type.
    #[test]
    fn a_key_is_hashable_and_copyable_without_bounds_on_the_entry() {
        use std::collections::HashSet;
        struct Bare;
        let key = Key::<Bare>::from_bits(7);
        let copy = key;
        let mut set = HashSet::new();
        set.insert(key);
        assert!(set.contains(&copy));
        assert!(!set.contains(&Key::from_bits(8)));

        use std::hash::{BuildHasher, RandomState};
        let state = RandomState::new();
        assert_eq!(state.hash_one(key), state.hash_one(copy));
        assert_ne!(
            state.hash_one(key),
            state.hash_one(Key::<Bare>::from_bits(8))
        );
    }

    /// An empty table prints its counts and an empty map.
    #[test]
    fn an_empty_table_prints_no_entries() {
        let t: Table<u32, 4> = Table::new();
        assert_eq!(
            format!("{t:?}"),
            "Table { len: 0, slot_count: 4, entries: {} }"
        );
    }

    /// Free slots, holes and retired slots print nothing; a reused slot prints its raised
    /// generation.
    #[test]
    fn debug_prints_only_live_entries_with_their_generations() {
        let mut t: Table<u32, 4> = Table::new();
        t.generations[3] = Table::<u32, 4>::RETIRED;
        let a = t.insert_with_key(|_| 10).unwrap();
        t.insert_with_key(|_| 20).unwrap();
        t.remove(a);
        t.insert_with_key(|_| 30).unwrap();
        assert_eq!(
            format!("{t:?}"),
            "Table { len: 2, slot_count: 4, entries: {Key { generation: 1, slot: 0 }: 30, \
             Key { generation: 0, slot: 1 }: 20} }"
        );
    }

    /// Output scales with live entries, not with capacity, and a retired table prints without
    /// panicking.
    #[test]
    fn debug_output_does_not_grow_with_capacity() {
        let mut t: Table<u32, 10_000> = Table::new();
        t.insert_with_key(|_| 1).unwrap();
        assert!(format!("{t:?}").len() < 120);
        let retired: Table<u32, 2> = Table {
            generations: [Table::<u32, 2>::RETIRED; 2],
            ..Table::new()
        };
        assert_eq!(
            format!("{retired:?}"),
            "Table { len: 0, slot_count: 2, entries: {} }"
        );
    }

    /// The alternate form pretty-prints through the same path.
    #[test]
    fn debug_supports_the_alternate_form() {
        let mut t: Table<u32, 2> = Table::new();
        t.insert_with_key(|_| 5).unwrap();
        let pretty = format!("{t:#?}");
        assert!(pretty.contains("len: 1,") && pretty.contains("slot_count: 2,"));
    }

    /// A clone resolves every key the original does, including after reuse, and keeps dead keys
    /// dead. The two then change independently.
    #[test]
    fn a_clone_resolves_the_same_keys_and_then_diverges() {
        let mut t: Table<String, 3> = Table::new();
        let a = t.insert_with_key(|_| "a".into()).unwrap();
        let b = t.insert_with_key(|_| "b".into()).unwrap();
        t.remove(a);
        let c = t.insert_with_key(|_| "c".into()).unwrap();

        let mut copy = t.clone();
        assert_eq!(copy.len(), t.len());
        assert_eq!(copy.get(a), None, "a dead key came back in the clone");
        assert_eq!(copy.get(b), t.get(b));
        assert_eq!(copy.get(c), t.get(c));
        assert_eq!(
            copy.iter().collect::<Vec<_>>(),
            t.iter().collect::<Vec<_>>()
        );

        // The clone keeps minting the keys the original would.
        let next_original = t.clone().insert_with_key(|_| "d".into()).ok();
        assert_eq!(copy.insert_with_key(|_| "d".into()).ok(), next_original);

        copy.remove(b);
        assert_eq!(
            t.get(b).map(String::as_str),
            Some("b"),
            "the clone shared storage"
        );
        assert_eq!(copy.get(b), None);
    }

    /// A clone of a table with retired slots keeps them retired.
    #[test]
    fn a_clone_keeps_retired_slots_retired() {
        let mut t: Table<u32, 2> = Table::new();
        t.generations[0] = Table::<u32, 2>::RETIRED;
        let mut copy = t.clone();
        let key = copy.insert_with_key(|_| 1).unwrap();
        assert_eq!(key.to_bits() & 0xffff_ffff, 1);
    }

    /// `retain` hands each live entry its own key, in slot order, removes what it refuses as
    /// `remove` does, and keeps a change made to an entry it keeps.
    #[test]
    fn retain_removes_what_the_test_refuses_and_kills_those_keys() {
        let mut t: Table<u32, 8> = Table::new();
        let keys: Vec<_> = (0..5).map(|v| t.insert(v).unwrap()).collect();
        t.remove(keys[1]);

        let mut seen = Vec::new();
        t.retain(|key, value| {
            seen.push(key);
            *value += 10;
            *value != 12 && *value != 14
        });
        assert_eq!(seen, [keys[0], keys[2], keys[3], keys[4]]);
        assert_eq!(t.values().copied().collect::<Vec<_>>(), [10, 13]);
        assert_eq!(t.len(), 2);
        assert_eq!(t.get(keys[2]), None);
        assert_eq!(t.get(keys[4]), None);
        assert_eq!(t.generations[..5], [0, 1, 1, 0, 1]);
        assert_eq!(t.top, 4, "the bound came down past the refused top entry");
        assert_eq!(t.scan_from, 1, "the cursor sits at the lowest free slot");
        let refilled = t.insert(99).unwrap();
        assert_eq!(refilled.to_bits(), (1 << 32) | 1);
    }

    /// Refusing everything empties the table and walks nothing after; keeping everything changes
    /// no key.
    #[test]
    fn retain_of_all_or_nothing() {
        let mut t: Table<u32, 4> = Table::new();
        let keys: Vec<_> = (0..3).map(|v| t.insert(v).unwrap()).collect();
        t.retain(|_, _| true);
        assert!(keys.iter().all(|&n| t.contains_key(n)));
        t.retain(|_, _| false);
        assert!(t.is_empty());
        assert_eq!(t.top, 0);
        assert_eq!(t.scan_from, 0);
        assert!(keys.iter().all(|&n| !t.contains_key(n)));
        t.retain(|_, _| unreachable!("an empty table has nothing to test"));
    }

    /// A slot at its last generation retires through `retain` as through `remove`.
    #[test]
    fn retain_retires_a_slot_at_its_last_generation() {
        let mut t: Table<u32, 2> = Table::new();
        t.generations[0] = Table::<u32, 2>::RETIRED - 1;
        t.insert(1).unwrap();
        t.retain(|_, _| false);
        assert_eq!(t.generations[0], Table::<u32, 2>::RETIRED);
        assert_eq!(t.insert(2).ok().map(|n| n.to_bits() & 0xffff_ffff), Some(1));
    }

    /// A test that panics partway leaves what it already refused removed, the rest in place, and
    /// the bookkeeping true.
    #[test]
    fn a_panicking_test_in_retain_leaves_the_table_whole() {
        let mut t: Table<u32, 4> = Table::new();
        let keys: Vec<_> = (0..4).map(|v| t.insert(v).unwrap()).collect();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.retain(|_, value| match *value {
                0 => false,
                2 => panic!("the test gave up"),
                _ => true,
            });
        }));
        assert!(result.is_err());
        assert_eq!(t.len(), 3);
        assert!(!t.contains_key(keys[0]));
        assert!(keys[1..].iter().all(|&n| t.contains_key(n)));
        assert_eq!(t.values().count(), 3);
        assert_eq!(t.scan_from, 0);
    }

    /// `get_disjoint_mut` hands back each entry in the order of the keys, whatever their
    /// slot order, and a write through each lands in that entry.
    #[test]
    fn get_disjoint_mut_follows_the_order_of_the_keys() {
        let mut t: Table<u32, 5> = Table::new();
        let keys: Vec<_> = (0..5).map(|v| t.insert(v * 10).unwrap()).collect();
        let [d, a, c] = t.get_disjoint_mut([keys[3], keys[0], keys[2]]).unwrap();
        assert_eq!((*d, *a, *c), (30, 0, 20));
        *d += 1;
        *a += 2;
        *c += 3;
        assert_eq!(t.values().copied().collect::<Vec<_>>(), [2, 10, 23, 31, 40]);

        let [only] = t.get_disjoint_mut([keys[4]]).unwrap();
        *only = 7;
        assert_eq!(t.get(keys[4]), Some(&7));
        assert_eq!(t.get_disjoint_mut::<0>([]), Ok([]));
    }

    /// Any dead, forged or repeated key refuses the whole borrow, each with its own cause, and a
    /// dead key outranks a repeat.
    #[test]
    fn get_disjoint_mut_refuses_a_dead_forged_or_repeated_key() {
        use GetDisjointMutError::{RepeatedName, UnresolvedName};
        let mut t: Table<u32, 4> = Table::new();
        let a = t.insert(1).unwrap();
        let b = t.insert(2).unwrap();
        let c = t.insert(3).unwrap();
        let repeated = |first, second| RepeatedName { first, second };
        assert_eq!(t.get_disjoint_mut([a, b, a]).unwrap_err(), repeated(0, 2));
        assert_eq!(t.get_disjoint_mut([b, c, c]).unwrap_err(), repeated(1, 2));
        assert_eq!(
            t.get_disjoint_mut([c, a, b, a]).unwrap_err(),
            repeated(1, 3),
            "the positions are the caller's, not the sorted order's"
        );
        assert_eq!(
            t.get_disjoint_mut([a, Key::NEVER_MINTED]).unwrap_err(),
            UnresolvedName { position: 1 }
        );
        assert_eq!(
            t.get_disjoint_mut([Key::from_bits(3), a]).unwrap_err(),
            UnresolvedName { position: 0 }
        );
        t.remove(b);
        let reused = t.insert(9).unwrap();
        assert_eq!(
            t.get_disjoint_mut([c, b]).unwrap_err(),
            UnresolvedName { position: 1 },
            "a dead key reached its slot"
        );
        assert_eq!(
            t.get_disjoint_mut([a, b, a]).unwrap_err(),
            UnresolvedName { position: 1 }
        );
        assert!(t.get_disjoint_mut([reused, c, a]).is_ok());
    }

    /// The borrow's refusal prints each cause in lower case and is an error.
    #[test]
    fn get_disjoint_mut_error_prints_each_cause() {
        fn is_error<E: core::error::Error + Send + Sync + Copy + 'static>(_: E) {}
        is_error(GetDisjointMutError::UnresolvedName { position: 0 });
        assert_eq!(
            GetDisjointMutError::UnresolvedName { position: 0 }.to_string(),
            "a key resolves to no entry"
        );
        assert_eq!(
            GetDisjointMutError::RepeatedName {
                first: 0,
                second: 1
            }
            .to_string(),
            "a key repeats"
        );
    }

    /// A refused `insert_with_key` hands its closure back unrun, with what it captured, and the
    /// closure fills the slot a later insert finds.
    #[test]
    fn insert_with_key_hands_the_closure_back() {
        let mut t: Table<String, 1> = Table::new();
        let first = t.insert("first".to_string()).unwrap();
        let captured = "second".to_string();
        let refused = t.insert_with_key(move |_| captured).unwrap_err();
        assert_eq!(t.len(), 1);
        t.remove(first);
        let again = t.insert_with_key(refused.into_inner()).unwrap();
        assert_eq!(t.get(again).map(String::as_str), Some("second"));
    }

    /// The refusal prints and chains for any `T`, a `T` with no `Debug` included, never prints the
    /// value, and is `Send` and `Sync` when `T` is.
    #[test]
    fn insert_error_prints_without_the_value() {
        struct Opaque;
        fn is_error<E: core::error::Error + Send + Sync + 'static>(_: &E) {}
        let mut t: Table<Opaque, 1> = Table::new();
        t.insert(Opaque).unwrap();
        let refused = t.insert(Opaque).unwrap_err();
        is_error(&refused);
        assert_eq!(format!("{refused:?}"), "InsertError { .. }");
        assert_eq!(refused.to_string(), "the table has no free slot");
        let boxed: Box<dyn core::error::Error> = Box::new(refused);
        assert!(boxed.source().is_none());

        let mut numbers: Table<u32, 1> = Table::new();
        numbers.insert(1).unwrap();
        let refused = numbers.insert(2).unwrap_err();
        assert_eq!(refused.clone(), refused);
        assert_ne!(refused, numbers.insert(3).unwrap_err());
    }

    /// `drain` yields each live entry under the key that resolved to it, in slot order, and leaves
    /// the table empty with each occupied slot one generation on, as `remove` leaves it.
    #[test]
    fn drain_yields_every_entry_and_kills_every_key() {
        let mut t: Table<u32, 6> = Table::new();
        let keys: Vec<_> = (0..4).map(|v| t.insert(v).unwrap()).collect();
        t.remove(keys[1]);
        t.generations[5] = 9;

        let walk = t.drain();
        assert_eq!(walk.len(), 3);
        assert_eq!(format!("{walk:?}"), "Drain { remaining: 3 }");
        let drained: Vec<_> = walk.collect();
        assert_eq!(drained, [(keys[0], 0), (keys[2], 2), (keys[3], 3)]);

        assert!(t.is_empty());
        assert_eq!(t.top, 0);
        assert_eq!(t.scan_from, 0);
        assert_eq!(
            t.generations,
            [1, 1, 1, 1, 0, 9],
            "only occupied slots move"
        );
        for key in keys {
            assert!(t.get(key).is_none(), "a drained key resolves");
            assert!(t.remove(key).is_none());
        }
        assert_eq!(t.drain().count(), 0, "an empty table drains nothing");
        assert_eq!(t.generations, [1, 1, 1, 1, 0, 9]);
    }

    /// A table with no free slot drains whole: the walk stops at the capacity, not past it.
    #[test]
    fn a_full_table_drains_whole() {
        let mut t: Table<u32, 3> = Table::new();
        let keys: Vec<_> = (0..3).map(|v| t.insert(v).unwrap()).collect();
        let drained: Vec<_> = t.drain().collect();
        assert_eq!(drained, [(keys[0], 0), (keys[1], 1), (keys[2], 2)]);
        assert!(t.is_empty());
        let mut again: Vec<_> = (0..3).map(|v| t.insert(v).unwrap()).collect();
        assert_eq!(t.extract_if(|_, _| false).count(), 0);
        assert_eq!(t.extract_if(|_, _| true).count(), 3);
        again.clear();
        assert!(t.is_empty());
    }

    /// Dropping a `Drain` midway removes every entry it has not reached, drops each exactly once,
    /// and kills the keys of the entries it did reach and of those it did not.
    #[test]
    fn dropping_a_drain_midway_removes_the_rest() {
        let witness = Rc::new(());
        let mut t: Table<Rc<()>, 4> = Table::new();
        let keys: Vec<_> = (0..3)
            .map(|_| t.insert(Rc::clone(&witness)).unwrap())
            .collect();
        let mut walk = t.drain();
        let (first_key, first) = walk.next().unwrap();
        assert_eq!(first_key, keys[0]);
        assert_eq!(walk.len(), 2);
        drop(walk);

        assert_eq!(Rc::strong_count(&witness), 2, "the walk kept what it left");
        drop(first);
        assert_eq!(Rc::strong_count(&witness), 1);
        assert!(t.is_empty());
        assert_eq!(t.top, 0);
        assert!(keys.iter().all(|&key| !t.contains_key(key)));
        assert_eq!(t.generations, [1, 1, 1, 0]);
    }

    /// A drain dropped before its first step still empties the table.
    #[test]
    fn a_drain_never_stepped_still_empties_the_table() {
        let mut t: Table<u32, 4> = Table::new();
        let a = t.insert(1).unwrap();
        drop(t.drain());
        assert!(t.is_empty());
        assert_eq!(t.get(a), None);
    }

    /// A leaked drain leaves the entries it did not reach in place and the table sound.
    #[test]
    fn a_leaked_drain_leaves_a_sound_table() {
        let mut t: Table<u32, 4> = Table::new();
        let keys: Vec<_> = (0..3).map(|v| t.insert(v).unwrap()).collect();
        let mut walk = t.drain();
        assert_eq!(walk.next(), Some((keys[0], 0)));
        core::mem::forget(walk);
        assert_eq!(t.len(), 2);
        assert_eq!(t.get(keys[0]), None);
        assert_eq!(t.get(keys[2]), Some(&2));
        assert_eq!(t.values().count(), 2);
        let next = t.insert(7).unwrap();
        assert_eq!(next.to_bits(), 1 << 32, "the freed slot mints a new key");
    }

    /// After a drain, insert refills the slots first-fit under keys the table never minted, and a
    /// slot at its last generation stays retired.
    #[test]
    fn insert_after_a_drain_reuses_slots_correctly() {
        let mut t: Table<u32, 3> = Table::new();
        t.generations[1] = Table::<u32, 3>::RETIRED - 1;
        let keys: Vec<_> = (0..3).map(|v| t.insert(v).unwrap()).collect();
        t.drain().for_each(drop);
        assert_eq!(t.generations, [1, Table::<u32, 3>::RETIRED, 1]);

        let first = t.insert(10).unwrap();
        let second = t.insert(11).unwrap();
        assert_eq!(first.to_bits(), 1 << 32, "slot 0 at its next generation");
        assert_eq!(
            second.to_bits(),
            (1 << 32) | 2,
            "retired slot 1 is passed over"
        );
        assert!(t.insert(12).is_err(), "no slot is left");
        assert!(keys.iter().all(|&key| key != first && key != second));
        assert_eq!(t.get(first), Some(&10));
        assert_eq!(t.get(second), Some(&11));
        assert_eq!(t.len(), 2);
    }

    /// An entry whose drop panics, in a drain dropped midway, leaves the count and generations
    /// true for what was already taken.
    #[test]
    fn a_panicking_drop_in_a_drain_keeps_the_count_true() {
        struct Loud(bool);
        impl Drop for Loud {
            fn drop(&mut self) {
                if self.0 {
                    panic!("loud drop");
                }
            }
        }
        let mut t: Table<Loud, 3> = Table::new();
        let keys: Vec<_> = [false, true, false]
            .map(|loud| t.insert(Loud(loud)).unwrap())
            .into();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut walk = t.drain();
            drop(walk.next());
        }));
        assert!(result.is_err());
        assert_eq!(
            t.len(),
            t.slots.iter().filter(|slot| slot.is_some()).count()
        );
        assert!(!t.contains_key(keys[0]) && !t.contains_key(keys[1]));
        assert_eq!(t.generations[..2], [1, 1]);
    }

    /// `extract_if` hands its test each live entry once, in slot order, under its own key, yields
    /// and removes the accepted ones as `remove` does, keeps a change made to a refused entry, and
    /// leaves every other key resolving.
    #[test]
    fn extract_if_yields_what_the_test_accepts_and_kills_those_keys() {
        let mut t: Table<u32, 8> = Table::new();
        let keys: Vec<_> = (0..5).map(|v| t.insert(v).unwrap()).collect();
        t.remove(keys[1]);

        let mut seen = Vec::new();
        let extracted: Vec<_> = t
            .extract_if(|key, value| {
                seen.push(key);
                *value += 10;
                *value == 12 || *value == 14
            })
            .collect();
        assert_eq!(seen, [keys[0], keys[2], keys[3], keys[4]]);
        assert_eq!(extracted, [(keys[2], 12), (keys[4], 14)]);
        assert_eq!(t.values().copied().collect::<Vec<_>>(), [10, 13]);
        assert_eq!(t.len(), 2);
        assert_eq!(t.get(keys[2]), None);
        assert_eq!(t.get(keys[4]), None);
        assert_eq!(t.get(keys[0]), Some(&10), "a refused entry keeps its key");
        assert_eq!(t.generations[..5], [0, 1, 1, 0, 1]);
        assert_eq!(t.top, 4, "the bound came down past the extracted top entry");
        assert_eq!(t.scan_from, 1, "the cursor sits at the lowest free slot");
        let refilled = t.insert(99).unwrap();
        assert_eq!(refilled.to_bits(), (1 << 32) | 1);
    }

    /// The walk is lazy: an entry it has not reached when it is dropped stays in the table,
    /// untested and under its key, and a walk never stepped changes nothing.
    #[test]
    fn dropping_an_extract_if_midway_keeps_the_rest() {
        let mut t: Table<u32, 4> = Table::new();
        let keys: Vec<_> = (0..4).map(|v| t.insert(v).unwrap()).collect();
        let mut tested = Vec::new();
        let mut walk = t.extract_if(|_, value| {
            tested.push(*value);
            true
        });
        assert_eq!(walk.next(), Some((keys[0], 0)));
        assert_eq!(walk.size_hint(), (0, Some(3)));
        assert_eq!(format!("{walk:?}"), "ExtractIf { .. }");
        assert_eq!(
            tested,
            [0],
            "the test ran only for the entry the walk reached"
        );
        assert_eq!(t.len(), 3);
        assert_eq!(t.get(keys[0]), None);
        assert!(keys[1..].iter().all(|&key| t.contains_key(key)));
        assert_eq!(t.generations, [1, 0, 0, 0]);

        let _ = t.extract_if(|_, _| unreachable!("a walk never stepped tests nothing"));
        assert_eq!(t.len(), 3);
    }

    /// Accepting everything empties the table as `drain` does; accepting nothing changes no key;
    /// a walk that ended stays ended.
    #[test]
    fn extract_if_of_all_or_nothing() {
        let mut t: Table<u32, 4> = Table::new();
        let keys: Vec<_> = (0..3).map(|v| t.insert(v).unwrap()).collect();
        assert_eq!(t.extract_if(|_, _| false).count(), 0);
        assert!(keys.iter().all(|&key| t.contains_key(key)));
        assert_eq!(t.generations[..3], [0, 0, 0]);

        let mut walk = t.extract_if(|_, _| true);
        assert_eq!(walk.by_ref().count(), 3);
        assert_eq!(walk.next(), None, "a finished walk stays finished");
        assert!(t.is_empty());
        assert_eq!(t.top, 0);
        assert_eq!(t.scan_from, 0);
        assert!(keys.iter().all(|&key| !t.contains_key(key)));
        assert_eq!(
            t.extract_if(|_, _| unreachable!("nothing to test")).count(),
            0
        );
    }

    /// A slot at its last generation retires through `extract_if` as through `remove`, and insert
    /// after an extraction refills the free slots first-fit.
    #[test]
    fn insert_after_extract_if_reuses_slots_correctly() {
        let mut t: Table<u32, 3> = Table::new();
        t.generations[0] = Table::<u32, 3>::RETIRED - 1;
        let keys: Vec<_> = (0..3).map(|v| t.insert(v).unwrap()).collect();
        t.extract_if(|_, value| *value != 2).for_each(drop);
        assert_eq!(t.generations, [Table::<u32, 3>::RETIRED, 1, 0]);
        assert_eq!(t.len(), 1);

        let fresh = t.insert(10).unwrap();
        assert_eq!(
            fresh.to_bits(),
            (1 << 32) | 1,
            "retired slot 0 is passed over, slot 1 is at its next generation"
        );
        assert!(t.insert(11).is_err(), "no slot is left");
        assert!(keys.iter().all(|&key| key != fresh));
        assert_eq!(t.get(keys[2]), Some(&2), "a refused entry keeps its key");
        assert_eq!(t.get(fresh), Some(&10));
    }

    /// A test that panics partway leaves what the walk already yielded removed, the rest in place,
    /// and the bookkeeping true.
    #[test]
    fn a_panicking_test_in_extract_if_leaves_the_table_whole() {
        let mut t: Table<u32, 4> = Table::new();
        let keys: Vec<_> = (0..4).map(|v| t.insert(v).unwrap()).collect();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            t.extract_if(|_, value| match *value {
                0 => true,
                2 => panic!("the test gave up"),
                _ => false,
            })
            .for_each(drop);
        }));
        assert!(result.is_err());
        assert_eq!(t.len(), 3);
        assert!(!t.contains_key(keys[0]));
        assert!(keys[1..].iter().all(|&key| t.contains_key(key)));
        assert_eq!(t.generations, [1, 0, 0, 0]);
        assert_eq!(t.top, 4);
    }
}
