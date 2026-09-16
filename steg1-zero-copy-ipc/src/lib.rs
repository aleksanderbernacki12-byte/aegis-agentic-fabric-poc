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

/// Hur länge Consumer väntar på Producers sem_post innan den ger upp. Om
/// Producer kraschar (eller aldrig startas) efter att Consumer redan
/// öppnat resurserna, väntar en vanlig `sem_wait` annars för evigt utan
/// felmeddelande.
pub const SEM_TIMEOUT_SECS: i64 = 10;

/// `sem_wait` med en absolut deadline - se `SEM_TIMEOUT_SECS`.
///
/// # Safety
/// `sem` måste vara en giltig, icke-null pekare till en semafor öppnad med
/// `sem_open`, som fortfarande lever (inte `sem_close`:ad) vid anropet.
pub unsafe fn sem_wait_with_timeout(sem: *mut libc::sem_t, peer: &str) -> std::io::Result<()> {
    let mut deadline = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut deadline) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    deadline.tv_sec += SEM_TIMEOUT_SECS;

    if unsafe { libc::sem_timedwait(sem, &deadline) } != 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ETIMEDOUT) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!(
                    "Timeout efter {}s: {} svarade inte - kraschad eller för långsam?",
                    SEM_TIMEOUT_SECS, peer
                ),
            ));
        }
        return Err(err);
    }
    Ok(())
}
