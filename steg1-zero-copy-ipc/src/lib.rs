//! Delade definitioner mellan Producer (Agent A) och Consumer (Agent B).
//! Måste vara identiska i båda processerna, annars läser Consumer fel
//! offsets ur det delade minnesblocket.

/// Namn på det POSIX-delade minnesobjektet (måste börja med "/").
pub const SHM_NAME: &str = "/aegis_poc_shm";

/// Namn på den namngivna semaforen som signalerar "data redo".
pub const SEM_NAME: &str = "/aegis_poc_sem";

/// Antal flyttal i den delade arrayen.
pub const ARRAY_LEN: usize = 100_000;

/// Datastrukturen som läggs rakt in i det delade minnesblocket.
/// `repr(C)` garanterar ett stabilt, förutsägbart minneslayout som är
/// identiskt oavsett vilken process som mappar in blocket.
#[repr(C)]
pub struct SharedData {
    pub values: [f64; ARRAY_LEN],
}

/// Storleken i bytes som måste allokeras via `ftruncate` och mappas via `mmap`.
pub const SHM_SIZE: usize = std::mem::size_of::<SharedData>();
